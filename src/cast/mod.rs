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
//! A film of the provider's library (the Online tab) goes to a television the way it goes to a browser: the
//! provider's own stream relayed where the television plays it as it is, converted where it does not. The
//! television fetches it with its key like any film, so the provider's addresses stay on the server.
//!
//! A channel of live television goes there too: the server tunes in for the television as it does for a browser,
//! passes the picture on where a television plays it as it comes and converts it where it does not, and the
//! television asks for the stream by its key. So do the server's own short videos: a trailer the release calendar
//! pulled, a video of a collection's page. Whatever this server plays, it plays on a television.
//!
//! Away from home the server cannot reach the television in front of the
//! phone, so the phone drives that one itself: it is handed a key here as a
//! television at home would be, fetches the film with it over its own pinned
//! connection, and passes it on to the television from an address of its own
//! on the Wi-Fi there. Such a key opens nothing without that phone's token,
//! and is taken back once the phone stops, or falls silent.
//!
//! Nothing here talks to anything beyond the home network. (A Chromecast
//! loads Google's player for the film from Google; that is the television's
//! own doing.)

pub mod link;
pub mod wire;

use crate::api::{blocking, AppState};
use crate::error::{AppError, Result};
use crate::flow::Flow;
use crate::media::decide::{
    asked_height, decide, quality_options, quality_rates, refuses, source_told, Caps, Method, PlayRequest, ORIGINAL,
};
use crate::media::hls::HlsManager;
use crate::media::tools::Converts;
use crate::model;
use crate::portal::relay;
use link::{Cmd, Link, Media, State, Status, TextTrack, HLS};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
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
/// The least time between two places written down for a television a phone drives: the phone says how it plays
/// every few seconds, and at once when it pauses or jumps.
const AWAY_SAVE_EVERY: Duration = Duration::from_secs(2);

/// How long a phone that drives a television away from home may say nothing, and fetch nothing, before the film it
/// was handed is taken back. `KINOTEKA_CAST_AWAY_SILENCE` (seconds) shortens it for tests.
fn away_silence() -> Duration {
    static SILENCE: std::sync::OnceLock<Duration> = std::sync::OnceLock::new();
    *SILENCE.get_or_init(|| {
        let secs = std::env::var("KINOTEKA_CAST_AWAY_SILENCE").ok().and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(600);
        Duration::from_secs(secs.max(1))
    })
}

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
    /// Handed to a phone away from home, for the television it drives: only that phone's requests may use the key.
    pub device: Option<i64>,
    /// What has been fetched of the film with this key.
    pub flow: Arc<Flow>,
    /// The two playlists of a conversion that nothing converts here, as the phone that drives the television holds
    /// every piece of it: all that is still answered of it.
    pub lists: Option<(String, String)>,
    /// A film of the provider's library, and not a file of this one.
    pub online: Option<Online>,
    /// A channel of live television, and not a film.
    pub live: Option<Tuned>,
    /// One of the server's own short videos, by its file: a trailer the calendar pulled, a video of a collection's page.
    pub clip: Option<PathBuf>,
}

/// A channel of live television on a television.
#[derive(Clone, Debug)]
pub struct Tuned {
    pub channel: i64,
    /// The television's place among those who watch the channel: its stream is asked for by this.
    pub viewer: String,
}

/// One of the server's own short videos, found by the address a client plays it from.
#[derive(Clone, Debug)]
pub struct Clip {
    pub address: String,
    pub path: PathBuf,
    pub title: String,
    /// What goes under the title: whose page it is of, or the title a trailer is of.
    pub line: Option<String>,
}

/// A film of the provider's library on a television.
#[derive(Clone, Debug)]
pub struct Online {
    /// Its number in the provider's library.
    pub id: i64,
    /// The relay it comes through where it goes as the provider gives it: the television asks for its parts by
    /// their numbers. None for a conversion.
    pub relay: Option<String>,
    /// Its poster, as the provider's library keeps its pictures.
    pub poster: Option<i64>,
    /// The versions the provider gives it in, and the one that plays.
    pub versions: Vec<String>,
    pub version: Option<String>,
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
    /// The height asked for; `None` when the server chooses.
    quality: Option<u32>,
    /// The heights that can be asked for, for this film on a television.
    qualities: Vec<u32>,
    /// The conversion as a player is told of it; `None` when the file goes as it is.
    transcode: Option<Value>,
    /// What tells this picture of the film from another: a conversion's own word, or `original`.
    variant: String,
    /// The phone that drives the television holds all of this picture, and passes on its own: nothing of the film
    /// goes out from here.
    kept: bool,
    /// The film's own picture.
    source: Option<Value>,
    /// The file's own size.
    bytes: i64,
    /// What the television, or the phone that passes the film on to it, has fetched.
    flow: Arc<Flow>,
    /// A film of the provider's library: it has no item and no file here.
    online: Option<Online>,
    /// A channel of live television: it has no place to keep and no end.
    live: Option<Tuned>,
    /// One of the server's own short videos, by the address a client plays it from.
    clip: Option<String>,
}

