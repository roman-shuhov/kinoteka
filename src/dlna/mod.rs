//! DLNA: televisions, game consoles and players such as VLC or Kodi on the
//! home network find the library by themselves and play its films and shows,
//! without the app and without anyone signing in.
//!
//! It is off until the owner switches it on in Settings, and silent while
//! everyone at home must sign in, since a television cannot. It only ever
//! answers the home network, offers videos and never photos, and leaves out
//! every title someone hid. A film goes out as it is, with byte ranges for jumping;
//! one that televisions in general cannot play is offered first as a stream
//! converted to H.264 and AAC, which jumps by time. Every television that
//! browses the library is listed beside the paired apps, with what it played.

pub mod content;
pub mod ssdp;
pub mod upnp;

use crate::api::{blocking, App, AppState};
use crate::auth::Who;
use crate::config::{APP_NAME, VERSION};
use crate::db::Db;
use crate::error::AppError;
use crate::media::decide::{Caps, Method as Way, PlayRequest, TranscodeSpec};
use crate::media::tools::Converts;
use crate::model::{self, FileRow};
use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use axum::{Extension, Json, Router};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;

/// How many films may be converted for televisions at once: each takes a share of the machine.
const CONVERSIONS: usize = 2;
/// A television's visit is written down at most this often.
const SEEN_AGAIN: Duration = Duration::from_secs(60);
/// How long ffmpeg may take before the first bytes of a converted film.
const FIRST_BYTES: Duration = Duration::from_secs(30);

/// The DLNA side of the server: whether it is on, the announcer while it runs, and the televisions seen lately.
pub struct Dlna {
    on: AtomicBool,
    running: Mutex<Option<ssdp::Announcer>>,
    error: Arc<Mutex<Option<String>>>,
    seen: Mutex<HashMap<IpAddr, (i64, String, Instant)>>,
    converting: Arc<tokio::sync::Semaphore>,
}

impl Default for Dlna {
    fn default() -> Dlna {
        Dlna {
            on: AtomicBool::new(false),
            running: Mutex::new(None),
            error: Arc::new(Mutex::new(None)),
            seen: Mutex::new(HashMap::new()),
            converting: Arc::new(tokio::sync::Semaphore::new(CONVERSIONS)),
        }
    }
}

/// Whether the owner switched DLNA on. Off unless someone did.
pub fn enabled(db: &Db) -> bool {
    db.setting_bool("dlna.enabled", false)
}

/// The name televisions list the library under: its own, or the server's.
pub fn name(db: &Db) -> String {
    db.setting("dlna.name")
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| db.setting_or("server.name", APP_NAME))
}

/// The televisions told about the server by address, as the setting holds them.
pub fn named(db: &Db) -> Vec<Ipv4Addr> {
    parse_named(&db.setting_or("dlna.announce_to", "")).unwrap_or_default()
}

fn parse_named(text: &str) -> std::result::Result<Vec<Ipv4Addr>, String> {
    let mut out = Vec::new();
    for part in text.split([',', ';', ' ', '\n', '\t']).map(str::trim).filter(|p| !p.is_empty()) {
        let ip: Ipv4Addr = part.parse().map_err(|_| format!("“{part}” is not an IP address such as 192.168.6.20"))?;
        if !(ip.is_private() || ip.is_link_local()) {
            return Err(format!("{ip} is not an address on a home network"));
        }
        if !out.contains(&ip) {
            out.push(ip);
        }
    }
    if out.len() > 32 {
        return Err("name at most 32 televisions".into());
    }
    Ok(out)
}

