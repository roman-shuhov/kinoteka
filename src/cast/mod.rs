//! Playing on a television, driven by the server.
//!
//! The server finds Chromecasts and televisions with Google Cast built in on
//! the home network (mDNS, `_googlecast._tcp`), or is given their address,
//! and plays on them itself: the browser or app that asked is only the
//! remote, so any browser works, and the film plays on when the phone that
//! started it goes to sleep. A television is handed an address on this server
//! that works without signing in, for that one film and only while it plays;
//! the film is converted for it when it cannot play the file as it is. While
//! it plays, the server keeps the place in the film, as a browser would.
//!
//! Nothing here talks to anything beyond the home network. (A Chromecast
//! loads Google's player for the film from Google; that is the television's
//! own doing.)

pub mod link;
pub mod wire;

use crate::api::{blocking, AppState};
use crate::error::{AppError, Result};
use crate::media::decide::{decide, Caps, Method, PlayRequest};
use crate::model;
use link::{Cmd, Link, Media, State, Status, TextTrack, HLS};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SERVICE: &str = "_googlecast._tcp.local.";
/// Where the televisions added by hand are kept.
const SETTING: &str = "cast.tvs";
/// The port every Cast device listens on.
pub const CAST_PORT: u16 = 8009;
/// How often the place in a film is written down while a television plays it.
const SAVE_EVERY: Duration = Duration::from_secs(10);
/// How long the end of a film on a television can still be asked about.
const KEEP_ENDED: Duration = Duration::from_secs(120);

#[derive(Clone, Debug, Serialize)]
pub struct Tv {
    pub id: String,
    pub name: String,
    /// "Chromecast", "Google TV Streamer", a television's own model; empty when unknown.
    pub model: String,
    pub address: String,
    /// Added by its address, rather than (or as well as) found on the network.
    pub by_hand: bool,
    #[serde(skip)]
    pub addr: SocketAddr,
}

/// A television added by hand, as kept in the settings.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Kept {
    address: String,
    #[serde(default)]
    name: String,
}

/// What a television may fetch with the key in the address it was handed.
#[derive(Clone, Debug)]
pub struct Handed {
    /// Set by the first request the television makes for it: until then, it may not be able to reach the server.
    pub fetched: Arc<AtomicBool>,
    pub file: i64,
    /// The conversion it plays; `None` when it plays the file as it is.
    pub session: Option<String>,
    pub subtitle: Option<String>,
    pub poster: Option<String>,
    pub mime: &'static str,
}

/// The film a television is playing, or was handed last.
#[derive(Clone, Debug)]
struct Now {
    item: i64,
    file: i64,
    extra: bool,
    title: String,
    key: String,
    session: Option<String>,
    audio: Option<u32>,
    subtitle: Option<String>,
    /// The television has begun to play it.
    started: bool,
    saved: Instant,
    /// When it was handed to the television, and whether the television has asked this server for it since.
    handed: Instant,
    fetched: Arc<AtomicBool>,
}

/// One connection to one television, and what it plays.
pub struct Playing {
    pub tv: Tv,
    link: Link,
    /// This server's address as the television sees it.
    local: IpAddr,
    now: Mutex<Now>,
    by: Option<String>,
    since: i64,
}

#[derive(Default, Clone, Debug, PartialEq)]
enum Search {
    #[default]
    NotYet,
    On,
    Failed(String),
}

#[derive(Default)]
pub struct Cast {
    found: Mutex<HashMap<String, Tv>>,
    /// The mDNS name of each television found, to forget it by when it leaves.
    names: Mutex<HashMap<String, String>>,
    playing: Mutex<HashMap<String, Arc<Playing>>>,
    handed: Mutex<HashMap<String, Handed>>,
    search: Mutex<Search>,
}

/// What a Chromecast plays as it is: everything else is converted for it.
/// The oldest Chromecasts still in use play H.264 up to 1080p.
fn tv_caps() -> Caps {
    let list = |names: &[&str]| names.iter().map(|n| n.to_string()).collect();
    Caps {
        containers: list(&["mp4", "webm"]),
        video: list(&["h264", "vp8"]),
        audio: list(&["aac", "mp3", "opus", "vorbis", "flac"]),
        hdr: false,
        ten_bit: false,
        max_height: Some(1080),
    }
}

