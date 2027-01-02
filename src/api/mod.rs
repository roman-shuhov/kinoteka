//! HTTP layer: the versioned JSON API under `/api/v1` plus the embedded web
//! client. Native apps use exactly the same API as the web client.

pub mod auth;
pub mod calendar;
pub mod cast;
pub mod cloud;
pub mod devices;
pub mod disk;
pub mod fetch;
pub mod items;
pub mod library;
pub mod live;
pub mod pin;
pub mod play;
pub mod portal;
pub mod settings_pin;
pub mod system;

use crate::access::{has_proxy_headers, Access, Reason, Seen};
use crate::auth::{Auth, Home, Outside, Role, Who, COOKIE};
use crate::config::Config;
use crate::db::Db;
use crate::images::Images;
use crate::media::hls::HlsManager;
use crate::media::tools::Tools;
use crate::plugins::{Events, PluginHost};
use crate::scan::Scanner;
use crate::settings_pin::Gate;
use crate::update::Updater;
use axum::body::Body;
use axum::extract::{ConnectInfo, DefaultBodyLimit, MatchedPath, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri, Version};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::{Arc, RwLock};

pub struct App {
    pub cfg: Config,
    pub db: Arc<Db>,
    pub scanner: Arc<Scanner>,
    /// The storage accounts whose folders the libraries scan, and the reads from them.
    pub cloud: Arc<crate::cloud::Cloud>,
    pub events: Events,
    pub plugins: Arc<PluginHost>,
    pub images: Images,
    pub hls: Arc<HlsManager>,
    pub tools: RwLock<Tools>,
    /// Set once the start-up look at ffmpeg has finished; until then `tools` says nothing yet.
    pub tools_probed: std::sync::atomic::AtomicBool,
    pub updater: Updater,
    /// Downloads of extras and theme music.
    pub pull: Arc<crate::pull::PullManager>,
    /// Keeps the studios', directors' and kept searches' collections up to date.
    pub smart: Arc<crate::smart::Smart>,
    /// Looking titles up on its own, when the owner has asked for that.
    pub autofetch: crate::autofetch::AutoFetch,
    /// Decides whether a connection comes from the home network.
    pub access: Access,
    /// What an app's own page puts in the address of a picture or a film to be allowed to show it (`passed`).
    pub pass: String,
    /// Televisions, and what plays on them.
    pub cast: Arc<crate::cast::Cast>,
    /// What goes out of each film a browser or an app plays itself.
    pub plays: crate::flow::Plays,
    /// Every answer counted, for the owner's page of what the server is doing.
    pub ops: Arc<crate::ops::Ops>,
    /// The titles opened with the adult PIN, and the wrong PINs in a row.
    pub pins: crate::pin::Pins,
    /// The settings PIN: whether one is set, and the browsers at home that entered it.
    pub settings_pin: crate::settings_pin::SettingsPin,
    /// Televisions and players that find the library by DLNA.
    pub dlna: crate::dlna::Dlna,
    /// Live television: playlists and their guides, the channels being watched, and recordings.
    pub live: Arc<crate::live::Live>,
    /// The provider's library of films and series: its answers, pictures and the films being relayed.
    pub portal: Arc<crate::portal::Portal>,
    /// Accounts, sessions and the access switches.
    pub auth: Auth,
    /// Phones and televisions paired at home.
    pub devices: crate::devices::Devices,
    /// The server's own certificate, for connections from outside.
    pub tls: Arc<crate::tls::Tls>,
    /// Where apps find the server from outside, as the router tells it.
    pub outside: crate::outside::Outside,
    /// Signalled when the owner changes how the server is reached from outside, so the router is asked again.
    pub outside_changed: tokio::sync::Notify,
    /// Signalled when the process should restart itself (after an update).
    pub restart: tokio::sync::Notify,
    pub started_at: i64,
}

impl App {
    /// What ffmpeg on this machine can do. Right after a start the look at it
    /// may still be running (a cold disk, a busy machine, a hardware test
    /// encode); a request that depends on the answer waits for it, for a
    /// bounded time, instead of concluding that nothing can be transcoded.
    pub async fn probed_tools(&self) -> Tools {
        for _ in 0..300 {
            if self.tools_probed.load(std::sync::atomic::Ordering::Acquire) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        let mut tools = self.tools.read().unwrap().clone();
        tools.converts = crate::media::decide::converts();
        tools
    }

    /// Puts what this server converts where every plan and menu reads it: what the machine manages by itself,
    /// unless Settings say otherwise (`transcode.video`: `auto`, `on` or `off`). At start, once ffmpeg was probed,
    /// and whenever the setting changes.
    pub fn apply_converts(&self) {
        let (machine, encoder) = {
            let tools = self.tools.read().unwrap();
            (tools.machine, tools.libx264 || tools.vaapi_device.is_some())
        };
        let converts = machine.with_setting(&self.db.setting_or("transcode.video", "auto"), encoder);
        crate::media::decide::set_converts(converts);
    }
}

pub type AppState = Arc<App>;

/// Runs synchronous work (SQLite, file system) without stalling the runtime.
pub fn blocking<T>(f: impl FnOnce() -> T) -> T {
    tokio::task::block_in_place(f)
}

#[derive(rust_embed::RustEmbed)]
#[folder = "web/"]
struct WebAssets;

/// One of the web client's own files, such as its icons.
pub(crate) fn asset(name: &str) -> Option<std::borrow::Cow<'static, [u8]>> {
    WebAssets::get(name).map(|f| f.data)
}

/// The web client never loads anything from another origin.
const CSP: &str = "default-src 'self'; img-src 'self' data: blob:; media-src 'self' blob:; style-src 'self' 'unsafe-inline'; \
                   script-src 'self'; connect-src 'self'; worker-src 'self' blob:; frame-ancestors 'self'; base-uri 'self'; form-action 'self'";

async fn static_handler(uri: Uri, req_headers: axum::http::HeaderMap) -> Response {
    let path = uri.path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };
    let Some(file) = WebAssets::get(path) else {
        return (StatusCode::NOT_FOUND, "not found").into_response();
    };
    let (data, etag) = if path.starts_with("tv/") && path.ends_with(".html") {
        let page = with_versions(path, &file.data);
        let etag = format!("\"{}\"", &crate::util::sha256_hex(page.as_bytes())[..24]);
        (page.into_bytes(), etag)
    } else {
        let etag = format!("\"{}\"", &crate::util::hex(&file.metadata.sha256_hash())[..24]);
        (file.data.into_owned(), etag)
    };
    if req_headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()) == Some(etag.as_str()) {
        return StatusCode::NOT_MODIFIED.into_response();
    }
    let mut res = Response::new(Body::from(data));
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(file.metadata.mimetype()).unwrap_or(HeaderValue::from_static("application/octet-stream")),
    );
    h.insert(header::ETAG, HeaderValue::from_str(&etag).unwrap());
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    if path.ends_with(".html") {
        h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(CSP));
    }
    res
}