/// The addresses as the setting is saved: checked, one after another.
pub fn clean_named(text: &str) -> crate::error::Result<String> {
    parse_named(text).map(|list| list.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ")).map_err(AppError::bad)
}

/// The server's lasting UPnP identity, made from its id: a television remembers a server by it.
pub fn udn(server_id: &str) -> String {
    let h = crate::util::sha256_hex(format!("kinoteka-dlna:{server_id}").as_bytes());
    // Written as a name-based UUID: version 5, variant 1.
    let variant = (u8::from_str_radix(&h[16..17], 16).unwrap_or(0) & 0x3) | 0x8;
    format!("uuid:{}-{}-5{}-{variant:x}{}-{}", &h[0..8], &h[8..12], &h[13..16], &h[17..20], &h[20..32])
}

/// The SERVER header of every answer.
fn server_header() -> String {
    let os = match std::env::consts::OS {
        "linux" => "Linux",
        "macos" => "macOS",
        other => other,
    };
    format!("{os} UPnP/1.0 DLNADOC/1.50 Kinoteka/{VERSION}")
}

/// The SSDP port: UPnP's own, unless a test says otherwise.
fn ssdp_port() -> u16 {
    std::env::var("KINOTEKA_SSDP_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(ssdp::PORT)
}

/// Where televisions read the server's description.
fn location(app: &App) -> String {
    let at = SocketAddr::new(crate::setup::reachable_ip(app.cfg.bind), app.cfg.bind.port());
    format!("http://{at}/dlna/description.xml")
}

impl Dlna {
    /// Starts or stops announcing the server to match the settings, and starts again after they changed.
    pub fn apply(&self, app: &App) {
        let on = enabled(&app.db);
        self.on.store(on, Ordering::Release);
        let mut running = self.running.lock().unwrap();
        // The announcer that ran says goodbye as it goes.
        *running = None;
        *self.error.lock().unwrap() = None;
        if !on {
            return;
        }
        let IpAddr::V4(lan) = crate::setup::reachable_ip(app.cfg.bind) else {
            *self.error.lock().unwrap() = Some("the server has no IPv4 address on the home network".into());
            return;
        };
        let me = ssdp::Me { udn: udn(&app.db.setting("server.id").unwrap_or_default()), location: location(app), server: server_header() };
        let port = ssdp_port();
        let named = named(&app.db);
        match ssdp::start(me, lan, port, named.clone(), self.error.clone()) {
            Ok(announcer) => {
                *running = Some(announcer);
                tracing::info!(
                    "DLNA: televisions on the home network find the library as “{}”{}",
                    name(&app.db),
                    if named.is_empty() { String::new() } else { format!("; also told: {}", named.len()) }
                );
            }
            Err(e) => {
                tracing::warn!("DLNA: cannot listen on UDP port {port}: {e}");
                *self.error.lock().unwrap() = Some(format!("cannot listen on UDP port {port}: {e}"));
            }
        }
    }

    /// Forgets the televisions seen lately, after one was renamed or forgotten.
    pub fn forget(&self) {
        self.seen.lock().unwrap().clear();
    }

    /// The television a request comes from, written down the first time and again a minute later at most.
    fn visit(&self, app: &App, who: &Who, headers: &HeaderMap) -> Option<(i64, String)> {
        let ip = who.seen.ip;
        if let Some((id, name, at)) = self.seen.lock().unwrap().get(&ip) {
            if at.elapsed() < SEEN_AGAIN {
                return Some((*id, name.clone()));
            }
        }
        let guess = tv_name(headers, ip);
        let found = blocking(|| app.db.get().ok().and_then(|c| client(&c, ip, &guess).ok()));
        if let Some((id, name)) = &found {
            self.seen.lock().unwrap().insert(ip, (*id, name.clone(), Instant::now()));
        }
        found
    }

    /// Writes down that a television started a film, once however many requests it makes for it.
    fn played(&self, app: &App, who: &Who, tv: Option<(i64, String)>, file: &FileRow, at: f64) {
        let Some((device, tv)) = tv else { return };
        if file.role != "main" {
            return;
        }
        let item = file.item_id;
        let fresh = blocking(|| -> bool {
            let Ok(c) = app.db.get() else { return false };
            !crate::devices::started_lately(&c, device, item, "dlna", &who.seen)
                && crate::devices::log(&c, device, "dlna", Some(item), Some(file.id), &who.seen).is_ok()
        });
        if !fresh {
            return;
        }
        // Hooks and plugins hear of it as of any other film started on a television.
        let mut payload = blocking(|| app.db.get().map(|c| crate::api::items::item_event(&c, item)).unwrap_or(Value::Null));
        if let Some(o) = payload.as_object_mut() {
            o.insert("position".into(), json!(at));
            o.insert("duration".into(), json!(file.probe.as_ref().map(|p| p.duration).unwrap_or(0.0)));
            o.insert("television".into(), json!(tv));
        }
        app.events.emit("playback.started", payload);
    }
}

/// The device row of a television, by its address: found, or made the first time it shows up.
fn client(c: &Connection, ip: IpAddr, guess: &str) -> rusqlite::Result<(i64, String)> {
    // Never a token's hash (those are hexadecimal), so no app could ever sign in as it.
    let key = format!("dlna:{ip}");
    let t = crate::util::now();
    let found: Option<(i64, String)> =
        c.query_row("SELECT id, name FROM devices WHERE token_hash=?1", [&key], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    if let Some((id, name)) = found {
        c.execute("UPDATE devices SET last_seen=?2, address=?3 WHERE id=?1", params![id, t, ip.to_string()])?;
        return Ok((id, name));
    }
    c.execute(
        "INSERT INTO devices(name, platform, token_hash, user_id, outside, created_at, last_seen, address)
         VALUES(?1, 'dlna', ?2, NULL, 0, ?3, ?3, ?4)",
        params![guess, key, t, ip.to_string()],
    )?;
    Ok((c.last_insert_rowid(), guess.to_string()))
}

/// A name for a television or player, from what it says about itself.
pub fn tv_name(headers: &HeaderMap, ip: IpAddr) -> String {
    let get = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).map(str::trim).filter(|v| !v.is_empty());
    let clean = |s: &str| -> String { s.chars().filter(|c| !c.is_control()).take(60).collect::<String>().trim().to_string() };
    if let Some(n) = get("friendlyname.dlna.org").map(clean).filter(|n| !n.is_empty()) {
        return n;
    }
    // Samsung: av=5.0; cn="Samsung Electronics"; mn="UE55RU7400"; mv="1.0"
    if let Some(info) = get("x-av-client-info") {
        let field = |key: &str| {
            info.split(';')
                .find_map(|p| p.trim().strip_prefix(key))
                .map(|v| v.trim().trim_matches('"').trim().to_string())
                .filter(|v| !v.is_empty())
        };
        if let Some(model) = field("mn=") {
            let maker = field("cn=").and_then(|c| c.split_whitespace().next().map(str::to_string));
            return clean(&match maker {
                Some(m) if !model.to_lowercase().contains(&m.to_lowercase()) => format!("{m} {model}"),
                _ => model,
            });
        }
    }
    let ua = get(header::USER_AGENT.as_str()).unwrap_or("");
    // SEC_HHP_[TV] Samsung Q70 Series (55)/1.0 UPnP/1.0
    if let Some(rest) = ua.split("SEC_HHP_").nth(1) {
        let model = rest.split('/').next().unwrap_or("").trim();
        let model = model.strip_prefix("[TV]").or_else(|| model.strip_prefix("[Blu-ray]")).unwrap_or(model).trim();
        if !model.is_empty() {
            return clean(model);
        }
    }
    let lower = ua.to_ascii_lowercase();
    for (needle, name) in [
        ("samsung", "Samsung TV"),
        ("webos", "LG TV"),
        ("lge", "LG TV"),
        ("bravia", "Sony TV"),
        ("sony", "Sony TV"),
        ("panasonic", "Panasonic TV"),
        ("viera", "Panasonic TV"),
        ("philips", "Philips TV"),
        ("hisense", "Hisense TV"),
        ("vidaa", "Hisense TV"),
        ("xbox", "Xbox"),
        ("playstation", "PlayStation"),
        ("kodi", "Kodi"),
        ("vlc", "VLC"),
        ("bubbleupnp", "BubbleUPnP"),
        ("windows-media-player", "Windows Media Player"),
        ("shield", "NVIDIA Shield"),
    ] {
        if lower.contains(needle) {
            return name.to_string();
        }
    }
    format!("Player at {ip}")
}

/// Where the addresses in an answer start: the address the television reached the server at.
fn base(app: &App, headers: &HeaderMap) -> String {
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|h| !h.is_empty() && h.chars().all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c)));
    match host {
        Some(h) => format!("http://{h}"),
        None => format!("http://{}", SocketAddr::new(crate::setup::reachable_ip(app.cfg.bind), app.cfg.bind.port())),
    }
}