/// An address as people write it: the port only when it is not the usual one.
fn show(addr: SocketAddr) -> String {
    match (addr.ip(), addr.port()) {
        (ip, CAST_PORT) => ip.to_string(),
        _ => addr.to_string(),
    }
}

/// "192.168.1.40", "192.168.1.40:8009", "fe80::1" or "[fe80::1]:8009".
pub fn parse_address(text: &str) -> Option<SocketAddr> {
    let text = text.trim();
    if let Ok(addr) = text.parse::<SocketAddr>() {
        return Some(addr);
    }
    let ip = text.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>().ok()?;
    Some(SocketAddr::new(ip, CAST_PORT))
}

fn hand_id(addr: SocketAddr) -> String {
    let mut id: String = addr.to_string().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    id.insert_str(0, "at-");
    id
}

/// The address of this server for a television to fetch from.
fn base_url(bind: SocketAddr, local: IpAddr) -> String {
    let ip = if bind.ip().is_unspecified() { local } else { bind.ip().to_canonical() };
    match ip {
        IpAddr::V4(ip) => format!("http://{ip}:{}", bind.port()),
        IpAddr::V6(ip) => format!("http://[{ip}]:{}", bind.port()),
    }
}

fn mime_of(path: &str) -> &'static str {
    match crate::scan::names::ext_of(Path::new(path)).as_str() {
        "webm" => "video/webm",
        _ => "video/mp4",
    }
}