/// A television page with `?v=` and the start of each script's and style sheet's hash after its name. A proxy in
/// front of the server can tell a television to keep scripts for hours without asking again (Cloudflare's "browser
/// cache TTL" makes it four hours, whatever the server says), and a new page with old scripts can break; a page that
/// always comes new and names its files by what is in them gets the files that go with it.
fn with_versions(page: &str, html: &[u8]) -> String {
    static LINK: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let link = LINK.get_or_init(|| regex::Regex::new(r#"\b(src|href)="([^"?#:]+\.(?:js|css))""#).unwrap());
    let dir = page.rfind('/').map_or("", |i| &page[..=i]);
    let html = String::from_utf8_lossy(html);
    link.replace_all(&html, |c: &regex::Captures| {
        let name = &c[2];
        let asset = match name.strip_prefix('/') {
            Some(from_root) => from_root.to_string(),
            None => format!("{dir}{name}"),
        };
        match WebAssets::get(&asset) {
            Some(f) => format!("{}=\"{name}?v={}\"", &c[1], &crate::util::hex(&f.metadata.sha256_hash())[..12]),
            None => c[0].to_string(),
        }
    })
    .into_owned()
}

/// `GET /tv`: the pages for a television's browser and remote, under `/tv/`.
async fn tv_redirect() -> Response {
    (StatusCode::PERMANENT_REDIRECT, [(header::LOCATION, "/tv/")]).into_response()
}

/// `GET /tv/`: the television pages' first page.
async fn tv_index(req_headers: axum::http::HeaderMap) -> Response {
    static_handler(Uri::from_static("/tv/index.html"), req_headers).await
}

/// `GET /tv/hello`: tells the app on an LG or Samsung television that a Kinoteka server with television pages is at
/// this address, before the app opens them, and that an app which carries its screens itself may use the API from them
/// (`app`, see [`Page`]). The app's own first page is a file on the television, so every origin may read this; it says
/// nothing but that, not even the server's name.
async fn tv_hello() -> Response {
    let mut res = Json(json!({ "product": "kinoteka", "tv": 1, "app": 1 })).into_response();
    let h = res.headers_mut();
    h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    h.insert("cross-origin-resource-policy", HeaderValue::from_static("cross-origin"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

async fn api_not_found() -> Response {
    (StatusCode::NOT_FOUND, Json(json!({ "error": "no such endpoint" }))).into_response()
}

fn host_only(authority: &str) -> String {
    let a = authority.trim().to_ascii_lowercase();
    if let Some(rest) = a.strip_prefix('[') {
        return rest.split(']').next().unwrap_or("").to_string(); // [::1]:8321
    }
    a.rsplit_once(':').filter(|(_, port)| port.chars().all(|c| c.is_ascii_digit())).map(|(h, _)| h.to_string()).unwrap_or(a)
}

/// Names a browser may legitimately use for a server on the home network.
/// Anything else is treated as a DNS-rebinding attempt and refused.
pub fn host_allowed(host: &str, extra: &[String]) -> bool {
    let h = host_only(host);
    if h.is_empty() || h == "localhost" || h.parse::<std::net::IpAddr>().is_ok() || !h.contains('.') {
        return true;
    }
    const LOCAL_SUFFIXES: &[&str] = &[".local", ".lan", ".home", ".home.arpa", ".internal", ".localdomain", ".localhost", ".ts.net"];
    LOCAL_SUFFIXES.iter().any(|s| h.ends_with(s)) || extra.iter().any(|e| e == "*" || e.eq_ignore_ascii_case(&h))
}

/// What a request needs before it is let through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    /// Everyone the server talks to at all: the web client's own files and
    /// the few calls needed to sign in.
    Anyone,
    /// Somebody who may watch.
    Viewer,
    /// Somebody who may manage the server.
    Admin,
}

/// The access table. Anything that is not listed needs an admin, so a new
/// endpoint stays closed until someone decides otherwise.
pub fn need(method: &Method, pattern: Option<&str>, path: &str) -> Need {
    let Some(pattern) = pattern else {
        // No route matched: the web client's files are public, unknown API paths are not.
        return if path == "/api" || path.starts_with("/api/") { Need::Admin } else { Need::Anyone };
    };
    // A television that finds the library by DLNA has nobody signed in. These answer only on the home network,
    // and only while the owner has DLNA switched on; they check that themselves.
    if pattern.starts_with("/dlna/") {
        return Need::Anyone;
    }
    // How ffmpeg, started by this server, reads a film kept with a storage service: it is let in by what only it
    // was told, from this machine alone, which the page checks itself. To anyone else it is not there.
    if pattern.starts_with("/cloud-read/") && matches!(*method, Method::GET | Method::HEAD) {
        return Need::Anyone;
    }
    // The television pages are files of the web client like any other, and say nothing by themselves.
    if matches!(pattern, "/tv" | "/tv/" | "/tv/hello") && matches!(*method, Method::GET | Method::HEAD) {
        return Need::Anyone;
    }
    let Some(p) = pattern.strip_prefix("/api/v1") else { return Need::Admin };
    let read = matches!(*method, Method::GET | Method::HEAD);
    match p {
        "/ping" | "/auth/me" if read => Need::Anyone,
        "/auth/login" | "/auth/logout" if *method == Method::POST => Need::Anyone,
        "/libraries"
        | "/home"
        | "/items"
        | "/items/{id}"
        | "/items/{id}/thumb"
        | "/items/{id}/photo"
        | "/images/{id}"
        | "/genres"
        | "/people/{id}"
        | "/people/{id}/image"
        | "/collections"
        | "/collections/{id}"
        | "/collections/{id}/art/{name}"
        | "/collections/{id}/media/{media}"
        | "/collections/{id}/theme"
        | "/search/suggest"
        | "/calendar/counts"
        | "/calendar/films"
        | "/calendar/genres"
        | "/calendar/films/{tmdb}"
        | "/calendar/films/{tmdb}/trailer"
        | "/calendar/picture"
        | "/calendar/people"
        | "/calendar/key"
        | "/fetch/progress"
        | "/files/{id}/stream"
        | "/files/{id}/frame"
        | "/files/{id}/subtitles/{track}"
        | "/hls/{sid}/{file}"
        | "/plays/{id}"
        | "/auth/sessions"
            if read =>
        {
            Need::Viewer
        }
        "/cast" | "/connect" | "/connect/qr.svg" | "/devices/self" if read => Need::Viewer,
        // Whoever may watch learns whether there is an adult PIN, and opens a title with it; setting it needs an admin.
        "/pin" if read => Need::Viewer,
        "/pin/unlock" if *method == Method::POST => Need::Viewer,
        // The settings PIN is entered by a browser at home that only watches without it; anyone locks them again.
        "/settings-pin/enter" if *method == Method::POST => Need::Viewer,
        "/settings-pin/leave" if *method == Method::POST => Need::Anyone,
        // A film of the release calendar pinned asks for its details, trailers and extras, never for a film: whoever may
        // watch pins one and unpins it, an app included (which only ever watches). Only pins can be unpinned.
        "/calendar/wanted" if *method == Method::POST => Need::Viewer,
        "/calendar/wanted/{item}" if *method == Method::DELETE => Need::Viewer,
        // Whoever looked at a film of the calendar says when they look away, so that its trailer is not pulled for nobody.
        "/calendar/films/{tmdb}/trailer" if *method == Method::DELETE => Need::Viewer,
        // Live television: whoever may watch sees the channels and their guide, tunes in, and keeps favourites.
        // Playlists, hiding channels and recording change what the server holds and fetches, and need an admin.
        "/live"
        | "/live/channels"
        | "/live/programmes"
        | "/live/channels/{id}/logo"
        | "/live/channels/{id}/guide"
        | "/live/play/{id}"
        | "/live/play/{id}/{file}"
        | "/live/recordings"
        | "/live/series"
            if read =>
        {
            Need::Viewer
        }
        "/live/channels/{id}/play" if *method == Method::POST => Need::Viewer,
        // The provider's library: whoever may watch browses it and plays from it, at home and away alike. Setting it
        // up and checking it need an admin.
        "/portal"
        | "/portal/root"
        | "/portal/list"
        | "/portal/search"
        | "/portal/item/{id}"
        | "/portal/continue"
        | "/portal/picture/{id}"
        | "/portal/relay/{id}/{n}"
            if read =>
        {
            Need::Viewer
        }
        "/portal/play" | "/portal/progress" | "/portal/match" if *method == Method::POST => Need::Viewer,
        // A film of the provider's library saved into the library, and the saves followed or called off: the
        // household's, an app's included (a guest's phone is refused by the handlers).
        "/portal/save" if *method == Method::POST => Need::Viewer,
        "/portal/saves" if read => Need::Viewer,
        "/portal/saves/{id}" if *method == Method::DELETE => Need::Viewer,
        "/portal/relay/{id}" if *method == Method::DELETE => Need::Viewer,
        "/live/channels/{id}/favorite" if matches!(*method, Method::POST | Method::DELETE) => Need::Viewer,
        "/live/play/{id}" if *method == Method::DELETE => Need::Viewer,
        // Pairing is for whoever may watch at home; the handler refuses it from outside.
        "/devices" if *method == Method::POST => Need::Viewer,
        // A guest pass is redeemed by a phone nobody knows yet: its key is what lets it in (the handler counts wrong
        // ones as wrong passwords). Passes are handed out by an admin or a phone allowed to: the handlers see to that.
        "/devices/redeem" if *method == Method::POST => Need::Anyone,
        "/devices/passes" if matches!(*method, Method::GET | Method::POST) => Need::Viewer,
        "/devices/passes/{id}" if *method == Method::DELETE => Need::Viewer,
        "/devices/self" if *method == Method::PUT => Need::Viewer,
        "/items/{id}/progress" | "/files/{id}/playback" | "/files/{id}/keep" | "/auth/password" | "/cast/play" | "/cast/control"
            if *method == Method::POST =>
        {
            Need::Viewer
        }
        // A television has nobody signed in: the key in the address is what lets it in.
        "/cast/media/{key}/{file}" => Need::Anyone,
        // Away from home an app drives a television near it itself.
        "/cast/away" if *method == Method::POST => Need::Viewer,
        "/cast/away/{key}" if matches!(*method, Method::POST | Method::DELETE) => Need::Viewer,
        "/items/{id}/played" if matches!(*method, Method::POST | Method::DELETE) => Need::Viewer,
        // What is in "Continue watching" is whoever watches' to tidy, as marking a title watched is.
        "/items/{id}/aside" | "/portal/item/{id}/aside" if matches!(*method, Method::POST | Method::DELETE) => Need::Viewer,
        "/hls/{sid}" | "/auth/sessions/{id}" if *method == Method::DELETE => Need::Viewer,
        _ => Need::Admin,
    }
}

/// The session token of a request: a native app's bearer token, or the web client's cookie.
fn session_token(h: &HeaderMap) -> Option<String> {
    if let Some(t) = h.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")) {
        return Some(t.trim().to_string());
    }
    for value in h.get_all(header::COOKIE) {
        for part in value.to_str().unwrap_or("").split(';') {
            if let Some((k, v)) = part.trim().split_once('=') {
                if k == COOKIE && !v.is_empty() {
                    return Some(v.to_string());
                }
            }
        }
    }
    None
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The header an app that carries its own screens sends with every call. A web site cannot send it here: a header of
/// one's own makes a browser ask first (a preflight), and only an app's own page is answered yes.
const APP_HEADER: &str = "x-kinoteka-app";

/// Whether a request comes from the screens an app carries inside itself (Kinoteka for Samsung televisions): files on
/// the device, not pages of this server, so what tells our own pages from another site's does not know them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    /// Not an app's own page.
    Other,
    /// A page whose origin is a file of the device (`file://`; some sets leave it empty). Browsers never let a web
    /// page say that of itself (a file opened in one is `null`), so these are also answered as CORS asks.
    File,
    /// A page of no origin (`null`) that sent the app's header. Older sets call an app's page that, and so does a
    /// frame any web site can make: it is let through because it could send the header, and a preflight from `null`
    /// is never answered yes, so no web site's frame can.
    Named,
}

impl Page {
    fn of(h: &HeaderMap) -> Page {
        match h.get(header::ORIGIN).map(|v| v.to_str().unwrap_or("?")) {
            Some("file://" | "") => Page::File,
            Some("null") if h.contains_key(APP_HEADER) => Page::Named,
            _ => Page::Other,
        }
    }
}

/// Lets a page of another origin read this answer. Never with cookies: `*` rules them out.
fn readable(res: &mut Response) {
    let h = res.headers_mut();
    h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    h.insert(header::ACCESS_CONTROL_EXPOSE_HEADERS, HeaderValue::from_static("content-length, content-range, accept-ranges, retry-after"));
    embeddable(res);
}

/// Lets a page of another origin show this answer as a picture or a film.
fn embeddable(res: &mut Response) {
    res.headers_mut().insert("cross-origin-resource-policy", HeaderValue::from_static("cross-origin"));
}

/// The answer to a browser that asks, before a call from an app's own page, whether it may make it.
fn preflight() -> Response {
    let mut res = StatusCode::NO_CONTENT.into_response();
    let h = res.headers_mut();
    h.insert(header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("GET, HEAD, POST, PUT, DELETE"));
    h.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, HeaderValue::from_static("authorization, content-type, range, x-kinoteka-app"));
    h.insert(header::ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static("600"));
    readable(&mut res);
    res
}

/// Whether this address of a picture or a film may be shown by a page of another origin. A picture is asked for with
/// no word of the page it is for, so an app's own page puts the server's `pass` in the address (`GET /auth/me` tells
/// it, which no other site can read). What a stream's address holds is as hard to guess, and its parts are named in
/// playlists that know no pass.
fn passed(app: &App, path: &str, query: Option<&str>) -> bool {
    if ["/api/v1/hls/", "/api/v1/live/play/", "/api/v1/portal/relay/"].iter().any(|p| path.starts_with(p)) {
        return true;
    }
    query.is_some_and(|q| q.split('&').filter_map(|part| part.strip_prefix("pass=")).any(|p| !p.is_empty() && p == app.pass))
}

/// How a connection reached the server: over its own TLS, or plain. Set for each connection by the listener.
#[derive(Clone, Copy, Debug, Default)]
pub struct Transport {
    pub tls: bool,
}

/// Why a connection from outside is turned away.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refused {
    /// Outside access is off.
    Off,
    /// Only paired devices may come in from outside, and this is none.
    DevicesOnly,
    /// A paired device its owner has not allowed out (yet).
    DeviceNotAllowed,
    /// A paired device over plain HTTP: from outside, only the server's TLS.
    Plain,
}

/// The answer to a connection from outside that is not let in.
fn refusal(seen: &Seen, is_api: bool, refused: Refused) -> Response {
    let why = seen.reason.explain();
    if is_api {
        let error = match refused {
            Refused::Off => "this server only answers on its home network",
            Refused::DevicesOnly => "from outside the home network, this server only lets in phones and televisions paired at home",
            Refused::DeviceNotAllowed => {
                "this device may not connect from outside the home network yet: the owner can allow it under Settings → Phones and other devices"
            }
            Refused::Plain => "from outside the home network, connect over https",
        };
        let body = json!({ "error": error, "refused": true, "address": seen.ip.to_string(), "why": why, "device": matches!(refused, Refused::DeviceNotAllowed) });
        return (StatusCode::FORBIDDEN, Json(body)).into_response();
    }
    let page = format!(
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>Not available from here</title>\
         <body style=\"margin:0;min-height:100vh;display:grid;place-items:center;background:#0f1d18;color:#f1e9d6;font:17px/1.5 system-ui,sans-serif\">\
         <main style=\"max-width:32rem;padding:2rem\"><h1 style=\"font-size:1.6rem;font-weight:500;margin:0 0 1rem\">This library only opens at home</h1>\
         <p>The server answers connections from its home network and refuses all others. Yours comes from <strong>{}</strong>.</p>\
         <p>{}</p><p style=\"opacity:.7\">The owner can allow outside connections, with sign-in, under Settings → Access.</p></main></body></html>",
        html_escape(&seen.ip.to_string()),
        html_escape(why)
    );
    let mut res = (StatusCode::FORBIDDEN, page).into_response();
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

fn harden(res: &mut Response) {
    let h = res.headers_mut();
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    // Other sites cannot embed our images or video, even without reading them; what is handed to a television says otherwise.
    if !h.contains_key("cross-origin-resource-policy") {
        h.insert("cross-origin-resource-policy", HeaderValue::from_static("same-origin"));
    }
}

/// Every request passes here first: [`admit`] says whether it is let in, and what comes back says which pages of
/// another origin may use it. Those are an app's own page and, in a public demo, any page: everything there is public.
async fn guard(State(app): State<AppState>, peer: ConnectInfo<SocketAddr>, req: Request, next: Next) -> Response {
    let path = req.uri().path();
    if !path.starts_with("/api/") {
        return admit(app, peer, req, next).await;
    }
    let open = app.cfg.demo.is_some() || Page::of(req.headers()) == Page::File;
    let shown = matches!(*req.method(), Method::GET | Method::HEAD) && passed(&app, path, req.uri().query());
    let mut res = admit(app, peer, req, next).await;
    if open {
        readable(&mut res);
    } else if shown {
        embeddable(&mut res);
    }
    res
}

/// In order: where does a request come from, is that allowed at all, was it
/// forged by another site, who is signed in, and may they do this.
async fn admit(app: AppState, ConnectInfo(peer): ConnectInfo<SocketAddr>, mut req: Request, next: Next) -> Response {
    let page = Page::of(req.headers());
    let asking = *req.method() == Method::OPTIONS && req.headers().contains_key(header::ACCESS_CONTROL_REQUEST_METHOD);
    let host = req.headers().get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let path = req.uri().path().to_string();
    let is_api = path == "/api" || path.starts_with("/api/");

    let mut seen = app.access.classify(peer.ip(), req.headers());
    if seen.home && !seen.via_proxy && req.version() < Version::HTTP_11 {
        // No browser or player speaks HTTP/1.0 any more, but nginx does to
        // the server behind it unless told otherwise, and it adds no headers
        // of its own. Without this, everyone it forwards would look local.
        seen.home = false;
        seen.reason = Reason::UnknownProxy;
    }
    if seen.home && !host_allowed(&host, &app.cfg.allowed_hosts) {
        // A browser at home that was steered here under a foreign name
        // (DNS rebinding) gets none of the home network's privileges.
        seen.home = false;
        seen.reason = Reason::ForeignHost;
    }
    // The server's own plugins call back with the token they were handed:
    // straight from this machine, not through anything that forwards.
    let token = session_token(req.headers());
    let plugin = peer.ip().to_canonical().is_loopback()
        && !has_proxy_headers(req.headers())
        && token.as_deref().is_some_and(|t| app.auth.is_plugin_token(t));
    // So do the programs this server starts to read a film kept with a storage service (ffmpeg, ffprobe): by a word
    // only they were told, straight from this machine — where the machine's own address is a proxy's, such a request
    // would otherwise pass for one from outside. `cloud::read` looks at the word again, and serves nothing else.
    let own_read = !has_proxy_headers(req.headers())
        && path.strip_prefix("/cloud-read/").and_then(|rest| rest.split('/').next()).is_some_and(|word| app.cloud.admits(word, peer.ip()));
    if plugin || own_read {
        seen.home = true;
        seen.reason = Reason::HomeRange;
    }
    if req.extensions().get::<Transport>().is_some_and(|t| t.tls) {
        seen.https = true;
    }
    if let (Some(demo), false) = (&app.cfg.demo, plugin) {
        if asking && is_api {
            return preflight();
        }
        return demo_guard(demo, seen, req, next, &path, is_api).await;
    }
    let modes = app.auth.modes();
    // A paired app's token is what lets a device in from outside, so it is looked at before anything is refused.
    let device = if plugin { None } else { token.as_deref().and_then(|t| app.devices.resolve(t, &seen)) };
    if !seen.home {
        // A guest pass is redeemed from wherever its phone is, its key the credential: over the server's own TLS only.
        let redeeming = *req.method() == Method::POST && path == "/api/v1/devices/redeem";
        let refused = match (modes.outside, &device) {
            (Outside::Off, _) => Some(Refused::Off),
            (_, Some(d)) if !d.outside => Some(Refused::DeviceNotAllowed),
            (_, Some(_)) if !seen.https => Some(Refused::Plain),
            (_, None) if redeeming => (!seen.https).then_some(Refused::Plain),
            (Outside::Devices, None) => Some(Refused::DevicesOnly),
            _ => None,
        };
        if let Some(refused) = refused {
            if app.access.note_refusal(seen.ip) {
                tracing::info!("refused a connection from {} ({:?}; {:?})", seen.ip, refused, seen.reason);
            }
            let mut res = refusal(&seen, is_api, refused);
            harden(&mut res);
            return res;
        }
    }

    if asking && is_api && page == Page::File {
        return preflight();
    }

    // Requests that change state must come from our own pages, an app's own
    // among them (or from a non-browser client, which sends neither header).
    if page == Page::Other && !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS) {
        let cross = match req.headers().get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
            Some(origin) => !origin.split("://").nth(1).unwrap_or(origin).eq_ignore_ascii_case(host.trim()),
            None => req.headers().get("sec-fetch-site").and_then(|v| v.to_str().ok()).is_some_and(|v| v == "cross-site"),
        };
        if cross {
            let mut res = (StatusCode::FORBIDDEN, Json(json!({ "error": "cross-site request refused" }))).into_response();
            harden(&mut res);
            return res;
        }
    }

    let (user, session) = match (&device, token.filter(|_| !plugin)) {
        (Some(d), _) => (d.user.clone(), None),
        (None, Some(t)) => match app.auth.session(&t, &seen) {
            Some((user, session)) => (Some(user), Some(session)),
            None => (None, None),
        },
        (None, None) => (None, None),
    };
    // At home with the home network open everyone manages, unless the owner set a settings PIN: then a browser that
    // entered it does, and everyone else watches.
    let gate = (!plugin && device.is_none() && user.is_none() && seen.home && modes.home == Home::Open && app.settings_pin.is_set())
        .then(|| if app.settings_pin.entered(req.headers()) { Gate::Entered } else { Gate::Locked });
    let role = match (&user, seen.home, modes.home) {
        _ if plugin => Some(Role::Admin),
        // An app only ever watches, whoever paired it.
        _ if device.is_some() => Some(Role::Viewer),
        (Some(u), _, _) => Some(u.role),
        (None, true, Home::Open) if gate == Some(Gate::Locked) => Some(Role::Viewer),
        (None, true, Home::Open) => Some(Role::Admin),
        (None, true, Home::Watch) => Some(Role::Viewer),
        _ => None,
    };
    // An app's own page only ever watches, before it is paired too.
    let role = if page == Page::Other || plugin { role } else { role.map(|_| Role::Viewer) };
    let pattern = req.extensions().get::<MatchedPath>().map(|m| m.as_str().to_string());
    let denied = match (need(req.method(), pattern.as_deref(), &path), role) {
        (Need::Anyone, _) => None,
        (_, None) => Some((StatusCode::UNAUTHORIZED, json!({ "error": "sign in to continue", "sign_in": true }))),
        (Need::Admin, Some(Role::Viewer)) => {
            Some((StatusCode::FORBIDDEN, json!({ "error": "this needs an admin account", "admin": true })))
        }
        _ => None,
    };
    let denied = denied.or_else(|| {
        let p = pattern.as_deref()?;
        device
            .as_ref()
            .filter(|_| !media_only_allows(&app, p, &path))
            .map(|_| (StatusCode::FORBIDDEN, json!({ "error": "apps show films and videos; photos stay on the web client at home" })))
    });
    if let Some((status, body)) = denied {
        let mut res = (status, Json(body)).into_response();
        res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        harden(&mut res);
        return res;
    }
    let admin = role == Some(Role::Admin);
    req.extensions_mut().insert(Who { seen, user, session, role, device, gate });
    let mut res = next.run(req).await;
    // A DLNA fault is an answer, sent with 500 as SOAP has it: it passes as it is.
    if res.status() == StatusCode::INTERNAL_SERVER_ERROR && !admin && !path.starts_with("/dlna/") {
        // What went wrong inside the server (paths, SQL) is for admins and the log.
        res = (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": "the server ran into a problem; its log has the details" })))
            .into_response();
    }
    harden(&mut res);
    res
}

/// A public demo's door: whoever comes, from wherever, may look and watch as one who watches at home without signing
/// in, and is refused anything else (`crate::demo::answer`). Nobody is anybody: a token sent along is not looked at,
/// and what a player tells of how far it got is dropped.
async fn demo_guard(demo: &crate::demo::Demo, mut seen: Seen, mut req: Request, next: Next, path: &str, is_api: bool) -> Response {
    use crate::demo::Answer;
    // Nobody is at home in a demo, wherever the request seems to come from (a proxy in front of it, say).
    seen.home = false;
    let answer = if is_api && !demo.is_ready() {
        let mut res =
            (StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "error": "the demo is being set up; it opens in a minute", "demo": true })))
                .into_response();
        res.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from_static("30"));
        Some(res)
    } else {
        let pattern = req.extensions().get::<MatchedPath>().map(|m| m.as_str().to_string());
        match crate::demo::answer(req.method(), pattern.as_deref(), path) {
            Answer::Pass => None,
            Answer::Quiet => Some(StatusCode::NO_CONTENT.into_response()),
            Answer::Refuse => Some((StatusCode::FORBIDDEN, Json(json!({ "error": crate::demo::REFUSED, "demo": true }))).into_response()),
        }
    };
    if let Some(mut res) = answer {
        res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        harden(&mut res);
        return res;
    }
    req.extensions_mut().insert(Who { seen, user: None, session: None, role: Some(Role::Viewer), device: None, gate: None });
    let mut res = next.run(req).await;
    if res.status() == StatusCode::INTERNAL_SERVER_ERROR {
        res = (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": "the server ran into a problem; its log has the details" })))
            .into_response();
    }
    harden(&mut res);
    res
}