/// Whether everyone at home must sign in: a television cannot, so DLNA then stays silent whatever its switch.
fn sign_in_at_home(app: &App) -> bool {
    app.auth.modes().home == crate::auth::Home::SignIn
}

/// Turns away what DLNA must not answer: anything from outside the home network, and everything while it is
/// off or while the home network must sign in.
fn gate(app: &App, who: &Who) -> Option<Response> {
    if !who.seen.home {
        return Some((StatusCode::FORBIDDEN, "DLNA answers on the home network only").into_response());
    }
    if !app.dlna.on.load(Ordering::Acquire) || sign_in_at_home(app) {
        return Some(StatusCode::NOT_FOUND.into_response());
    }
    None
}

fn with_server(mut res: Response) -> Response {
    if let Ok(v) = HeaderValue::from_str(&server_header()) {
        res.headers_mut().insert(header::SERVER, v);
    }
    res
}

fn xml(status: StatusCode, body: String) -> Response {
    let mut res = (status, body).into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/xml; charset=\"utf-8\""));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    h.insert("ext", HeaderValue::from_static(""));
    with_server(res)
}

fn not_found() -> Response {
    StatusCode::NOT_FOUND.into_response()
}

/// The language of the server's titles, as two letters: the names of its own folders and the subtitles
/// offered follow it.
fn language(db: &Db) -> String {
    let tag = crate::lang::stored(db);
    if tag == "auto" {
        String::new()
    } else {
        tag.chars().take(2).collect::<String>().to_lowercase()
    }
}

/// Whether ffmpeg on this machine can make the stream every television plays, and the server converts video at all:
/// a small one offers televisions its films as they are.
async fn can_convert(app: &App) -> bool {
    let tools = app.probed_tools().await;
    tools.ffmpeg.is_some() && (tools.libx264 || tools.vaapi_device.is_some()) && tools.converts != Converts::Nothing
}