fn kept(db: &crate::db::Db) -> Vec<Kept> {
    db.setting(SETTING).and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

impl Cast {
    /// Starts looking for televisions, the first time anyone asks for them.
    fn search(self: &Arc<Self>) {
        {
            let mut s = self.search.lock().unwrap();
            if *s != Search::NotYet {
                return;
            }
            *s = Search::On;
        }
        let me = Arc::downgrade(self);
        let started = std::thread::Builder::new().name("cast-search".into()).spawn(move || {
            let fail = |why: String| {
                tracing::warn!("cannot look for televisions on the network: {why}");
                if let Some(me) = me.upgrade() {
                    *me.search.lock().unwrap() = Search::Failed(why);
                }
            };
            let daemon = match crate::discover::daemon() {
                Ok(d) => d,
                Err(why) => return fail(why),
            };
            let events = match daemon.browse(SERVICE) {
                Ok(rx) => rx,
                Err(e) => return fail(e.to_string()),
            };
            while let Ok(event) = events.recv() {
                let Some(me) = me.upgrade() else { break };
                match event {
                    mdns_sd::ServiceEvent::ServiceResolved(info) => me.saw(&info),
                    mdns_sd::ServiceEvent::ServiceRemoved(_, fullname) => me.lost(&fullname),
                    _ => {}
                }
            }
            let _ = daemon.stop_browse(SERVICE);
        });
        if let Err(e) = started {
            *self.search.lock().unwrap() = Search::Failed(e.to_string());
        }
    }

    fn saw(&self, info: &mdns_sd::ResolvedService) {
        let txt = &info.txt_properties;
        // Speakers and groups of speakers answer to the same name: only what has a screen is of use here.
        if let Some(ca) = txt.get_property_val_str("ca").and_then(|c| c.trim().parse::<u64>().ok()) {
            if ca & 1 == 0 {
                return;
            }
        }
        let mut ips: Vec<IpAddr> = info.addresses.iter().map(|a| a.to_ip_addr()).collect();
        ips.sort_by_key(|ip| (!ip.is_ipv4(), ip.to_string()));
        let Some(ip) = ips.first().copied() else { return };
        let id = txt.get_property_val_str("id").filter(|id| !id.is_empty()).map(str::to_string).unwrap_or_else(|| info.fullname.clone());
        let instance = info.fullname.strip_suffix(&format!(".{SERVICE}")).unwrap_or(&info.fullname).replace("\\.", ".");
        let name = txt.get_property_val_str("fn").map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).unwrap_or(instance);
        let model = txt.get_property_val_str("md").unwrap_or("").trim().to_string();
        let addr = SocketAddr::new(ip, info.port);
        let tv = Tv { id: id.clone(), name, model, address: show(addr), by_hand: false, addr };
        self.names.lock().unwrap().insert(info.fullname.clone(), id.clone());
        self.found.lock().unwrap().insert(id, tv);
    }

    fn lost(&self, fullname: &str) {
        if let Some(id) = self.names.lock().unwrap().remove(fullname) {
            self.found.lock().unwrap().remove(&id);
        }
    }

    /// Every television known: those found on the network, then those added by hand.
    pub fn tvs(self: &Arc<Self>, db: &crate::db::Db) -> Vec<Tv> {
        self.search();
        let mut out: Vec<Tv> = self.found.lock().unwrap().values().cloned().collect();
        out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.id.cmp(&b.id)));
        for kept in kept(db) {
            let Some(addr) = parse_address(&kept.address) else { continue };
            if let Some(tv) = out.iter_mut().find(|t| t.addr.ip() == addr.ip()) {
                // Added by hand and found as well: one television.
                tv.by_hand = true;
                continue;
            }
            let name = if kept.name.trim().is_empty() { format!("Television at {}", show(addr)) } else { kept.name.trim().to_string() };
            out.push(Tv { id: hand_id(addr), name, model: String::new(), address: show(addr), by_hand: true, addr });
        }
        out
    }

    /// Whether televisions can be found on their own: false where the network cannot be searched.
    pub fn searching(&self) -> Option<String> {
        match &*self.search.lock().unwrap() {
            Search::Failed(why) => Some(why.clone()),
            _ => None,
        }
    }

    /// Adds a television by its address, once it has answered as one.
    pub async fn add(self: &Arc<Self>, db: &crate::db::Db, address: &str, name: &str) -> Result<Tv> {
        let addr = parse_address(address).ok_or_else(|| AppError::bad("give the television's IP address, such as 192.168.1.40"))?;
        link::check(addr).await.map_err(|why| AppError::bad(format!("No television answered: {why}.")))?;
        let mut list = kept(db);
        list.retain(|k| parse_address(&k.address).map(|a| a.ip()) != Some(addr.ip()));
        list.push(Kept { address: show(addr), name: name.trim().chars().take(60).collect() });
        db.set_setting(SETTING, &serde_json::to_string(&list).unwrap_or_default())?;
        self.tvs(db).into_iter().find(|t| t.addr.ip() == addr.ip()).ok_or_else(|| AppError::not_found("the television was not kept"))
    }

    /// Forgets a television added by hand. One found on the network stays, as found.
    pub fn remove(self: &Arc<Self>, db: &crate::db::Db, id: &str) -> Result<()> {
        let tv = self
            .tvs(db)
            .into_iter()
            .find(|t| t.id == id && t.by_hand)
            .ok_or_else(|| AppError::not_found("no television was added with that name"))?;
        let mut list = kept(db);
        list.retain(|k| parse_address(&k.address).map(|a| a.ip()) != Some(tv.addr.ip()));
        db.set_setting(SETTING, &serde_json::to_string(&list).unwrap_or_default())?;
        Ok(())
    }

    /// What the key in an address lets a television fetch.
    pub fn handed(&self, key: &str) -> Option<Handed> {
        self.handed.lock().unwrap().get(key).cloned()
    }

    /// What plays on each television, for the list.
    pub fn status(&self) -> HashMap<String, Value> {
        let playing: Vec<Arc<Playing>> = self.playing.lock().unwrap().values().cloned().collect();
        playing.iter().map(|p| (p.tv.id.clone(), p.describe())).collect()
    }

    /// Passes an order to the television: play, pause, seek (with a position) or stop.
    pub fn control(&self, tv: &str, action: &str, position: Option<f64>) -> Result<Value> {
        let p = self.playing.lock().unwrap().get(tv).cloned().ok_or_else(|| AppError::not_found("nothing plays on that television"))?;
        if p.link.status().state.over() {
            return Err(AppError::bad("the television has stopped playing"));
        }
        let cmd = match action {
            "play" => Cmd::Play,
            "pause" => Cmd::Pause,
            "stop" => Cmd::Stop,
            "seek" => {
                let to = position.filter(|p| p.is_finite()).ok_or_else(|| AppError::bad("a seek needs a position"))?;
                Cmd::Seek(to.max(0.0))
            }
            _ => return Err(AppError::bad("the action is one of play, pause, seek, stop")),
        };
        p.link.send(cmd);
        Ok(p.describe())
    }
}