/// Whether an app may make this request: nothing of a library of photos.
fn media_only_allows(app: &App, pattern: &str, path: &str) -> bool {
    let id = || path.split('/').nth(4).and_then(|s| s.parse::<i64>().ok());
    let check =
        |f: fn(&rusqlite::Connection, i64) -> bool| id().is_some_and(|id| blocking(|| app.db.get().map(|c| f(&c, id)).unwrap_or(false)));
    match pattern {
        "/api/v1/items/{id}/photo" => false,
        "/api/v1/items/{id}"
        | "/api/v1/items/{id}/thumb"
        | "/api/v1/items/{id}/progress"
        | "/api/v1/items/{id}/played"
        | "/api/v1/items/{id}/aside" => check(crate::devices::item_is_media),
        "/api/v1/files/{id}/stream"
        | "/api/v1/files/{id}/frame"
        | "/api/v1/files/{id}/playback"
        | "/api/v1/files/{id}/keep"
        | "/api/v1/files/{id}/subtitles/{track}" => check(crate::devices::file_is_media),
        _ => true,
    }
}

/// Removes server file paths from a response meant for someone who only watches.
pub fn redact(v: &mut Value) {
    match v {
        Value::Object(map) => {
            map.remove("path");
            map.remove("paths");
            map.values_mut().for_each(redact);
        }
        Value::Array(list) => list.iter_mut().for_each(redact),
        _ => {}
    }
}