impl Now {
    /// The picture that goes out and how it travels: the same words for a television the server plays on and for
    /// one a phone drives.
    fn told(&self, hls: &HlsManager) -> Value {
        json!({
            "converted": self.transcode.is_some(),
            "quality": self.quality.map(|h| h.to_string()).unwrap_or_else(|| "auto".into()),
            "qualities": self.qualities,
            "quality_kbps": quality_rates(&self.qualities),
            "transcode": self.transcode,
            "variant": self.variant,
            "kept": self.kept,
            "source": self.source,
            // Of a conversion the phone holds, nothing goes out from here, and what it comes to is the phone's to say.
            "flow": if self.kept && self.transcode.is_some() {
                self.flow.describe()
            } else {
                crate::flow::told(&self.flow, self.session.as_deref(), hls, self.bytes)
            },
        })
    }
}

/// Adds every entry of `more` to `to`.
fn with(mut to: Value, more: Value) -> Value {
    if let (Some(to), Value::Object(more)) = (to.as_object_mut(), more) {
        to.extend(more);
    }
    to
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
    /// Films on televisions that phones drive away from home, by key.
    away: Mutex<HashMap<String, Away>>,
    search: Mutex<Search>,
}

/// A film on a television a phone drives away from home. This server never reaches that television: it hears from
/// the phone how it plays.
struct Away {
    device: i64,
    /// The television's name, as the phone found it.
    tv: String,
    now: Now,
    position: f64,
    duration: f64,
    /// When the phone last said anything, or fetched any of the film.
    heard: Instant,
}

/// The tallest picture a television is sent.
const TV_HEIGHT: u32 = 1080;

/// The highest H.264 level the oldest Chromecasts still in use decode (4.1, as ffprobe counts levels).
const TV_LEVEL: i64 = 41;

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
        max_height: Some(TV_HEIGHT),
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

    /// The television among those the server reaches that a phone found: by its Cast id, or, where the phone is on the
    /// home network (or comes in through a VPN that counts as home), by its address. A phone away from home cannot be
    /// in front of one of these, whatever its address there.
    pub fn reached(self: &Arc<Self>, db: &crate::db::Db, id: Option<&str>, address: Option<&str>, home: bool) -> Option<Tv> {
        let id = id.map(str::trim).filter(|id| !id.is_empty());
        let ip = address.filter(|_| home).and_then(parse_address).map(|a| a.ip());
        if id.is_none() && ip.is_none() {
            return None;
        }
        self.tvs(db).into_iter().find(|tv| id.is_some_and(|id| tv.id == id) || ip.is_some_and(|ip| tv.addr.ip() == ip))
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
        let silent = self.away.lock().unwrap().get(key).is_some_and(|a| a.heard.elapsed() >= away_silence());
        if silent {
            return None;
        }
        self.handed.lock().unwrap().get(key).cloned()
    }

    /// A phone away from home fetched some of the film it was handed: it is still there.
    pub fn heard(&self, key: &str) {
        if let Some(a) = self.away.lock().unwrap().get_mut(key) {
            a.heard = Instant::now();
        }
    }

    /// What plays on each television, for the list.
    pub fn status(&self, hls: &HlsManager) -> HashMap<String, Value> {
        let playing: Vec<Arc<Playing>> = self.playing.lock().unwrap().values().cloned().collect();
        playing.iter().map(|p| (p.tv.id.clone(), p.describe(hls))).collect()
    }

    /// Passes an order to the television: play, pause, seek (with a position) or stop.
    pub fn control(&self, hls: &HlsManager, tv: &str, action: &str, position: Option<f64>) -> Result<Value> {
        let p = self.playing.lock().unwrap().get(tv).cloned().ok_or_else(|| AppError::not_found("nothing plays on that television"))?;
        if p.link.status().state.over() {
            return Err(AppError::bad("the television has stopped playing"));
        }
        let cmd = match action {
            "play" => Cmd::Play,
            "pause" => Cmd::Pause,
            "stop" => Cmd::Stop,
            "seek" => {
                if p.now.lock().unwrap().live.is_some() {
                    return Err(AppError::bad("a channel plays as it comes: there is no place in it to go to"));
                }
                let to = position.filter(|p| p.is_finite()).ok_or_else(|| AppError::bad("a seek needs a position"))?;
                Cmd::Seek(to.max(0.0))
            }
            _ => return Err(AppError::bad("the action is one of play, pause, seek, stop")),
        };
        p.link.send(cmd);
        Ok(p.describe(hls))
    }
}