impl Playing {
    fn describe(&self) -> Value {
        let s = self.link.status();
        let now = self.now.lock().unwrap().clone();
        json!({
            "item": now.item,
            "file": now.file,
            "title": now.title,
            "state": s.state,
            "position": (s.position_now() * 10.0).round() / 10.0,
            "duration": s.duration,
            "error": s.error,
            "converted": now.session.is_some(),
            "audio": now.audio,
            "subtitle": now.subtitle,
            "by": self.by,
            "since": self.since,
        })
    }
}

/// What a television is asked to play.
#[derive(Deserialize)]
pub struct PlayOn {
    pub tv: String,
    pub file: i64,
    #[serde(default)]
    pub start: Option<f64>,
    #[serde(default)]
    pub audio: Option<u32>,
    #[serde(default)]
    pub subtitle: Option<String>,
}

/// The words a television shows with a film, and its poster.
struct About {
    title: String,
    line: Option<String>,
    poster: Option<String>,
}

fn about(app: &AppState, item: i64) -> Result<About> {
    let c = app.db.get()?;
    let (title, year, kind, root, season, episode): (String, Option<i64>, String, Option<i64>, Option<i64>, Option<i64>) = c
        .query_row("SELECT title, year, kind, root_id, season_number, index_number FROM items WHERE id=?1", [item], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
        })
        .optional()?
        .ok_or_else(|| AppError::not_found("item not found"))?;
    let poster_of = |id: i64| -> rusqlite::Result<Option<String>> {
        c.query_row(
            &format!(
                "SELECT path FROM images m WHERE item_id=?1 AND kind='poster' ORDER BY selected DESC, prio DESC, {}, ord, id LIMIT 1",
                crate::model::IN_ITS_LANGUAGE
            ),
            [id],
            |r| r.get(0),
        )
        .optional()
    };
    let show: Option<String> =
        root.map(|r| c.query_row("SELECT title FROM items WHERE id=?1", [r], |row| row.get(0)).optional()).transpose()?.flatten();
    let line = match (kind.as_str(), &show) {
        ("episode", Some(show)) => Some(match (season, episode) {
            (Some(s), Some(e)) => format!("{show}, S{s} E{e}"),
            _ => show.clone(),
        }),
        _ => year.map(|y| y.to_string()),
    };
    let mut poster = poster_of(item)?;
    if poster.is_none() {
        if let Some(root) = root {
            poster = poster_of(root)?;
        }
    }
    Ok(About { title, line, poster })
}