/// What the server sends, for ConnectionManager's GetProtocolInfo.
const SOURCES: &str = "http-get:*:video/x-matroska:*,http-get:*:video/mp4:*,http-get:*:video/mpeg:*,http-get:*:video/vnd.dlna.mpeg-tts:*,\
http-get:*:video/x-msvideo:*,http-get:*:video/webm:*,http-get:*:video/x-ms-wmv:*,http-get:*:video/x-flv:*,http-get:*:video/3gpp:*,\
http-get:*:video/ogg:*,http-get:*:image/jpeg:*,http-get:*:image/png:*,http-get:*:text/srt:*";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/dlna/description.xml", get(description))
        .route("/dlna/{service}", get(service))
        .route("/dlna/icon/{name}", get(icon))
        .route("/dlna/control/{service}", post(control))
        .route("/dlna/event/{service}", any(event))
        .route("/dlna/media/{file}/{name}", get(media))
        .route("/dlna/art/{item}/{name}", get(art))
        .route("/dlna/subs/{file}/{name}", get(subtitles))
}

/// For Settings: whether televisions can find the library now, and if not, why.
pub async fn status(State(app): State<AppState>) -> Json<Value> {
    let (enabled, name, named) = blocking(|| (enabled(&app.db), name(&app.db), named(&app.db)));
    let running = app.dlna.running.lock().unwrap().is_some();
    Json(json!({
        "enabled": enabled,
        "running": running,
        // Televisions cannot sign in: with sign-in asked of everyone at home, DLNA answers nobody.
        "sign_in_at_home": sign_in_at_home(&app),
        "error": app.dlna.error.lock().unwrap().clone(),
        "name": name,
        "named": named.iter().map(ToString::to_string).collect::<Vec<_>>(),
        "location": location(&app),
        "can_convert": can_convert(&app).await,
    }))
}

async fn description(State(app): State<AppState>, Extension(who): Extension<Who>, headers: HeaderMap) -> Response {
    if let Some(r) = gate(&app, &who) {
        return r;
    }
    let (name, id) = blocking(|| (name(&app.db), app.db.setting("server.id").unwrap_or_default()));
    let web = format!("{}/", base(&app, &headers));
    xml(StatusCode::OK, upnp::description(&upnp::About { name: &name, udn: &udn(&id), version: VERSION, serial: &id, web: &web }))
}

async fn service(State(app): State<AppState>, Extension(who): Extension<Who>, Path(file): Path<String>) -> Response {
    if let Some(r) = gate(&app, &who) {
        return r;
    }
    match file.strip_suffix(".xml").and_then(upnp::service_description) {
        Some(doc) => xml(StatusCode::OK, doc),
        None => not_found(),
    }
}

async fn icon(State(app): State<AppState>, Extension(who): Extension<Who>, Path(name): Path<String>) -> Response {
    if let Some(r) = gate(&app, &who) {
        return r;
    }
    let file = match name.as_str() {
        "180.png" => "icon-180.png",
        "512.png" => "icon-512.png",
        _ => return not_found(),
    };
    match crate::api::asset(file) {
        Some(bytes) => {
            ([(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "max-age=86400")], bytes.into_owned()).into_response()
        }
        None => not_found(),
    }
}

type Answer = std::result::Result<Vec<(&'static str, String)>, (u32, &'static str)>;

async fn control(
    State(app): State<AppState>,
    Extension(who): Extension<Who>,
    Path(name): Path<String>,
    headers: HeaderMap,
    body: String,
) -> Response {
    if let Some(r) = gate(&app, &who) {
        return r;
    }
    let Some(kind) = upnp::service_type(&name) else { return not_found() };
    let soap = headers.get("soapaction").and_then(|v| v.to_str().ok());
    let Some(call) = upnp::parse_call(soap, &body) else {
        return xml(StatusCode::INTERNAL_SERVER_ERROR, upnp::fault(401, "Invalid Action"));
    };
    let answer: Answer = match (name.as_str(), call.action.as_str()) {
        ("ContentDirectory", "Browse") => browse(&app, &who, &headers, &call).await,
        ("ContentDirectory", "GetSearchCapabilities") => Ok(vec![("SearchCaps", String::new())]),
        ("ContentDirectory", "GetSortCapabilities") => Ok(vec![("SortCaps", "dc:title".into())]),
        ("ContentDirectory", "GetSystemUpdateID") => {
            Ok(vec![("Id", blocking(|| app.db.get().map(|c| content::update_id(&c)).unwrap_or(0)).to_string())])
        }
        ("ConnectionManager", "GetProtocolInfo") => Ok(vec![("Source", SOURCES.into()), ("Sink", String::new())]),
        ("ConnectionManager", "GetCurrentConnectionIDs") => Ok(vec![("ConnectionIDs", "0".into())]),
        ("ConnectionManager", "GetCurrentConnectionInfo") => Ok(vec![
            ("RcsID", "-1".into()),
            ("AVTransportID", "-1".into()),
            ("ProtocolInfo", String::new()),
            ("PeerConnectionManager", String::new()),
            ("PeerConnectionID", "-1".into()),
            ("Direction", "Output".into()),
            ("Status", "OK".into()),
        ]),
        // What an Xbox (and some Samsung televisions) asks before it browses: it may.
        ("MediaReceiverRegistrar", "IsAuthorized" | "IsValidated") => Ok(vec![("Result", "1".into())]),
        ("MediaReceiverRegistrar", "RegisterDevice") => Ok(vec![("RegistrationRespMsg", String::new())]),
        _ => Err((401, "Invalid Action")),
    };
    match answer {
        Ok(results) => xml(StatusCode::OK, upnp::response(kind, &call.action, &results)),
        Err((code, why)) => xml(StatusCode::INTERNAL_SERVER_ERROR, upnp::fault(code, why)),
    }
}