impl Playing {
    fn describe(&self, hls: &HlsManager) -> Value {
        let s = self.link.status();
        let now = self.now.lock().unwrap().clone();
        let mut told = now.told(hls);
        if let Some(ms) = self.link.trip_ms() {
            // The television's answer to the server's last sign of life, there and back.
            told["flow"]["tv_ms"] = json!(ms);
        }
        with(
            json!({
                "item": now.item,
                "file": now.file,
                "title": now.title,
                "state": s.state,
                "position": (s.position_now() * 10.0).round() / 10.0,
                "duration": s.duration,
                "error": s.error,
                "audio": now.audio,
                "subtitle": now.subtitle,
                "by": self.by,
                "since": self.since,
            }),
            match (&now.online, &now.live, &now.clip) {
                // A film of the provider's library is known by its own number there.
                (Some(online), _, _) => with(told, json!({ "portal": online.id, "versions": online.versions, "version": online.version })),
                // A channel by its id; one of the server's short videos by the address it is played from.
                (_, Some(live), _) => with(told, json!({ "channel": live.channel, "live": true })),
                (_, _, Some(clip)) => with(told, json!({ "clip": clip })),
                _ => told,
            },
        )
    }
}

/// What a television is asked to play.
#[derive(Deserialize)]
pub struct PlayOn {
    pub tv: String,
    /// A file of the library…
    #[serde(default)]
    pub file: i64,
    /// …or a film or an episode of the provider's library, by its number there, in the version named (the first
    /// when none is).
    #[serde(default)]
    pub portal: Option<i64>,
    #[serde(default)]
    pub version: Option<String>,
    /// …or a channel of live television, by its id…
    #[serde(default)]
    pub channel: Option<i64>,
    /// …or one of the server's own short videos, by the address a client plays it from: a video of a collection's
    /// page (`/api/v1/collections/{id}/media/{n}`) or the trailer the calendar pulled for a title
    /// (`/api/v1/calendar/films/{tmdb}/trailer`).
    #[serde(default)]
    pub clip: Option<String>,
    /// That video, once whoever answers the request has found it by its address.
    #[serde(skip)]
    pub found: Option<Clip>,
    #[serde(default)]
    pub start: Option<f64>,
    #[serde(default)]
    pub audio: Option<u32>,
    #[serde(default)]
    pub subtitle: Option<String>,
    /// `auto` (as when left out) or a height such as `720`: the film is converted down to it.
    #[serde(default)]
    pub quality: Option<String>,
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

/// A film made ready for a television: checked, converted when the television cannot play it as it is, and handed
/// a key the television fetches it with.
struct Prepared {
    now: Now,
    mime: &'static str,
    start: f64,
    duration: f64,
    about: About,
    /// The subtitles chosen: their name and language.
    text: Option<(String, String)>,
}

impl Prepared {
    /// What the television is asked to play, with every address under `base`: this server as the television sees
    /// it, or nothing for the paths alone.
    fn media(&self, base: &str) -> Media {
        let path = format!("{base}/api/v1/cast/media/{}", self.now.key);
        let relayed = self.now.online.as_ref().is_some_and(|o| o.relay.is_some());
        Media {
            url: if relayed {
                // The first of a relay's addresses: the provider's playlist, or its file.
                format!("{path}/0")
            } else if self.now.live.is_some() {
                // A channel's stream is one playlist that grows.
                format!("{path}/index.m3u8")
            } else if self.mime == HLS {
                format!("{path}/master.m3u8")
            } else {
                format!("{path}/film")
            },
            content_type: self.mime,
            title: self.about.title.clone(),
            subtitle: self.about.line.clone(),
            poster: self.about.poster.as_ref().map(|_| format!("{path}/poster.jpg")),
            start: self.start,
            duration: self.duration,
            text: self.text.as_ref().map(|(name, language)| TextTrack {
                url: format!("{path}/subtitles.vtt"),
                name: name.clone(),
                language: language.clone(),
            }),
            live: self.now.live.is_some(),
        }
    }
}

/// Checks a file can go to a television, converts it if it must (or to the quality asked for), and hands out a key
/// for it. `device` is the phone that drives the television away from home, if it is one of those; `have` is the
/// picture of the film that phone holds all of, by its word. When that is the picture the television would be sent,
/// the phone passes on its own, and nothing is converted here.
#[allow(clippy::too_many_arguments)]
async fn prepare(
    app: &AppState,
    file: i64,
    start: Option<f64>,
    audio: Option<u32>,
    subtitle: Option<String>,
    quality: Option<&str>,
    device: Option<i64>,
    have: Option<&str>,
) -> Result<Prepared> {
    let file = blocking(|| -> Result<model::FileRow> {
        model::get_file(&*app.db.get()?, file)?.ok_or_else(|| AppError::not_found("file not found"))
    })?;
    let probe =
        file.probe.clone().ok_or_else(|| AppError::unavailable("this file has not been analysed yet (or ffprobe could not read it)"))?;
    let Some(video) = &probe.video else {
        return Err(AppError::bad("only video can be played on a television"));
    };
    let qualities: Vec<u32> = quality_options(video.height).into_iter().filter(|h| *h <= TV_HEIGHT).collect();
    // A quality is a way to ask for less than the film has: more than it has, or than a television is sent, is the
    // server's own choice again.
    let quality = asked_height(quality).map(|h| h.min(TV_HEIGHT)).filter(|h| *h < video.height || qualities.contains(h));
    let start = start.filter(|s| s.is_finite()).unwrap_or(0.0).max(0.0);
    let subtitles = model::subtitle_list(&file);
    let subtitle = subtitle
        .and_then(|id| subtitles.iter().find(|s| s["id"].as_str() == Some(id.as_str()) && s["supported"].as_bool() == Some(true)).cloned());
    let about = blocking(|| about(app, file.item_id))?;

    let tools = app.probed_tools().await;
    let hw = blocking(|| app.db.setting_or("transcode.hwaccel", "auto")) != "off";
    let ask =
        PlayRequest { caps: Some(tv_caps()), audio, quality: quality.map(|h| h.to_string()), force_transcode: false, start: Some(start) };
    // (Wherever the film is kept: on a disk, or with a storage service.)
    let decision = crate::api::play::decide_for(app, &file, &probe, &ask, &tools, hw)?;
    let (session, mime, duration, transcode, variant, lists) = match decision.method {
        Method::Direct => (None, mime_of(&file.path), probe.duration, None, ORIGINAL.to_string(), None),
        Method::Transcode(mut spec) => {
            // What the phone holds is asked about first as the conversion this would be: a film is kept as one.
            let mut variant = spec.variant(file.id, file.size);
            // Otherwise a picture the oldest televisions decode is passed on untouched; one above their level is
            // converted. A television at home is on the server's own network; one that a phone drives is away
            // from home, where only a film no larger than a conversion is passed on.
            // A server that converts nothing passes on whatever picture it has, wherever the television is.
            let small = tools.converts == Converts::Nothing;
            if have != Some(variant.as_str())
                && (small || video.level.is_some_and(|level| level <= TV_LEVEL))
                && crate::api::play::pass_on(app, &tools, &mut spec, &probe, file.id, device.is_none() || small)
            {
                variant = spec.variant(file.id, file.size);
            }
            let (duration, told) = (spec.duration, spec.describe());
            if have == Some(variant.as_str()) {
                // The phone holds every piece of this very conversion: its two playlists are all that is left to say.
                (None, HLS, duration, Some(told), variant, Some((spec.master_playlist(), spec.media_playlist())))
            } else {
                if let Some(why) = refuses(&tools, &spec, &decision.reasons) {
                    return Err(AppError::unavailable(why));
                }
                // A picture that is passed on untouched needs no encoder for it.
                if tools.ffmpeg.is_none() || (spec.copy.is_none() && !(tools.libx264 || tools.vaapi_device.is_some())) {
                    return Err(AppError::unavailable(
                        "this film needs converting for a television, but ffmpeg with H.264 encoding is not available on the server",
                    ));
                }
                let s = app.hls.create(file.item_id, file.id, *spec, start).await;
                (Some(s.id.clone()), HLS, duration, Some(told), variant, None)
            }
        }
    };
    let kept = have == Some(variant.as_str());
    let key = crate::util::random_hex(16);
    let subtitle_id = subtitle.as_ref().and_then(|s| s["id"].as_str()).map(str::to_string);
    let fetched = Arc::new(AtomicBool::new(false));
    let flow = Flow::new();
    app.cast.handed.lock().unwrap().insert(
        key.clone(),
        Handed {
            fetched: fetched.clone(),
            file: file.id,
            session: session.clone(),
            subtitle: subtitle_id.clone(),
            poster: about.poster.clone(),
            mime,
            device,
            flow: flow.clone(),
            lists,
            online: None,
            live: None,
            clip: None,
        },
    );
    let now = Now {
        item: file.item_id,
        file: file.id,
        extra: file.role != "main",
        title: about.title.clone(),
        key,
        session,
        audio: decision.audio_ord,
        subtitle: subtitle_id,
        started: false,
        saved: Instant::now(),
        handed: Instant::now(),
        fetched,
        quality,
        qualities,
        transcode,
        variant,
        kept,
        source: source_told(&probe, file.size),
        bytes: file.size,
        flow,
        online: None,
        live: None,
        clip: None,
    };
    let text =
        subtitle.map(|s| (s["label"].as_str().unwrap_or("Subtitles").to_string(), s["language"].as_str().unwrap_or("und").to_string()));
    Ok(Prepared { now, mime, start, duration, about, text })
}

/// The words a television shows with a film of the provider's library, and its poster there.
fn about_online(app: &AppState, id: i64) -> Result<(About, Option<i64>)> {
    let c = app.db.get()?;
    let (title, year, poster, series, series_poster): (String, Option<i64>, Option<i64>, Option<String>, Option<i64>) = c
        .query_row(
            "SELECT i.title, i.year, i.poster, s.title, s.poster FROM portal_items i LEFT JOIN portal_items s ON s.ref=i.series WHERE i.ref=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?
        .ok_or_else(|| AppError::not_found("the provider's library has no such film here: open it again"))?;
    // An episode under its series, a film under its year.
    let line = series.or_else(|| year.map(|y| y.to_string()));
    let poster = poster.or(series_poster);
    Ok((About { title, line, poster: poster.map(|_| String::new()) }, poster))
}

/// A film or an episode of the provider's library made ready for a television: the provider's own stream relayed
/// where the television plays it as it is (its HLS, or an MP4 file with the ranges asked for), else converted from
/// its address, as for a browser. A quality asked for by name is a conversion.
async fn prepare_online(app: &AppState, id: i64, version: Option<&str>, start: Option<f64>, quality: Option<&str>) -> Result<Prepared> {
    let start = start.filter(|s| s.is_finite()).unwrap_or(0.0).max(0.0);
    let quality = asked_height(quality).map(|h| h.min(TV_HEIGHT));
    let ask = PlayRequest {
        caps: Some(tv_caps()),
        audio: None,
        quality: quality.map(|h| h.to_string()),
        force_transcode: false,
        start: Some(start),
    };
    let planned = relay::plan(app, id, version, &ask).await?;
    let Some(video) = &planned.probe.video else {
        return Err(AppError::bad("only video can be played on a television"));
    };
    let height = video.height;
    let qualities: Vec<u32> = quality_options(height).into_iter().filter(|h| *h <= TV_HEIGHT).collect();
    let (about, poster) = blocking(|| about_online(app, id))?;
    let flow = Flow::new();
    let (session, relayed, mime, duration, transcode) = match planned.choice {
        choice @ (relay::Choice::Hls | relay::Choice::File) => {
            let hls = matches!(choice, relay::Choice::Hls);
            let rid = crate::util::random_hex(12);
            app.portal.relays.open(&rid, &planned.portal, &planned.url, hls, flow.clone());
            let mime = if hls {
                HLS
            } else if planned.probe.container.contains("webm") {
                "video/webm"
            } else {
                "video/mp4"
            };
            // The provider's own picture, passed on: said as a picture repackaged is.
            let told = hls.then(|| json!({ "copy": true, "audio_copy": true, "relayed": true, "height": height }));
            (None, Some(rid), mime, planned.probe.duration, told)
        }
        relay::Choice::Convert(mut spec, reasons) => {
            relay::ready_to_convert(&planned.tools, &mut spec, &reasons)?;
            let (duration, told) = (spec.duration, spec.describe());
            let s = app.hls.create(0, -id, *spec, start).await;
            (Some(s.id.clone()), None, HLS, duration, Some(told))
        }
    };
    let online = Online { id, relay: relayed, poster, versions: planned.versions, version: planned.version };
    let key = crate::util::random_hex(16);
    let fetched = Arc::new(AtomicBool::new(false));
    app.cast.handed.lock().unwrap().insert(
        key.clone(),
        Handed {
            fetched: fetched.clone(),
            file: 0,
            session: session.clone(),
            subtitle: None,
            poster: None,
            mime,
            device: None,
            flow: flow.clone(),
            lists: None,
            online: Some(online.clone()),
            live: None,
            clip: None,
        },
    );
    let now = Now {
        item: 0,
        file: 0,
        extra: false,
        title: about.title.clone(),
        key,
        session,
        audio: None,
        subtitle: None,
        started: false,
        saved: Instant::now(),
        handed: Instant::now(),
        fetched,
        quality,
        qualities,
        transcode,
        variant: ORIGINAL.to_string(),
        kept: false,
        source: source_told(&planned.probe, 0),
        bytes: 0,
        flow,
        online: Some(online),
        live: None,
        clip: None,
    };
    Ok(Prepared { now, mime, start, duration, about, text: None })
}

/// A channel of live television made ready for a television: the server tunes in for it as for any device, by a
/// television's own limits, and the television is handed the stream under its key. The picture is passed on where
/// a television plays it as it comes, and converted where it does not, or to the quality asked for.
async fn prepare_channel(app: &AppState, id: i64, quality: Option<&str>) -> Result<Prepared> {
    let quality = asked_height(quality).map(|h| h.min(TV_HEIGHT));
    let want = crate::live::stream::Want { caps: Some(tv_caps()), quality, force: false, tv: true };
    let (channel, viewer) = crate::api::live::tune(app, id, &want).await?;
    let told = app.live.streams.told(&viewer);
    // A quality is a way to ask for less than the channel has: more than that is the channel as it comes.
    let quality = quality.filter(|h| told["source"]["height"].as_u64().is_none_or(|has| u64::from(*h) <= has));
    let heights = |v: &Value| -> Vec<u32> {
        v.as_array().map(|l| l.iter().filter_map(Value::as_u64).map(|h| h as u32).filter(|h| *h <= TV_HEIGHT).collect()).unwrap_or_default()
    };
    // What it shows now goes under its name, where its guide says.
    let line = blocking(|| -> Result<Option<String>> {
        Ok(crate::live::programme_at(&*app.db.get()?, &channel, crate::util::now())?.map(|p| p.title))
    })
    .unwrap_or(None);
    let logo = crate::live::logo(app, id).await.ok().flatten().is_some();
    let about = About { title: channel.name.clone(), line, poster: logo.then(String::new) };
    let live = Tuned { channel: id, viewer: viewer.id.clone() };
    let key = crate::util::random_hex(16);
    let fetched = Arc::new(AtomicBool::new(false));
    app.cast.handed.lock().unwrap().insert(
        key.clone(),
        Handed {
            fetched: fetched.clone(),
            file: 0,
            session: None,
            subtitle: None,
            poster: None,
            mime: HLS,
            device: None,
            // What the television fetches of the channel is counted as any viewer's is.
            flow: viewer.flow.clone(),
            lists: None,
            online: None,
            live: Some(live.clone()),
            clip: None,
        },
    );
    let now = Now {
        item: 0,
        file: 0,
        // No place is kept in a channel.
        extra: true,
        title: channel.name.clone(),
        key,
        session: None,
        audio: None,
        subtitle: None,
        started: false,
        saved: Instant::now(),
        handed: Instant::now(),
        fetched,
        quality,
        qualities: heights(&told["qualities"]),
        transcode: Some(told["transcode"].clone()),
        variant: ORIGINAL.to_string(),
        kept: false,
        source: Some(told["source"].clone()).filter(|s| !s.is_null()),
        bytes: 0,
        flow: viewer.flow.clone(),
        online: None,
        live: Some(live),
        clip: None,
    };
    Ok(Prepared { now, mime: HLS, start: 0.0, duration: 0.0, about, text: None })
}

/// One of the server's own short videos made ready for a television: handed over as it is where a television plays
/// the file, converted like a film where it does not.
async fn prepare_clip(app: &AppState, clip: Clip, start: Option<f64>, quality: Option<&str>) -> Result<Prepared> {
    let start = start.filter(|s| s.is_finite()).unwrap_or(0.0).max(0.0);
    let (ffprobe, path) = (app.cfg.ffprobe.clone(), clip.path.clone());
    let probe = tokio::task::spawn_blocking(move || crate::scan::probe::probe_file(&ffprobe, &path))
        .await?
        .map_err(|e| AppError::unavailable(format!("this video could not be read ({e:#})")))?;
    let Some(video) = &probe.video else {
        return Err(AppError::bad("only video can be played on a television"));
    };
    let qualities: Vec<u32> = quality_options(video.height).into_iter().filter(|h| *h <= TV_HEIGHT).collect();
    // As for a film: a quality is a way to ask for less than the video has.
    let quality = asked_height(quality).map(|h| h.min(TV_HEIGHT)).filter(|h| *h < video.height || qualities.contains(h));
    let tools = app.probed_tools().await;
    let hw = blocking(|| app.db.setting_or("transcode.hwaccel", "auto")) != "off";
    let ask = PlayRequest {
        caps: Some(tv_caps()),
        audio: None,
        quality: quality.map(|h| h.to_string()),
        force_transcode: false,
        start: Some(start),
    };
    let decision = decide(&probe, &clip.path, &ask, &tools, hw);
    let (session, mime, duration, transcode) = match decision.method {
        Method::Direct => (None, mime_of(&crate::util::path_str(&clip.path)), probe.duration, None),
        Method::Transcode(spec) => {
            if let Some(why) = refuses(&tools, &spec, &decision.reasons) {
                return Err(AppError::unavailable(why));
            }
            if tools.ffmpeg.is_none() || (spec.copy.is_none() && !(tools.libx264 || tools.vaapi_device.is_some())) {
                return Err(AppError::unavailable(
                    "this video needs converting for a television, but ffmpeg with H.264 encoding is not available on the server",
                ));
            }
            let (duration, told) = (spec.duration, spec.describe());
            let s = app.hls.create(0, 0, *spec, start).await;
            (Some(s.id.clone()), HLS, duration, Some(told))
        }
    };
    let size = std::fs::metadata(&clip.path).map(|m| m.len() as i64).unwrap_or(0);
    let about = About { title: clip.title.clone(), line: clip.line.clone(), poster: None };
    let key = crate::util::random_hex(16);
    let fetched = Arc::new(AtomicBool::new(false));
    let flow = Flow::new();
    app.cast.handed.lock().unwrap().insert(
        key.clone(),
        Handed {
            fetched: fetched.clone(),
            file: 0,
            session: session.clone(),
            subtitle: None,
            poster: None,
            mime,
            device: None,
            flow: flow.clone(),
            lists: None,
            online: None,
            live: None,
            clip: Some(clip.path.clone()),
        },
    );
    let now = Now {
        item: 0,
        file: 0,
        // No place is kept in a trailer.
        extra: true,
        title: clip.title.clone(),
        key,
        session,
        audio: decision.audio_ord,
        subtitle: None,
        started: false,
        saved: Instant::now(),
        handed: Instant::now(),
        fetched,
        quality,
        qualities,
        transcode,
        variant: ORIGINAL.to_string(),
        kept: false,
        source: source_told(&probe, size),
        bytes: size,
        flow,
        online: None,
        live: None,
        clip: Some(clip.address),
    };
    Ok(Prepared { now, mime, start, duration, about, text: None })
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
    let prepared = match (req.portal, req.channel, req.found) {
        (Some(id), _, _) => prepare_online(app, id, req.version.as_deref(), req.start, req.quality.as_deref()).await?,
        (_, Some(id), _) => prepare_channel(app, id, req.quality.as_deref()).await?,
        (_, _, Some(clip)) => prepare_clip(app, clip, req.start, req.quality.as_deref()).await?,
        _ => prepare(app, req.file, req.start, req.audio, req.subtitle, req.quality.as_deref(), None, None).await?,
    };
    let (start, duration) = (prepared.start, prepared.duration);
    let now = prepared.now.clone();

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
    let media = prepared.media(&base_url(app.cfg.bind, playing.local));
    playing.link.send(Cmd::Load(Box::new(media)));
    Ok(json!({ "tv": tv.id, "playing": playing.describe(&app.hls) }))
}

/// What a phone away from home asks for, to play a film on a television near it.
#[derive(Deserialize)]
pub struct AwayStart {
    pub file: i64,
    #[serde(default)]
    pub start: Option<f64>,
    #[serde(default)]
    pub audio: Option<u32>,
    #[serde(default)]
    pub subtitle: Option<String>,
    /// `auto` (as when left out) or a height such as `720`: what the way home carries is for the phone to say.
    #[serde(default)]
    pub quality: Option<String>,
    /// The television's name, as the phone found it.
    #[serde(default)]
    pub tv: String,
    /// Its Cast id (the `id` it gives on the network), and the address the phone reaches it at: what tells whether
    /// the server reaches it too.
    #[serde(default)]
    pub tv_id: Option<String>,
    #[serde(default)]
    pub tv_address: Option<String>,
    /// The picture of this film the phone holds all of, by the word it was kept under (`variant`). When that is the
    /// picture the television would be sent, the phone passes on its own: the answer says `kept`, nothing is
    /// converted here, and nothing of the film is fetched.
    #[serde(default)]
    pub have: Option<String>,
}

/// Hands a phone away from home a film for the television it drives: the paths on this server to fetch it from
/// (with that phone's token only), and what the television shows with it.
pub async fn away_start(app: &AppState, device: i64, req: AwayStart) -> Result<Value> {
    sweep_away(app);
    let name: String = req.tv.trim().chars().take(60).collect();
    let tv = if name.is_empty() { "Television".to_string() } else { name };
    let prepared =
        prepare(app, req.file, req.start, req.audio, req.subtitle, req.quality.as_deref(), Some(device), req.have.as_deref()).await?;
    let media = prepared.media("");
    let answer = with(
        json!({
            "key": prepared.now.key,
            "item": prepared.now.item,
            "file": prepared.now.file,
            "url": media.url,
            "content_type": media.content_type,
            "title": media.title,
            "subtitle": media.subtitle,
            "poster": media.poster,
            "start": media.start,
            "duration": media.duration,
            "text": media.text.map(|t| json!({ "url": t.url, "name": t.name, "language": t.language })),
        }),
        prepared.now.told(&app.hls),
    );
    let away = Away { device, tv, now: prepared.now, position: prepared.start, duration: prepared.duration, heard: Instant::now() };
    app.cast.away.lock().unwrap().insert(away.now.key.clone(), away);
    Ok(answer)
}

/// What a phone away from home says about the television it drives.
#[derive(Deserialize)]
pub struct AwayBeat {
    pub state: State,
    #[serde(default)]
    pub position: Option<f64>,
    #[serde(default)]
    pub duration: Option<f64>,
}

/// The phone's word on how the television plays. The place in the film is written down as for a television at
/// home, and once the film is over, its key is taken back.
pub fn away_beat(app: &AppState, device: i64, key: &str, beat: AwayBeat) -> Result<Value> {
    let (now, position, duration, tv, begin, due, over) = {
        let mut map = app.cast.away.lock().unwrap();
        let a = map
            .get_mut(key)
            .filter(|a| a.device == device && a.heard.elapsed() < away_silence())
            .ok_or_else(|| AppError::not_found("this film is no longer handed to the television; start it again"))?;
        a.heard = Instant::now();
        if let Some(p) = beat.position.filter(|p| p.is_finite() && *p >= 0.0) {
            a.position = p;
        }
        if let Some(d) = beat.duration.filter(|d| d.is_finite() && *d > 0.0) {
            a.duration = d;
        }
        let begin = !a.now.started && matches!(beat.state, State::Playing | State::Paused | State::Ended);
        if begin {
            a.now.started = true;
        }
        let over = beat.state.over();
        let due = a.now.started && !over && (begin || a.now.saved.elapsed() >= AWAY_SAVE_EVERY);
        if due {
            a.now.saved = Instant::now();
        }
        let out = (a.now.clone(), a.position, a.duration, a.tv.clone(), begin, due, over);
        if over {
            map.remove(key);
        }
        out
    };
    if begin {
        event(app, "playback.started", &now, position, duration, &tv);
    }
    // What the phone has fetched so far, as counted here: its screen can show it beside what it measures itself.
    let told = now.told(&app.hls);
    if over {
        finish_away(app, &now, position, duration, &tv, beat.state == State::Ended);
    } else if due {
        save(app, &now, position, duration, false);
    }
    Ok(with(json!({ "ok": true }), told))
}

/// The phone stopped the television: the place written down, the key taken back.
pub fn away_end(app: &AppState, device: i64, key: &str) -> Value {
    let ended = {
        let mut map = app.cast.away.lock().unwrap();
        match map.get(key) {
            Some(a) if a.device == device => map.remove(key),
            _ => None,
        }
    };
    if let Some(a) = ended {
        finish_away(app, &a.now, a.position, a.duration, &a.tv, false);
    }
    json!({ "ok": true })
}

fn finish_away(app: &AppState, now: &Now, position: f64, duration: f64, tv: &str, ended: bool) {
    save(app, now, position, duration, ended);
    if now.started {
        event(app, "playback.stopped", now, position, duration, tv);
    }
    forget(app, now);
}

/// Takes back the films of phones that fell silent: closed, out of reach, or gone.
fn sweep_away(app: &AppState) {
    let silent: Vec<Away> = {
        let mut map = app.cast.away.lock().unwrap();
        let keys: Vec<String> = map.iter().filter(|(_, a)| a.heard.elapsed() >= away_silence()).map(|(k, _)| k.clone()).collect();
        keys.iter().filter_map(|k| map.remove(k)).collect()
    };
    for a in silent {
        tracing::info!("the phone (device {}) playing on {} away from home fell silent: its film is taken back", a.device, a.tv);
        finish_away(app, &a.now, a.position, a.duration, &a.tv, false);
    }
}

/// Looks for silent phones now and then, for as long as the server runs.
pub async fn sweep_away_forever(app: AppState) {
    let every = away_silence().min(Duration::from_secs(60)) / 2;
    loop {
        tokio::time::sleep(every.max(Duration::from_millis(500))).await;
        sweep_away(&app);
    }
}

/// Takes back the address a television was handed, and ends the conversion made for it, or the relay.
fn forget(app: &AppState, now: &Now) {
    app.cast.handed.lock().unwrap().remove(&now.key);
    if let Some(relay) = now.online.as_ref().and_then(|o| o.relay.as_ref()) {
        app.portal.relays.close(relay);
    }
    if let Some(live) = &now.live {
        // The television leaves the channel: with nobody else on it, it stops being fetched there and then.
        let (streams, viewer) = (app.live.streams.clone(), live.viewer.clone());
        tokio::spawn(async move { streams.leave(&viewer).await });
    }
    if let Some(sid) = now.session.clone() {
        let hls = app.hls.clone();
        tokio::spawn(async move { hls.close(&sid).await });
    }
}

fn event(app: &AppState, name: &str, now: &Now, position: f64, duration: f64, tv: &str) {
    if let Some(live) = &now.live {
        // A channel on a television is told of as a channel is: tuned in to, and left.
        let name = match name {
            "playback.started" => "live.started",
            "playback.stopped" => "live.stopped",
            _ => return,
        };
        app.events.emit(name, json!({ "channel": { "id": live.channel, "name": now.title }, "television": tv }));
        return;
    }
    // A film of the provider's library is no title of this one: its start is told where it is asked for.
    if now.extra || now.online.is_some() {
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
    if let Some(online) = &now.online {
        // Kept by its own number, as a browser reports it: played to its end, it stands at its end.
        let at = if ended && duration > 0.0 { duration } else { position };
        if let Err(e) = blocking(|| crate::portal::remember(app, online.id, at, duration)) {
            tracing::warn!("could not save the place in a film of the provider's library playing on a television: {}", e.message());
        }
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
        // A channel goes on being fetched for as long as someone asks for it. A television that is paused asks for
        // nothing and is watching still: the server answers for it. One whose channel stopped coming is told so.
        let tuned = p.now.lock().unwrap().live.clone();
        if let (Some(live), false) = (tuned, status.state.over()) {
            if let Some(viewer) = app.live.streams.viewer(&live.viewer) {
                let told = app.live.streams.told(&viewer);
                if told["state"] == "failed" && !gave_up {
                    gave_up = true;
                    p.link.send(Cmd::GiveUp(told["error"].as_str().unwrap_or("the channel stopped coming").to_string()));
                }
            }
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
    use crate::media::decide::decide;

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