/// Starts a film on a television. A television that already plays something
/// from here is handed the new film on the same connection.
pub async fn play(app: &AppState, req: PlayOn, by: Option<String>) -> Result<Value> {
    let tv = app
        .cast
        .tvs(&app.db)
        .into_iter()
        .find(|t| t.id == req.tv)
        .ok_or_else(|| AppError::not_found("that television is not on the network now"))?;
    let file = blocking(|| -> Result<model::FileRow> {
        model::get_file(&*app.db.get()?, req.file)?.ok_or_else(|| AppError::not_found("file not found"))
    })?;
    let probe =
        file.probe.clone().ok_or_else(|| AppError::unavailable("this file has not been analysed yet (or ffprobe could not read it)"))?;
    if probe.video.is_none() {
        return Err(AppError::bad("only video can be played on a television"));
    }
    if !Path::new(&file.path).is_file() {
        return Err(AppError::not_found("the media file is missing on disk"));
    }
    let start = req.start.filter(|s| s.is_finite()).unwrap_or(0.0).max(0.0);
    let subtitles = model::subtitle_list(&file);
    let subtitle = req
        .subtitle
        .and_then(|id| subtitles.iter().find(|s| s["id"].as_str() == Some(id.as_str()) && s["supported"].as_bool() == Some(true)).cloned());
    let about = blocking(|| about(app, file.item_id))?;

    let tools = app.probed_tools().await;
    let hw = blocking(|| app.db.setting_or("transcode.hwaccel", "auto")) != "off";
    let ask = PlayRequest { caps: Some(tv_caps()), audio: req.audio, quality: None, force_transcode: false, start: Some(start) };
    let decision = decide(&probe, Path::new(&file.path), &ask, &tools, hw);
    let (session, mime, duration) = match decision.method {
        Method::Direct => (None, mime_of(&file.path), probe.duration),
        Method::Transcode(spec) => {
            if tools.ffmpeg.is_none() || !(tools.libx264 || tools.vaapi_device.is_some()) {
                return Err(AppError::unavailable(
                    "this film needs converting for a television, but ffmpeg with H.264 encoding is not available on the server",
                ));
            }
            let duration = spec.duration;
            let s = app.hls.create(file.item_id, file.id, *spec, start).await;
            (Some(s.id.clone()), HLS, duration)
        }
    };
    let key = crate::util::random_hex(16);
    let subtitle_id = subtitle.as_ref().and_then(|s| s["id"].as_str()).map(str::to_string);
    let fetched = Arc::new(AtomicBool::new(false));
    app.cast.handed.lock().unwrap().insert(
        key.clone(),
        Handed {
            fetched: fetched.clone(),
            file: file.id,
            session: session.clone(),
            subtitle: subtitle_id.clone(),
            poster: about.poster.clone(),
            mime,
        },
    );
    let now = Now {
        item: file.item_id,
        file: file.id,
        extra: file.role != "main",
        title: about.title.clone(),
        key: key.clone(),
        session: session.clone(),
        audio: decision.audio_ord,
        subtitle: subtitle_id,
        started: false,
        saved: Instant::now(),
        handed: Instant::now(),
        fetched,
    };

    // On the connection there is, or on a new one.
    let live = app.cast.playing.lock().unwrap().get(&tv.id).cloned().filter(|p| !p.link.status().state.over());
    let playing = match live {
        Some(p) => {
            let before = p.link.status();
            let mut old = std::mem::replace(&mut *p.now.lock().unwrap(), now);
            // Begun between two looks of the watcher: it began all the same.
            if !old.started && matches!(before.state, State::Playing | State::Paused) {
                old.started = true;
                event(app, "playback.started", &old, before.position_now(), before.duration, &p.tv.name);
            }
            finish(app, &p.tv, &old, &before);
            p
        }
        None => {
            let (link, local) = match link::connect(tv.addr).await {
                Ok(connected) => connected,
                Err(why) => {
                    forget(app, &now);
                    return Err(AppError::unavailable(format!("Could not play on {}: {why}.", tv.name)));
                }
            };
            let p = Arc::new(Playing { tv: tv.clone(), link, local, now: Mutex::new(now), by, since: crate::util::now() });
            let replaced = app.cast.playing.lock().unwrap().insert(tv.id.clone(), p.clone());
            if let Some(old) = replaced {
                old.link.send(Cmd::Leave);
            }
            tokio::spawn(watch(app.clone(), p.clone()));
            p
        }
    };
    // What the person asked for shows at once, before the television says a word.
    *playing.link.status.lock().unwrap() = Status::new(start, duration);
    let path = format!("{}/api/v1/cast/media/{key}", base_url(app.cfg.bind, playing.local));
    let media = Media {
        url: if session.is_some() { format!("{path}/master.m3u8") } else { format!("{path}/film") },
        content_type: mime,
        title: about.title,
        subtitle: about.line,
        poster: about.poster.map(|_| format!("{path}/poster.jpg")),
        start,
        duration,
        text: subtitle.map(|s| TextTrack {
            url: format!("{path}/subtitles.vtt"),
            name: s["label"].as_str().unwrap_or("Subtitles").to_string(),
            language: s["language"].as_str().unwrap_or("und").to_string(),
        }),
    };
    playing.link.send(Cmd::Load(Box::new(media)));
    Ok(json!({ "tv": tv.id, "playing": playing.describe() }))
}