async fn browse(app: &AppState, who: &Who, headers: &HeaderMap, call: &upnp::Call) -> Answer {
    let children = match call.arg("BrowseFlag") {
        "BrowseDirectChildren" => true,
        "BrowseMetadata" => false,
        _ => return Err((402, "Invalid Args")),
    };
    let number = |name: &str| -> std::result::Result<usize, (u32, &'static str)> {
        match call.arg(name) {
            "" => Ok(0),
            n => n.parse().map_err(|_| (402, "Invalid Args")),
        }
    };
    let (start, count) = (number("StartingIndex")?, number("RequestedCount")?);
    app.dlna.visit(app, who, headers);
    let convert = can_convert(app).await;
    let base = base(app, headers);
    let object = call.arg("ObjectID").to_string();
    blocking(|| {
        let c = app.db.get().map_err(|_| (720, "Cannot process the request"))?;
        let (name, language) = (name(&app.db), language(&app.db));
        let ctx = content::Ctx { base: &base, name: &name, convert, language: &language, words: content::Words::for_language(&language) };
        let page = content::browse(&c, &ctx, &object, children, start, count).map_err(|e| match e {
            content::Missing::NoSuchObject => (701, "No such object"),
            content::Missing::Failed(why) => {
                tracing::warn!("DLNA: browsing {object} failed: {why}");
                (720, "Cannot process the request")
            }
        })?;
        Ok(vec![
            ("Result", page.didl),
            ("NumberReturned", page.returned.to_string()),
            ("TotalMatches", page.total.to_string()),
            ("UpdateID", content::update_id(&c).to_string()),
        ])
    })
}

/// Answers a subscription to a service's events. Nothing changes that a television must hear of at once, so
/// none are sent; a television that insists on subscribing is told it has.
async fn event(State(app): State<AppState>, Extension(who): Extension<Who>, req: Request) -> Response {
    if let Some(r) = gate(&app, &who) {
        return r;
    }
    match req.method().as_str() {
        "SUBSCRIBE" => {
            let sid =
                req.headers().get("sid").cloned().or_else(|| {
                    HeaderValue::from_str(&format!("uuid:{}", udn(&crate::util::random_hex(8)).trim_start_matches("uuid:"))).ok()
                });
            let mut res = StatusCode::OK.into_response();
            if let Some(sid) = sid {
                res.headers_mut().insert("sid", sid);
            }
            res.headers_mut().insert("timeout", HeaderValue::from_static("Second-1800"));
            with_server(res)
        }
        "UNSUBSCRIBE" => with_server(StatusCode::OK.into_response()),
        _ => StatusCode::METHOD_NOT_ALLOWED.into_response(),
    }
}

/// A file of a title a television may see, or `None`.
fn shown_file(app: &App, file: i64) -> Option<FileRow> {
    blocking(|| {
        let c = app.db.get().ok()?;
        let row = model::get_file(&c, file).ok()??;
        content::shown(&c, row.item_id).then_some(row)
    })
}

/// Whether a request starts a film rather than jumping in it or reading a little of it again.
fn from_the_start(headers: &HeaderMap) -> bool {
    match headers.get(header::RANGE).and_then(|v| v.to_str().ok()) {
        None => true,
        Some(r) => r.trim().strip_prefix("bytes=").is_some_and(|r| r.trim_start().starts_with("0-")),
    }
}

fn dlna_headers(res: &mut Response, features: &'static str) {
    let h = res.headers_mut();
    h.insert("transfermode.dlna.org", HeaderValue::from_static("Streaming"));
    h.insert("contentfeatures.dlna.org", HeaderValue::from_static(features));
}