pub fn router(state: AppState) -> Router {
    const MB: usize = 1024 * 1024;
    let api = Router::new()
        .route("/ping", get(system::ping))
        .route("/auth/me", get(auth::me))
        .route("/auth/login", post(auth::login))
        .route("/auth/logout", post(auth::logout))
        .route("/auth/password", post(auth::change_password))
        .route("/auth/sessions", get(auth::sessions))
        .route("/auth/sessions/{id}", delete(auth::session_revoke))
        .route("/access", get(auth::access_get).put(auth::access_put))
        .route("/access/outside/lookup", post(auth::outside_lookup))
        .route("/devices", get(devices::list).post(devices::pair))
        .route("/devices/self", get(devices::this_one).put(devices::this_one_update))
        .route("/devices/passes", get(devices::passes_list).post(devices::pass_make))
        .route("/devices/passes/{id}", delete(devices::pass_take_back))
        .route("/devices/redeem", post(devices::redeem))
        .route("/devices/{id}", put(devices::update).delete(devices::remove))
        .route("/devices/{id}/log", get(devices::log))
        .route("/setup", get(system::setup_state))
        .route("/setup/finish", post(system::setup_finish))
        .route("/users", get(auth::users).post(auth::user_create))
        .route("/users/{id}", put(auth::user_update).delete(auth::user_delete))
        .route("/system/info", get(system::info))
        .route("/settings", get(system::get_settings).put(system::put_settings))
        .route("/libraries", get(library::list).post(library::create))
        .route("/libraries/{id}", put(library::update).delete(library::remove))
        .route("/libraries/{id}/scan", post(library::scan))
        .route("/scan", post(library::scan_all))
        .route("/scan/status", get(library::scan_status))
        .route("/fs/browse", get(library::browse))
        .route("/cloud", get(cloud::list))
        .route("/cloud/begin", post(cloud::begin))
        .route("/cloud/finish", post(cloud::finish))
        .route("/cloud/{id}", delete(cloud::remove))
        .route("/cloud/{id}/folders", get(cloud::folders))
        .route("/home", get(library::home))
        .route("/items", get(items::list))
        .route("/items/{id}", get(items::detail).put(items::update))
        .route("/items/{id}/progress", post(items::progress))
        .route("/items/{id}/played", post(items::mark_played).delete(items::mark_unplayed))
        .route("/items/{id}/aside", post(items::set_aside).delete(items::put_back))
        .route("/items/{id}/images/{kind}", post(items::upload_image).layer(DefaultBodyLimit::max(40 * MB)))
        .route("/items/{id}/thumb", get(play::item_thumb))
        .route("/items/{id}/photo", get(play::item_photo))
        .route("/items/{id}/fetch/search", get(fetch::search))
        .route("/items/{id}/fetch", post(fetch::apply))
        .route("/fetch", get(fetch::auto_status))
        .route("/fetch/progress", get(fetch::auto_progress))
        .route("/items/{id}/fetch/auto", post(fetch::auto_one))
        .route("/items/{id}/disk", get(disk::disk_plan).delete(disk::disk_delete))
        .route("/fetch/run", post(fetch::auto_run))
        .route("/fetch/stop", post(fetch::auto_stop))
        .route("/items/{id}/pull", get(fetch::pull_list).post(fetch::pull_start))
        .route("/pulls", get(fetch::pull_jobs))
        .route("/files/{id}", delete(fetch::pull_remove))
        .route("/items/{id}/actions/{plugin}", post(system::run_action))
        .route("/images/{id}", get(play::image).delete(items::delete_image))
        .route("/images/{id}/select", put(items::select_image))
        .route("/genres", get(items::genres))
        .route("/people/{id}", get(items::person))
        .route("/people/{id}/image", get(play::person_image))
        .route("/collections", get(items::collections).post(items::create_collection))
        .route("/calendar/counts", get(calendar::counts))
        .route("/calendar/films", get(calendar::films))
        .route("/calendar/genres", get(calendar::genres))
        .route("/calendar/films/{tmdb}", get(calendar::film))
        .route("/calendar/films/{tmdb}/trailer", get(calendar::film_trailer).delete(calendar::drop_trailer))
        .route("/calendar/picture", get(calendar::picture))
        .route("/calendar/people", get(calendar::people))
        .route("/calendar/key", get(calendar::key))
        .route("/calendar/wanted", post(calendar::pin_film))
        .route("/calendar/wanted/{item}", delete(calendar::unpin_film))
        .route("/collections/candidates", get(items::collection_candidates))
        .route("/collections/candidates/picture", get(items::candidate_picture))
        .route("/collections/{id}", get(items::collection).put(items::update_collection).delete(items::delete_collection))
        .route("/collections/{id}/items", post(items::collection_add))
        .route("/collections/{id}/items/{item}", delete(items::collection_remove))
        .route("/collections/{id}/art/{name}", get(items::collection_art))
        .route("/collections/{id}/theme", get(items::collection_theme))
        .route("/collections/{id}/media/{media}", get(items::collection_media).delete(items::collection_media_remove))
        .route("/collections/{id}/fetch", post(items::collection_fetch))
        .route("/items/{id}/hide", post(items::hide).delete(items::unhide))
        .route("/search/suggest", get(items::suggest))
        .route("/pin", get(pin::get).put(pin::put).delete(pin::delete))
        .route("/pin/unlock", post(pin::unlock))
        .route("/settings-pin", put(settings_pin::put).delete(settings_pin::delete))
        .route("/settings-pin/enter", post(settings_pin::enter))
        .route("/settings-pin/leave", post(settings_pin::leave))
        .route("/files/{id}/stream", get(play::stream))
        .route("/files/{id}/frame", get(play::file_frame))
        .route("/files/{id}/playback", post(play::playback))
        .route("/files/{id}/keep", post(play::keep))
        .route("/files/{id}/subtitles/{track}", get(play::subtitle))
        .route("/hls/{sid}/{file}", get(play::hls_file))
        .route("/hls/{sid}", delete(play::hls_close))
        .route("/plays/{id}", get(play::play_flow))
        .route("/sessions", get(play::sessions))
        .route("/connect", get(system::connect))
        .route("/connect/qr.svg", get(system::connect_qr))
        .route("/cast", get(cast::list))
        .route("/cast/play", post(cast::play_on))
        .route("/cast/control", post(cast::control))
        .route("/cast/tvs", post(cast::add))
        .route("/cast/tvs/{id}", delete(cast::remove))
        .route("/cast/media/{key}/{file}", get(cast::media).options(cast::media))
        .route("/cast/away", post(cast::away_start))
        .route("/cast/away/{key}", post(cast::away_beat).delete(cast::away_end))
        .route("/live", get(live::summary))
        .route("/live/sources", get(live::sources).post(live::source_add).layer(DefaultBodyLimit::max(32 * MB)))
        .route("/live/sources/{id}", put(live::source_update).delete(live::source_remove))
        .route("/live/sources/{id}/refresh", post(live::source_refresh))
        .route("/live/groups", get(live::groups))
        .route("/live/channels", get(live::channels))
        .route("/live/programmes", get(live::find_programmes))
        .route("/live/channels/hide", post(live::hide))
        .route("/live/channels/{id}/logo", get(live::logo))
        .route("/live/channels/{id}/guide", get(live::guide))
        .route("/live/channels/{id}/favorite", post(live::favorite).delete(live::unfavorite))
        .route("/live/channels/{id}/play", post(live::play))
        .route("/live/play/{id}", get(live::play_status).delete(live::play_leave))
        .route("/live/play/{id}/{file}", get(live::play_file))
        .route("/live/recordings", get(live::recordings).post(live::record))
        .route("/live/recordings/{id}", delete(live::recording_remove))
        .route("/live/recordings/{id}/stop", post(live::recording_stop))
        .route("/live/recordings/{id}/move", post(live::recording_move))
        .route("/live/series", get(live::series).post(live::series_add))
        .route("/live/series/{id}", put(live::series_change).delete(live::series_remove))
        .route("/portal", get(portal::summary))
        .route("/portal/source", put(portal::source_set).delete(portal::source_remove))
        .route("/portal/check", post(portal::check))
        .route("/portal/root", get(portal::root))
        .route("/portal/list", get(portal::list))
        .route("/portal/search", get(portal::search))
        .route("/portal/item/{id}", get(portal::item))
        .route("/portal/continue", get(portal::to_continue))
        .route("/portal/item/{id}/aside", post(portal::set_aside).delete(portal::put_back))
        .route("/portal/picture/{id}", get(portal::picture))
        .route("/portal/play", post(portal::play))
        .route("/portal/progress", post(portal::progress))
        .route("/portal/relay/{id}", delete(portal::relay_close))
        .route("/portal/relay/{id}/{n}", get(portal::relay_part))
        .route("/portal/save", post(portal::save))
        .route("/portal/saves", get(portal::saves))
        .route("/portal/saves/{id}", delete(portal::save_drop))
        .route("/portal/match", post(portal::find_films))
        .route("/dlna", get(crate::dlna::status))
        .route("/plugins", get(system::plugins))
        .route("/plugins/{id}/enabled", put(system::plugin_enable))
        .route("/tmdb/image", get(fetch::proxy_image))
        .route("/update", get(system::update_status))
        .route("/update/check", post(system::update_check))
        .route("/update/apply", post(system::update_apply))
        .route("/update/upload", post(system::update_upload).layer(DefaultBodyLimit::max(512 * MB)))
        .route("/ops", get(system::ops))
        .fallback(api_not_found);

    Router::new()
        .nest("/api/v1", api)
        .merge(crate::dlna::routes())
        .route("/cloud-read/{secret}/{*path}", get(cloud::read))
        .route("/tv", get(tv_redirect))
        .route("/tv/", get(tv_index))
        .route("/tv/hello", get(tv_hello))
        .fallback(static_handler)
        .layer(middleware::from_fn_with_state(state.clone(), guard))
        // Outermost, so that what the guard turns away is counted too.
        .layer(middleware::from_fn_with_state(state.clone(), count))
        .with_state(state)
}