/// Takes back the address a television was handed, and ends the conversion made for it.
fn forget(app: &AppState, now: &Now) {
    app.cast.handed.lock().unwrap().remove(&now.key);
    if let Some(sid) = now.session.clone() {
        let hls = app.hls.clone();
        tokio::spawn(async move { hls.close(&sid).await });
    }
}

fn event(app: &AppState, name: &str, now: &Now, position: f64, duration: f64, tv: &str) {
    if now.extra {
        return;
    }
    let mut payload = blocking(|| app.db.get().map(|c| crate::api::items::item_event(&c, now.item)).unwrap_or(Value::Null));
    if let Some(o) = payload.as_object_mut() {
        o.insert("position".into(), json!(position));
        o.insert("duration".into(), json!(duration));
        o.insert("television".into(), json!(tv));
    }
    app.events.emit(name, payload);
}

/// Writes down where a film got to, the way a player in a browser does.
fn save(app: &AppState, now: &Now, position: f64, duration: f64, ended: bool) {
    if now.extra || !now.started {
        return;
    }
    let played = blocking(|| -> Result<bool> { Ok(model::save_progress(&*app.db.get()?, now.item, position, duration, ended)?) });
    match played {
        Ok(true) => {
            let payload = blocking(|| app.db.get().map(|c| crate::api::items::item_event(&c, now.item)).unwrap_or(Value::Null));
            app.events.emit("item.played", payload);
        }
        Ok(false) => {}
        Err(e) => tracing::warn!("could not save the place in a film playing on a television: {}", e.message()),
    }
}

/// The end of one film on a television: its place written down, its address taken back.
fn finish(app: &AppState, tv: &Tv, now: &Now, status: &Status) {
    let position = status.position_now();
    save(app, now, position, status.duration, status.state == State::Ended);
    if now.started {
        event(app, "playback.stopped", now, position, status.duration, &tv.name);
    }
    forget(app, now);
}

/// Follows one connection to its end.
/// How long a television may take to ask for the film it was handed. One that has not asked by then cannot reach
/// this server: its player would wait on its loading screen for good. `KINOTEKA_CAST_FETCH_WAIT` (seconds) shortens it
/// for tests.
fn fetch_wait() -> Duration {
    static WAIT: std::sync::OnceLock<Duration> = std::sync::OnceLock::new();
    *WAIT.get_or_init(|| {
        let secs = std::env::var("KINOTEKA_CAST_FETCH_WAIT").ok().and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(20);
        Duration::from_secs(secs.max(1))
    })
}