async fn media(
    State(app): State<AppState>,
    Extension(who): Extension<Who>,
    Path((file, name)): Path<(i64, String)>,
    req: Request,
) -> Response {
    if let Some(r) = gate(&app, &who) {
        return r;
    }
    let Some(row) = shown_file(&app, file) else { return not_found() };
    // A film kept with a storage service comes through the server, as it does to every player.
    let stored = crate::cloud::is_cloud_str(&row.path);
    if !stored && !std::path::Path::new(&row.path).is_file() {
        return not_found();
    }
    let tv = app.dlna.visit(&app, &who, req.headers());
    if name == "tv.ts" {
        return converted(&app, &who, row, tv, req).await;
    }
    if req.method() == Method::GET && from_the_start(req.headers()) {
        app.dlna.played(&app, &who, tv, &row, 0.0);
    }
    // Samsung asks where the subtitles are with the film itself.
    let caption = req.headers().contains_key("getcaptioninfo.sec").then(|| {
        let language = blocking(|| language(&app.db));
        content::subtitles_for(&row, &language).map(|n| format!("{}/dlna/subs/{}/{n}.srt", base(&app, req.headers()), row.id))
    });
    let mut res = if stored {
        let range = req.headers().get(header::RANGE).and_then(|v| v.to_str().ok()).map(str::to_string);
        match crate::api::cloud::serve(&app, &row.path, req.method(), range).await {
            Ok(mut res) => {
                if let Ok(kind) = HeaderValue::from_str(content::mime_of(&row.path)) {
                    res.headers_mut().insert(header::CONTENT_TYPE, kind);
                }
                res
            }
            Err(e) => return e.into_response(),
        }
    } else {
        crate::api::play::serve_path(std::path::Path::new(&row.path), Some(content::mime_of(&row.path)), req, "no-store").await
    };
    dlna_headers(&mut res, content::AS_IT_IS);
    if let Some(Some(url)) = caption {
        if let Ok(v) = HeaderValue::from_str(&url) {
            res.headers_mut().insert("captioninfo.sec", v);
        }
    }
    with_server(res)
}

/// Where a television asks the converted film to start: `npt=123.4-`, or `npt=0:02:03.400-`.
pub fn parse_npt(value: &str) -> Option<f64> {
    let rest = value.trim();
    let rest = rest.strip_prefix("npt=").or_else(|| rest.strip_prefix("NPT="))?;
    let start = rest.split('-').next()?.trim();
    let seconds = if start.contains(':') {
        let parts: Vec<f64> = start.split(':').map(|p| p.trim().parse::<f64>()).collect::<std::result::Result<_, _>>().ok()?;
        match parts.as_slice() {
            [h, m, s] => h * 3600.0 + m * 60.0 + s,
            [m, s] => m * 60.0 + s,
            _ => return None,
        }
    } else {
        start.parse::<f64>().ok()?
    };
    (seconds.is_finite() && seconds >= 0.0).then_some(seconds)
}

/// What every DLNA television plays: H.264 and AAC in an MPEG transport stream, at most 1080p.
fn tv_caps() -> Caps {
    Caps {
        containers: vec!["ts".into()],
        video: vec!["h264".into()],
        audio: vec!["aac".into()],
        hdr: false,
        ten_bit: false,
        max_height: Some(1080),
    }
}

/// A film converted for a television as it plays, from where the television asks. HEAD only says what would
/// come.
async fn converted(app: &AppState, who: &Who, file: FileRow, tv: Option<(i64, String)>, req: Request) -> Response {
    let Some(probe) = file.probe.clone().filter(|p| p.video.is_some()) else { return not_found() };
    if !can_convert(app).await {
        return (StatusCode::SERVICE_UNAVAILABLE, "this server does not convert video").into_response();
    }
    let asked = req.headers().get("timeseekrange.dlna.org").and_then(|v| v.to_str().ok()).and_then(parse_npt);
    let start = asked.unwrap_or(0.0).min((probe.duration - 1.0).max(0.0));
    let tools = app.probed_tools().await;
    let hw = blocking(|| app.db.setting_or("transcode.hwaccel", "auto")) != "off";
    let ask = PlayRequest { caps: Some(tv_caps()), audio: None, quality: None, force_transcode: true, start: Some(start) };
    let Ok(Way::Transcode(spec)) = crate::api::play::decide_for(app, &file, &probe, &ask, &tools, hw).map(|d| d.method) else {
        return (StatusCode::INTERNAL_SERVER_ERROR, "the film could not be planned for converting").into_response();
    };
    let mut res = Response::new(Body::empty());
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("video/mpeg"));
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    dlna_headers(&mut res, content::CONVERTED);
    if asked.is_some() {
        let d = probe.duration.max(0.0);
        if let Ok(v) = HeaderValue::from_str(&format!("npt={start:.3}-{d:.3}/{d:.3}")) {
            res.headers_mut().insert("timeseekrange.dlna.org", v);
        }
    }
    if req.method() == Method::HEAD {
        return with_server(res);
    }
    let Ok(permit) = app.dlna.converting.clone().try_acquire_owned() else {
        return (StatusCode::SERVICE_UNAVAILABLE, "televisions are already playing as many converted films as the server makes at once")
            .into_response();
    };
    let started = match run(app, &spec, start, spec.vaapi.is_some()).await {
        Err(e) if spec.vaapi.is_some() => {
            tracing::info!("DLNA: hardware encoding failed ({e}); converting on the processor");
            run(app, &spec, start, false).await
        }
        other => other,
    };
    let (mut child, stream) = match started {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!("DLNA: cannot convert {}: {e}", file.path);
            return (StatusCode::INTERNAL_SERVER_ERROR, "the film could not be converted").into_response();
        }
    };
    if start < 1.0 {
        app.dlna.played(app, who, tv, &file, start);
    }
    // ffmpeg stops when the television hangs up: its next write finds nobody reading.
    tokio::spawn(async move {
        let _ = child.wait().await;
        drop(permit);
    });
    *res.body_mut() = Body::from_stream(tokio_util::io::ReaderStream::with_capacity(stream, 64 * 1024));
    with_server(res)
}