/// Counts every answer for the owner's page of what the server is doing: one more of its kind, how long it was
/// waited for, and its bytes as they leave. The page's own asking is left out, so that looking does not add.
async fn count(State(app): State<AppState>, req: Request, next: Next) -> Response {
    let path = req.uri().path();
    if path == "/api/v1/ops" {
        return next.run(req).await;
    }
    let kind = crate::ops::Kind::of(path);
    let started = std::time::Instant::now();
    let res = next.run(req).await;
    app.ops.answered(kind, res.status().as_u16(), started.elapsed());
    crate::ops::counted(res, &app.ops, kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_television_page_names_its_scripts_by_what_is_in_them() {
        let page = WebAssets::get("tv/index.html").unwrap();
        let html = with_versions("tv/index.html", &page.data);
        let ui = WebAssets::get("tv/js/ui.js").unwrap();
        let v = &crate::util::hex(&ui.metadata.sha256_hash())[..12];
        assert!(html.contains(&format!("src=\"js/ui.js?v={v}\"")), "{html}");
        assert!(html.contains("href=\"tv.css?v="), "{html}");
        assert!(!html.contains("src=\"js/ui.js\""), "{html}");
        assert!(html.contains("href=\"img/mark.svg\""), "only scripts and style sheets: {html}");
    }

    #[test]
    fn an_apps_own_page_is_told_from_a_web_sites() {
        let of = |headers: &[(&'static str, &'static str)]| {
            let mut h = HeaderMap::new();
            for (name, value) in headers {
                h.insert(*name, HeaderValue::from_static(value));
            }
            Page::of(&h)
        };
        // A Samsung set says a file of its own asks; older ones leave the origin empty.
        assert_eq!(of(&[("origin", "file://")]), Page::File);
        assert_eq!(of(&[("origin", "")]), Page::File);
        // "null" is what a frame of any web site can say as well: only the app's header, which such a frame would have
        // to ask leave for, tells them apart.
        assert_eq!(of(&[("origin", "null")]), Page::Other);
        assert_eq!(of(&[("origin", "null"), (APP_HEADER, "tizen")]), Page::Named);
        // A web site stays one, whatever else it says.
        assert_eq!(of(&[("origin", "https://evil.example"), (APP_HEADER, "tizen")]), Page::Other);
        assert_eq!(of(&[("origin", "http://file://"), (APP_HEADER, "tizen")]), Page::Other);
        assert_eq!(of(&[(APP_HEADER, "tizen")]), Page::Other);
    }

    #[test]
    fn the_television_pages_are_as_open_as_the_web_client() {
        for (method, pattern, path) in [
            (Method::GET, Some("/tv"), "/tv"),
            (Method::GET, Some("/tv/"), "/tv/"),
            (Method::HEAD, Some("/tv/hello"), "/tv/hello"),
            (Method::GET, None, "/tv/js/base.js"),
            (Method::GET, None, "/js/to-tv.js"),
        ] {
            assert_eq!(need(&method, pattern, path), Need::Anyone, "{method} {path}");
        }
        // Asking is all there is: nothing may be sent there, and the API stays as closed as it was.
        assert_eq!(need(&Method::POST, Some("/tv/hello"), "/tv/hello"), Need::Admin);
        assert_eq!(need(&Method::GET, None, "/api/tv"), Need::Admin);
    }

    #[test]
    fn whoever_watches_may_tune_in_and_only_an_admin_changes_what_is_fetched() {
        let need_of = |method: Method, pattern: &str| need(&method, Some(&format!("/api/v1{pattern}")), "/api/v1/live");
        for (method, pattern) in [
            (Method::GET, "/live"),
            (Method::GET, "/live/channels"),
            (Method::GET, "/live/programmes"),
            (Method::GET, "/live/channels/{id}/logo"),
            (Method::GET, "/live/channels/{id}/guide"),
            (Method::POST, "/live/channels/{id}/play"),
            (Method::POST, "/live/channels/{id}/favorite"),
            (Method::DELETE, "/live/channels/{id}/favorite"),
            (Method::GET, "/live/play/{id}"),
            (Method::GET, "/live/play/{id}/{file}"),
            (Method::DELETE, "/live/play/{id}"),
            (Method::GET, "/live/recordings"),
            (Method::GET, "/live/series"),
        ] {
            assert_eq!(need_of(method.clone(), pattern), Need::Viewer, "{method} {pattern}");
        }
        // A playlist's link holds the subscription's key; recording fills the disk; hiding changes what everyone sees.
        for (method, pattern) in [
            (Method::GET, "/live/sources"),
            (Method::POST, "/live/sources"),
            (Method::PUT, "/live/sources/{id}"),
            (Method::DELETE, "/live/sources/{id}"),
            (Method::POST, "/live/sources/{id}/refresh"),
            (Method::GET, "/live/groups"),
            (Method::POST, "/live/channels/hide"),
            (Method::POST, "/live/recordings"),
            (Method::DELETE, "/live/recordings/{id}"),
            (Method::POST, "/live/recordings/{id}/stop"),
            (Method::POST, "/live/recordings/{id}/move"),
            (Method::POST, "/live/series"),
            (Method::PUT, "/live/series/{id}"),
            (Method::DELETE, "/live/series/{id}"),
            (Method::POST, "/live/channels"),
            (Method::PUT, "/live/play/{id}"),
        ] {
            assert_eq!(need_of(method.clone(), pattern), Need::Admin, "{method} {pattern}");
        }
    }

    #[test]
    fn whoever_watches_may_pin_a_film_of_the_calendar_and_unpin_it() {
        let need_of = |method: Method, pattern: &str| need(&method, Some(&format!("/api/v1{pattern}")), "/api/v1/calendar/wanted");
        assert_eq!(need_of(Method::POST, "/calendar/wanted"), Need::Viewer);
        assert_eq!(need_of(Method::DELETE, "/calendar/wanted/{item}"), Need::Viewer);
        assert_eq!(need_of(Method::GET, "/calendar/wanted"), Need::Admin);
        // A look at a film before it is pinned, and its trailer: for whoever watches, as the calendar is.
        assert_eq!(need_of(Method::GET, "/calendar/films/{tmdb}"), Need::Viewer);
        assert_eq!(need_of(Method::GET, "/calendar/films/{tmdb}/trailer"), Need::Viewer);
        assert_eq!(need_of(Method::DELETE, "/calendar/films/{tmdb}/trailer"), Need::Viewer);
        assert_eq!(need_of(Method::POST, "/calendar/films/{tmdb}"), Need::Admin);
        // The genres it can be narrowed to: for whoever watches, as the calendar is (a television, an app, a guest).
        for pattern in ["/calendar/counts", "/calendar/films", "/calendar/genres", "/calendar/people"] {
            assert_eq!(need_of(Method::GET, pattern), Need::Viewer, "{pattern}");
        }
    }

    #[test]
    fn storage_accounts_are_an_admins_and_the_servers_own_reads_check_themselves() {
        // Connecting an account, listing its folders and taking it away: an admin, on every one of them.
        for (method, pattern) in [
            (Method::GET, "/cloud"),
            (Method::POST, "/cloud/begin"),
            (Method::POST, "/cloud/finish"),
            (Method::DELETE, "/cloud/{id}"),
            (Method::GET, "/cloud/{id}/folders"),
        ] {
            assert_eq!(need(&method, Some(&format!("/api/v1{pattern}")), "/api/v1/cloud"), Need::Admin, "{pattern}");
        }
        // What ffmpeg reads a stored film through is let in by the page itself (a word only it was told, from this
        // machine), and only to read.
        let read = "/cloud-read/{secret}/{*path}";
        assert_eq!(need(&Method::GET, Some(read), "/cloud-read/x/cloud:1/a.mkv"), Need::Anyone);
        assert_eq!(need(&Method::HEAD, Some(read), "/cloud-read/x/cloud:1/a.mkv"), Need::Anyone);
        assert_eq!(need(&Method::POST, Some(read), "/cloud-read/x/cloud:1/a.mkv"), Need::Admin);
        // A film kept with a service plays for whoever watches, as every film does.
        assert_eq!(need(&Method::GET, Some("/api/v1/files/{id}/stream"), "/api/v1/files/3/stream"), Need::Viewer);
    }

    #[test]
    fn whoever_watches_may_tidy_continue_watching() {
        for pattern in ["/api/v1/items/{id}/aside", "/api/v1/portal/item/{id}/aside"] {
            for method in [Method::POST, Method::DELETE] {
                assert_eq!(need(&method, Some(pattern), "/api/v1/items/3/aside"), Need::Viewer, "{method} {pattern}");
            }
            assert_eq!(need(&Method::PUT, Some(pattern), "/api/v1/items/3/aside"), Need::Admin);
        }
    }

    #[test]
    fn the_settings_pin_is_entered_by_whoever_watches_and_set_only_by_an_admin() {
        let need_of = |method: Method, pattern: &str| need(&method, Some(&format!("/api/v1{pattern}")), "/api/v1/settings-pin");
        assert_eq!(need_of(Method::POST, "/settings-pin/enter"), Need::Viewer);
        assert_eq!(need_of(Method::POST, "/settings-pin/leave"), Need::Anyone);
        assert_eq!(need_of(Method::PUT, "/settings-pin"), Need::Admin);
        assert_eq!(need_of(Method::DELETE, "/settings-pin"), Need::Admin);
    }

    #[test]
    fn whoever_watches_may_open_the_providers_library_and_save_from_it_and_only_an_admin_sets_it_up() {
        let need_of = |method: Method, pattern: &str| need(&method, Some(&format!("/api/v1{pattern}")), "/api/v1/portal");
        for (method, pattern) in [
            (Method::GET, "/portal"),
            (Method::GET, "/portal/root"),
            (Method::GET, "/portal/list"),
            (Method::GET, "/portal/search"),
            (Method::GET, "/portal/item/{id}"),
            (Method::GET, "/portal/continue"),
            (Method::GET, "/portal/picture/{id}"),
            (Method::POST, "/portal/play"),
            (Method::POST, "/portal/progress"),
            (Method::POST, "/portal/item/{id}/aside"),
            (Method::DELETE, "/portal/item/{id}/aside"),
            (Method::POST, "/portal/match"),
            (Method::GET, "/portal/relay/{id}/{n}"),
            (Method::DELETE, "/portal/relay/{id}"),
            // Saving a film into the library: the household's phones too (a guest's is refused by the handler).
            (Method::POST, "/portal/save"),
            (Method::GET, "/portal/saves"),
            (Method::DELETE, "/portal/saves/{id}"),
        ] {
            assert_eq!(need_of(method.clone(), pattern), Need::Viewer, "{method} {pattern}");
        }
        // The line holds the subscription's key; the check says what the portal answers.
        for (method, pattern) in [
            (Method::PUT, "/portal/source"),
            (Method::DELETE, "/portal/source"),
            (Method::GET, "/portal/source"),
            (Method::POST, "/portal/check"),
            (Method::POST, "/portal/item/{id}"),
            (Method::PUT, "/portal/progress"),
        ] {
            assert_eq!(need_of(method.clone(), pattern), Need::Admin, "{method} {pattern}");
        }
    }

    #[test]
    fn host_guard() {
        let none: Vec<String> = vec![];
        for ok in [
            "192.168.2.10:8321",
            "localhost:8321",
            "nuc",
            "nuc:8321",
            "[::1]:8321",
            "media.local",
            "tv.home.arpa:80",
            "box.tail1234.ts.net",
            "",
        ] {
            assert!(host_allowed(ok, &none), "{ok} should be allowed");
        }
        for bad in ["evil.example.com", "192.168.2.10.evil.com:8321", "kinoteka.example.org"] {
            assert!(!host_allowed(bad, &none), "{bad} should be refused");
        }
        assert!(host_allowed("kinoteka.example.org", &["kinoteka.example.org".to_string()]));
        assert!(host_allowed("anything.example.org", &["*".to_string()]));
    }
}