async fn watch(app: AppState, p: Arc<Playing>) {
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    let mut gave_up = false;
    loop {
        tick.tick().await;
        let status = p.link.status();
        let unfetched = {
            let now = p.now.lock().unwrap();
            !now.started && !now.fetched.load(Ordering::Relaxed) && now.handed.elapsed() >= fetch_wait()
        };
        if unfetched && !gave_up && matches!(status.state, State::Starting | State::Buffering) {
            gave_up = true;
            let base = base_url(app.cfg.bind, p.local);
            tracing::warn!("{} took the film but never fetched it from {base}", p.tv.name);
            p.link.send(Cmd::GiveUp(format!(
                "the television never fetched the film from {base}: a firewall between them has to let the television reach this server on TCP port {}",
                app.cfg.bind.port()
            )));
        }
        let (begin, save_now) = {
            let mut now = p.now.lock().unwrap();
            // A film that is already paused, or over, when this looks was playing before: it began all the same.
            let begin = !now.started && matches!(status.state, State::Playing | State::Paused | State::Ended);
            if begin {
                now.started = true;
            }
            let due = now.started && !status.state.over() && now.saved.elapsed() >= SAVE_EVERY;
            if due {
                now.saved = Instant::now();
            }
            (begin.then(|| now.clone()), due.then(|| now.clone()))
        };
        if let Some(now) = begin {
            event(&app, "playback.started", &now, status.position_now(), status.duration, &p.tv.name);
        }
        if let Some(now) = save_now {
            save(&app, &now, status.position_now(), status.duration, false);
        }
        if status.state.over() {
            let now = p.now.lock().unwrap().clone();
            finish(&app, &p.tv, &now, &status);
            if let Some(why) = &status.error {
                tracing::info!("playing on {} ended: {why}", p.tv.name);
            }
            break;
        }
    }
    // The end can still be asked about for a while; then the television is free in the list again.
    tokio::time::sleep(KEEP_ENDED).await;
    let mut playing = app.cast.playing.lock().unwrap();
    if playing.get(&p.tv.id).is_some_and(|q| Arc::ptr_eq(q, &p)) {
        playing.remove(&p.tv.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_as_people_write_them() {
        assert_eq!(parse_address("192.168.1.40"), Some("192.168.1.40:8009".parse().unwrap()));
        assert_eq!(parse_address(" 192.168.1.40:18009 "), Some("192.168.1.40:18009".parse().unwrap()));
        assert_eq!(parse_address("fe80::1"), Some("[fe80::1]:8009".parse().unwrap()));
        assert_eq!(parse_address("[fe80::1]:8009"), Some("[fe80::1]:8009".parse().unwrap()));
        assert_eq!(parse_address("living-room.local"), None);
        assert_eq!(show("192.168.1.40:8009".parse().unwrap()), "192.168.1.40");
        assert_eq!(show("192.168.1.40:18009".parse().unwrap()), "192.168.1.40:18009");
        assert_eq!(hand_id("192.168.1.40:8009".parse().unwrap()), "at-192-168-1-40-8009");
    }

    #[test]
    fn a_television_fetches_from_the_address_it_reached_us_on() {
        let any: SocketAddr = "0.0.0.0:8321".parse().unwrap();
        let mapped: IpAddr = "::ffff:192.168.2.10".parse::<IpAddr>().unwrap().to_canonical();
        assert_eq!(base_url(any, mapped), "http://192.168.2.10:8321");
        assert_eq!(base_url("[::]:8321".parse().unwrap(), "fd00::5".parse().unwrap()), "http://[fd00::5]:8321");
        // A server bound to one address is only there.
        assert_eq!(base_url("192.168.2.10:8321".parse().unwrap(), "10.0.0.2".parse().unwrap()), "http://192.168.2.10:8321");
    }

    #[test]
    fn a_film_a_chromecast_cannot_play_is_converted_for_it() {
        use crate::media::tools::Tools;
        use crate::scan::probe::{AudioTrack, Probe, VideoInfo};
        let probe = |container: &str, vcodec: &str, height: u32| Probe {
            container: container.into(),
            duration: 100.0,
            video: Some(VideoInfo {
                index: 0,
                codec: vcodec.into(),
                width: height * 16 / 9,
                height,
                bit_depth: 8,
                fps: 24.0,
                ..Default::default()
            }),
            audio: vec![AudioTrack { index: 1, ord: 0, codec: "aac".into(), channels: 2, default: true, ..Default::default() }],
            ..Default::default()
        };
        let tools = Tools { libx264: true, ..Default::default() };
        let ask = PlayRequest { caps: Some(tv_caps()), audio: None, quality: None, force_transcode: false, start: Some(0.0) };
        let direct = |p: &Probe| matches!(decide(p, Path::new("/x"), &ask, &tools, false).method, Method::Direct);
        assert!(direct(&probe("mp4", "h264", 1080)));
        assert!(!direct(&probe("mkv", "h264", 1080)), "a Matroska file");
        assert!(!direct(&probe("mp4", "hevc", 1080)), "HEVC");
        assert!(!direct(&probe("mp4", "h264", 2160)), "above 1080p");
        assert_eq!(mime_of("/films/a.mp4"), "video/mp4");
        assert_eq!(mime_of("/films/a.webm"), "video/webm");
    }
}