/// Starts ffmpeg on a film and waits for its first bytes: a hardware encoder that cannot do it fails before.
async fn run(
    app: &App,
    spec: &TranscodeSpec,
    start: f64,
    hw: bool,
) -> std::io::Result<(tokio::process::Child, tokio::io::Chain<std::io::Cursor<Vec<u8>>, tokio::process::ChildStdout>)> {
    let args = spec.stream_args(start, hw);
    // (Where the server reads a film kept with a storage service is not written down.)
    if !spec.remote() {
        tracing::debug!("ffmpeg {}", args.join(" "));
    }
    let mut cmd = tokio::process::Command::new(&app.cfg.ffmpeg);
    cmd.args(&args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
    #[cfg(target_os = "linux")]
    // SAFETY: prctl is async-signal-safe; the kernel stops the encoder if the server dies without cleaning up.
    unsafe {
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            Ok(())
        });
    }
    let mut child = crate::os::start(&mut cmd)?;
    let mut out = child.stdout.take().ok_or_else(|| std::io::Error::other("ffmpeg has no output"))?;
    let mut first = vec![0u8; 188 * 348];
    let n = match tokio::time::timeout(FIRST_BYTES, out.read(&mut first)).await {
        Ok(Ok(n)) if n > 0 => n,
        Ok(Ok(_)) => {
            let _ = child.wait().await;
            return Err(std::io::Error::other("ffmpeg stopped before it wrote anything"));
        }
        Ok(Err(e)) => return Err(e),
        Err(_) => {
            crate::os::stop(&mut child);
            let _ = child.wait().await;
            return Err(std::io::Error::other("ffmpeg wrote nothing in time"));
        }
    };
    first.truncate(n);
    Ok((child, std::io::Cursor::new(first).chain(out)))
}

async fn art(State(app): State<AppState>, Extension(who): Extension<Who>, Path((item, _)): Path<(i64, String)>, req: Request) -> Response {
    if let Some(r) = gate(&app, &who) {
        return r;
    }
    let found = blocking(|| -> Option<(String, Option<String>)> {
        let c = app.db.get().ok()?;
        if !content::shown(&c, item) {
            return None;
        }
        let kind: String = c.query_row("SELECT kind FROM items WHERE id=?1", [item], |r| r.get(0)).ok()?;
        Some((kind, content::poster_of(&c, item).ok().flatten()))
    });
    let Some((kind, poster)) = found else { return not_found() };
    // A film, a show or a season by its poster; an episode by a picture of itself.
    let mut picture = None;
    if let Some(p) = poster.filter(|_| kind != "episode") {
        // A poster kept beside a film at a storage service is fetched once, and kept.
        if let Ok(file) = crate::api::play::picture_file(&app, &p).await {
            picture = app.images.resized(&file, 320).await.ok();
        }
    }
    if picture.is_none() {
        picture = crate::api::play::thumb_of(&app, item, 320).await.ok().flatten();
    }
    match picture {
        Some(r) => with_server(crate::api::play::send_rendered(r, req).await),
        None => not_found(),
    }
}

async fn subtitles(State(app): State<AppState>, Extension(who): Extension<Who>, Path((file, name)): Path<(i64, String)>) -> Response {
    if let Some(r) = gate(&app, &who) {
        return r;
    }
    let Some(n) = name.strip_suffix(".srt").and_then(|n| n.parse::<usize>().ok()) else { return not_found() };
    let Some(row) = shown_file(&app, file) else { return not_found() };
    let Some(side) = row.sidecars.get(n).filter(|s| s.format.eq_ignore_ascii_case("srt")) else { return not_found() };
    let bytes = if crate::cloud::is_cloud_str(&side.path) {
        // Subtitles beside a film kept with a storage service are asked of the service.
        let (cloud, at) = (app.cloud.clone(), side.path.clone());
        match tokio::task::spawn_blocking(move || cloud.bytes(&at, crate::media::subs::SIDECAR_MOST)).await {
            Ok(Ok(bytes)) => bytes,
            _ => return not_found(),
        }
    } else {
        let Ok(bytes) = tokio::fs::read(&side.path).await else { return not_found() };
        bytes
    };
    // Old Russian subtitles are often in Windows-1251: televisions get UTF-8, marked as such.
    let text = format!("\u{feff}{}", crate::media::subs::decode_text(&bytes).trim_start_matches('\u{feff}'));
    with_server(([(header::CONTENT_TYPE, "text/srt; charset=utf-8"), (header::CACHE_CONTROL, "no-cache")], text).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_identity_is_a_lasting_uuid() {
        let a = udn("3f9a0c1d2e4b5a6c");
        assert_eq!(a, udn("3f9a0c1d2e4b5a6c"));
        assert_ne!(a, udn("0000000000000000"));
        let u = a.strip_prefix("uuid:").unwrap();
        let parts: Vec<&str> = u.split('-').collect();
        assert_eq!(parts.iter().map(|p| p.len()).collect::<Vec<_>>(), vec![8, 4, 4, 4, 12], "{u}");
        assert!(parts[2].starts_with('5') && "89ab".contains(&parts[3][..1]), "{u}");
        assert!(u.chars().all(|c| c == '-' || c.is_ascii_hexdigit()));
    }

    #[test]
    fn named_televisions_are_home_addresses() {
        assert_eq!(clean_named("192.168.6.154, 192.168.6.20;192.168.6.154\n10.0.0.9").unwrap(), "192.168.6.154, 192.168.6.20, 10.0.0.9");
        assert_eq!(clean_named("  ").unwrap(), "");
        assert!(clean_named("8.8.8.8").is_err());
        assert!(clean_named("tv.local").is_err());
        assert!(clean_named("192.168.6.300").is_err());
    }

    #[test]
    fn televisions_are_named_by_what_they_say_of_themselves() {
        let ip: IpAddr = "192.168.6.40".parse().unwrap();
        let with = |pairs: &[(&'static str, &'static str)]| {
            let mut h = HeaderMap::new();
            for (k, v) in pairs {
                h.insert(*k, HeaderValue::from_static(v));
            }
            tv_name(&h, ip)
        };
        assert_eq!(with(&[("user-agent", "SEC_HHP_[TV] Samsung Q70 Series (55)/1.0 UPnP/1.0")]), "Samsung Q70 Series (55)");
        assert_eq!(
            with(&[("x-av-client-info", "av=5.0; cn=\"Samsung Electronics\"; mn=\"UE55RU7400\"; mv=\"1.0\"")]),
            "Samsung UE55RU7400"
        );
        assert_eq!(with(&[("friendlyname.dlna.org", "Living room"), ("user-agent", "VLC/3.0.20 LibVLC/3.0.20")]), "Living room");
        assert_eq!(with(&[("user-agent", "Linux/4.4 UPnP/1.0 LGE WebOS TV LGE_DLNA_SDK/1.6.0 DLNA/1.50")]), "LG TV");
        assert_eq!(with(&[("user-agent", "Kodi/20.2 (Linux; Android 11)")]), "Kodi");
        assert_eq!(with(&[]), "Player at 192.168.6.40");
    }

    #[test]
    fn a_jump_by_time_is_read_in_either_way_of_writing_it() {
        assert_eq!(parse_npt("npt=123.4-"), Some(123.4));
        assert_eq!(parse_npt("npt=0:02:03.500-"), Some(123.5));
        assert_eq!(parse_npt("npt=02:03-0:10:00"), Some(123.0));
        assert_eq!(parse_npt("npt=1:00:00.000-/7200.0"), Some(3600.0));
        assert_eq!(parse_npt("npt=-5"), None);
        assert_eq!(parse_npt("bytes=0-"), None);
        assert_eq!(parse_npt("npt=x-"), None);
    }

    #[test]
    fn only_the_beginning_of_a_film_counts_as_starting_it() {
        let range = |v: &'static str| {
            let mut h = HeaderMap::new();
            h.insert(header::RANGE, HeaderValue::from_static(v));
            from_the_start(&h)
        };
        assert!(from_the_start(&HeaderMap::new()));
        assert!(range("bytes=0-"));
        assert!(range("bytes=0-1023"));
        assert!(!range("bytes=1048576-"));
    }
}
