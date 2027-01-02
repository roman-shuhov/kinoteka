//! Playing a film of the provider's library through the server.
//!
//! A browser here loads nothing from another site, and the portal's addresses are nobody's to see, so a film
//! comes through the server whatever it is. How depends on what it is and on what the device plays, the
//! cheapest way that works:
//!
//! - **The provider's own HLS, relayed.** Its playlists are fetched here and given out with every address in them
//!   swapped for one on the server (`/portal/relay/{id}/{n}`); its pieces come through untouched. Nothing is
//!   decoded, and seeking is the player's own.
//! - **The file, relayed.** A film the device plays as it is (H.264 in MP4) comes through as it is, with the
//!   ranges a player asks for passed on: seeking costs nothing either.
//! - **Converted**, by the film converter (`media::hls`) reading the stream from its address, when the device
//!   cannot play the picture or the sound, or a quality was asked for by name.
//!
//! Every address is held to the rule live television keeps: a portal on the internet does not get to send the
//! server into the home network, redirects included.

use super::{check_online, clean, link, stream_of, Link, VERSION};
use crate::api::App;
use crate::error::{AppError, Result};
use crate::media::decide::{
    asked_height, decide, quality_options, quality_rates, refuses, source_told, Caps, Method, PlayRequest, TranscodeSpec,
};
use crate::media::tools::Tools;
use crate::scan::probe::Probe;
use crate::util::now;
use axum::body::Body;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::Response;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, Read};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A relay nobody has asked anything of for this long is let go (a film can stay paused a good while).
const IDLE: i64 = 6 * 3600;
/// The most films relayed at once, and the most addresses one of them may name.
const MOST_RELAYS: usize = 64;
const MOST_ADDRESSES: usize = 200_000;
/// The most a playlist may be.
const PLAYLIST_BYTES: u64 = 8 * 1024 * 1024;

// ───────────────────────────── fetching ─────────────────────────────

/// What an address answered: its status, and where it was in the end (after redirects).
pub struct Got {
    pub status: u16,
    pub response: ureq::Response,
    pub url: String,
}

/// An address relative to another, as a browser reads one: whole, from the host's root, or beside the other.
pub fn join(base: &str, rel: &str) -> String {
    let rel = rel.trim();
    if let Some((scheme, _)) = rel.split_once("://") {
        if !scheme.is_empty() && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)) {
            return rel.to_string();
        }
    }
    let (scheme, rest) = base.split_once("://").unwrap_or(("http", base));
    if let Some(after) = rel.strip_prefix("//") {
        return format!("{scheme}://{after}");
    }
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let origin = format!("{scheme}://{}", &rest[..authority_end]);
    let path = rest[authority_end..].split(['?', '#']).next().unwrap_or("");
    let path = if path.is_empty() { "/" } else { path };
    if rel.starts_with('/') {
        return format!("{origin}{}", tidy_path(rel));
    }
    if rel.starts_with('?') {
        return format!("{origin}{path}{rel}");
    }
    let dir = &path[..path.rfind('/').map_or(0, |i| i + 1)];
    format!("{origin}{}", tidy_path(&format!("{}{rel}", if dir.is_empty() { "/" } else { dir })))
}

/// A path with its `.` and `..` taken as they are meant; what follows a `?` stays as it is.
fn tidy_path(path: &str) -> String {
    let (path, query) = match path.find('?') {
        Some(i) => (&path[..i], &path[i..]),
        None => (path, ""),
    };
    let mut parts: Vec<&str> = Vec::new();
    let segments: Vec<&str> = path.split('/').collect();
    for (i, segment) in segments.iter().enumerate() {
        match *segment {
            "." => {}
            ".." => {
                if parts.len() > 1 {
                    parts.pop();
                }
            }
            s => parts.push(s),
        }
        // A path that ends in "." or ".." names a folder.
        if i == segments.len() - 1 && matches!(*segment, "." | "..") {
            parts.push("");
        }
    }
    let mut out = parts.join("/");
    if !out.starts_with('/') {
        out.insert(0, '/');
    }
    format!("{out}{query}")
}

/// Asks for an address the portal named, following up to five redirects, each one held to the home-network rule
/// (`live::may_fetch`). A status of 400 or more is an answer too: what to make of it is the caller's to say.
/// `whole` limits the whole of it; without it only a pause of half a minute in what comes ends it (a film).
pub fn fetch(portal: &str, url: &str, range: Option<&str>, whole: Duration) -> Result<Got> {
    fetch_with(portal, url, range, Some(whole))
}

fn fetch_with(portal: &str, url: &str, range: Option<&str>, whole: Option<Duration>) -> Result<Got> {
    let mut builder = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(15)).timeout_read(Duration::from_secs(30)).redirects(0);
    if let Some(whole) = whole {
        builder = builder.timeout(whole);
    }
    let agent = builder.build();
    let mut at = url.to_string();
    for _ in 0..6 {
        if !crate::live::may_fetch(portal, &at) {
            return Err(AppError::Forbidden(
                "the library named an address on the home network, which only a library on the home network may".into(),
            ));
        }
        let mut request = agent.get(&at).set("User-Agent", &format!("Kinoteka/{VERSION}")).set("Accept", "*/*");
        if let Some(range) = range {
            request = request.set("Range", range);
        }
        let response = match request.call() {
            Ok(response) => response,
            Err(ureq::Error::Status(_, response)) => response,
            Err(e) => {
                let why = crate::live::addresses_as(&crate::util::net_reason(&e), "an address");
                return Err(AppError::unavailable(format!("the film's address could not be reached ({why})")));
            }
        };
        let status = response.status();
        if (300..400).contains(&status) && status != 304 {
            let Some(next) = response.header("Location").map(str::to_string) else {
                return Err(AppError::unavailable("the film's address sent the server on without saying where"));
            };
            at = join(&at, &next);
            continue;
        }
        return Ok(Got { status, response, url: at });
    }
    Err(AppError::unavailable("the film's address sends the server round in circles"))
}

/// What a status of 400 or more says to a player.
fn refused(status: u16) -> AppError {
    match status {
        401 | 403 => AppError::unavailable("the library refused the film (its address may have expired: start it again)"),
        404 | 410 => AppError::not_found("the library no longer has this part of the film"),
        code => AppError::unavailable(format!("the film's address answered with status {code}")),
    }
}

// ───────────────────────────── the provider's HLS ─────────────────────────────

/// A playlist with every address in it swapped for the server's: each line that names a playlist or a piece, and
/// every `URI="…"` of a tag (keys, maps, other renditions). `name` gives an address its number, or none when the
/// relay names no more. What has no number is left out: nothing is fetched by a player from elsewhere.
pub fn rewrite(text: &str, base: &str, mut name: impl FnMut(String) -> Option<usize>) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('#') {
            let mut rest = trimmed;
            let mut tag = String::with_capacity(trimmed.len());
            while let Some(at) = rest.find("URI=\"") {
                let start = at + 5;
                let Some(len) = rest[start..].find('"') else { break };
                let address = join(base, &rest[start..start + len]);
                tag.push_str(&rest[..start]);
                match super::web(&json!(address)).and_then(&mut name) {
                    Some(n) => tag.push_str(&n.to_string()),
                    // A key a player could only fetch from elsewhere: it is not given one at all.
                    None => tag.push_str("none"),
                }
                rest = &rest[start + len..];
            }
            tag.push_str(rest);
            out.push_str(&tag);
        } else {
            match super::web(&json!(join(base, trimmed))).and_then(&mut name) {
                Some(n) => out.push_str(&n.to_string()),
                None => continue,
            }
        }
        out.push('\n');
    }
    out
}

/// One film being relayed: where it comes from, and the addresses its playlists named, by number.
pub struct Relay {
    portal: String,
    pub hls: bool,
    addresses: Mutex<(Vec<String>, HashMap<String, usize>)>,
    pub flow: Arc<crate::flow::Flow>,
    touched: AtomicI64,
}

impl Relay {
    fn name(&self, url: String) -> Option<usize> {
        let mut known = self.addresses.lock().unwrap();
        if let Some(n) = known.1.get(&url) {
            return Some(*n);
        }
        if known.0.len() >= MOST_ADDRESSES {
            return None;
        }
        let n = known.0.len();
        known.0.push(url.clone());
        known.1.insert(url, n);
        Some(n)
    }

    fn address(&self, n: usize) -> Option<String> {
        self.addresses.lock().unwrap().0.get(n).cloned()
    }
}

#[derive(Default)]
pub struct Relays {
    map: Mutex<HashMap<String, Arc<Relay>>>,
}

impl Relays {
    pub fn open(&self, id: &str, portal: &str, url: &str, hls: bool, flow: Arc<crate::flow::Flow>) -> Arc<Relay> {
        let relay = Arc::new(Relay {
            portal: portal.to_string(),
            hls,
            addresses: Mutex::new((vec![url.to_string()], HashMap::from([(url.to_string(), 0)]))),
            flow,
            touched: AtomicI64::new(now()),
        });
        let mut map = self.map.lock().unwrap();
        let at = now();
        map.retain(|_, r| at - r.touched.load(Ordering::Relaxed) < IDLE);
        if map.len() >= MOST_RELAYS {
            if let Some(oldest) = map.iter().min_by_key(|(_, r)| r.touched.load(Ordering::Relaxed)).map(|(k, _)| k.clone()) {
                map.remove(&oldest);
            }
        }
        map.insert(id.to_string(), relay.clone());
        relay
    }

    pub fn get(&self, id: &str) -> Option<Arc<Relay>> {
        let relay = self.map.lock().unwrap().get(id).cloned()?;
        relay.touched.store(now(), Ordering::Relaxed);
        Some(relay)
    }

    pub fn close(&self, id: &str) -> bool {
        self.map.lock().unwrap().remove(id).is_some()
    }
}

/// What a part turned out to be once its first bytes were there.
enum Part {
    Playlist(String, String),
    Stream { status: u16, headers: Vec<(&'static str, String)>, reader: Box<dyn Read + Send> },
}

fn is_playlist(content_type: &str, url: &str, start: &[u8]) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
    content_type.contains("mpegurl")
        || path.ends_with(".m3u8")
        || path.ends_with(".m3u")
        || start.starts_with(b"#EXTM3U")
        || start.starts_with(b"\xef\xbb\xbf#EXTM3U")
}

/// A body read from a blocking reader as it comes, a piece at a time: a film is not held in memory.
pub(crate) fn body_from(reader: Box<dyn Read + Send>) -> Body {
    let (mut tx, rx) = tokio::io::duplex(256 * 1024);
    let handle = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let mut reader = reader;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            // A player that went away stops the fetch with it.
            if handle.block_on(tokio::io::AsyncWriteExt::write_all(&mut tx, &buf[..n])).is_err() {
                break;
            }
        }
    });
    Body::from_stream(tokio_util::io::ReaderStream::new(rx))
}

/// `GET /portal/relay/{id}/{n}`: one of the addresses a relayed film is made of: its playlists, rewritten, and
/// its pieces (or the file), passed on as they come, with the range the player asked for.
pub async fn part(relay: Arc<Relay>, n: usize, range: Option<String>) -> Result<Response> {
    let url = relay.address(n).ok_or_else(|| AppError::not_found("no such part of this film"))?;
    let asked = std::time::Instant::now();
    let (portal, hls) = (relay.portal.clone(), relay.hls);
    let part = tokio::task::spawn_blocking(move || -> Result<Part> {
        let got = fetch_with(&portal, &url, range.as_deref(), None)?;
        if got.status >= 400 && got.status != 416 {
            return Err(refused(got.status));
        }
        let header = |name: &str| got.response.header(name).map(str::to_string);
        let content_type = header("Content-Type").unwrap_or_default();
        let mut headers: Vec<(&'static str, String)> = Vec::new();
        for (name, sent) in [
            ("Content-Length", header::CONTENT_LENGTH.as_str()),
            ("Content-Range", header::CONTENT_RANGE.as_str()),
            ("Accept-Ranges", header::ACCEPT_RANGES.as_str()),
        ] {
            if let Some(value) = header(name) {
                headers.push((sent, value));
            }
        }
        let (status, final_url) = (got.status, got.url.clone());
        let mut reader = std::io::BufReader::with_capacity(64 * 1024, got.response.into_reader());
        let start = reader.fill_buf().map(|b| b[..b.len().min(16)].to_vec()).unwrap_or_default();
        if hls && is_playlist(&content_type.to_ascii_lowercase(), &final_url, &start) {
            let bytes = crate::live::read_capped(reader, PLAYLIST_BYTES, "the film's playlist")?;
            return Ok(Part::Playlist(String::from_utf8_lossy(&bytes).trim_start_matches('\u{feff}').to_string(), final_url));
        }
        let kind = if content_type.is_empty() || content_type.starts_with("text/") || content_type == "application/octet-stream" {
            // What a player is told a piece is, where the provider said nothing it can use.
            if hls {
                "video/mp2t".to_string()
            } else {
                "video/mp4".to_string()
            }
        } else {
            content_type
        };
        headers.push((header::CONTENT_TYPE.as_str(), kind));
        Ok(Part::Stream { status, headers, reader: Box::new(reader) })
    })
    .await??;
    let response = match part {
        Part::Playlist(text, base) => {
            let rewritten = rewrite(&text, &base, |address| relay.name(address));
            let mut res = Response::new(Body::from(rewritten));
            res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/vnd.apple.mpegurl"));
            res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
            res
        }
        Part::Stream { status, headers, reader } => {
            relay.flow.asked(asked.elapsed());
            let mut res = Response::new(body_from(reader));
            *res.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
            for (name, value) in headers {
                if let Ok(value) = HeaderValue::from_str(&value) {
                    res.headers_mut().insert(name, value);
                }
            }
            res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            crate::flow::counted(res, &relay.flow)
        }
    };
    Ok(response)
}

// ───────────────────────────── reading a stream ─────────────────────────────

/// How ffmpeg and ffprobe read a stream from the web: only over the web (never a file a playlist might name),
/// as Kinoteka, giving up on a stall of half a minute.
pub fn input_args(converting: bool) -> Vec<String> {
    let mut args: Vec<String> =
        ["-protocol_whitelist", "http,https,tcp,tls,crypto", "-rw_timeout", "30000000"].iter().map(|s| s.to_string()).collect();
    args.extend(["-user_agent".to_string(), format!("Kinoteka/{VERSION}")]);
    if converting {
        args.extend(["-reconnect", "1", "-reconnect_on_network_error", "1", "-reconnect_delay_max", "5"].iter().map(|s| s.to_string()));
    }
    args
}

/// What a stream is made of, as ffprobe reads it from its address, and the name of its format (`hls`,
/// `mov,mp4,…`). Blocking.
pub fn probe_blocking(app: &App, portal: &str, url: &str) -> Result<(Probe, String)> {
    if !crate::live::may_fetch(portal, url) {
        return Err(AppError::Forbidden(
            "the library named an address on the home network, which only a library on the home network may".into(),
        ));
    }
    let mut cmd = std::process::Command::new(&app.cfg.ffprobe);
    cmd.args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams"]).args(input_args(false)).arg(url);
    let out = crate::scan::probe::run_with_timeout(&mut cmd, Duration::from_secs(45))
        .map_err(|e| AppError::unavailable(format!("the film could not be read ({e:#})")))?;
    let key = link(&app.db).map(|l| l.key).unwrap_or_default();
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        let last = said.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("ffprobe could not read it");
        return Err(AppError::unavailable(clean(&format!("the film could not be read: {last}"), &key)));
    }
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|_| AppError::unavailable("the film could not be read"))?;
    Ok((crate::scan::probe::parse_probe(&v), v["format"]["format_name"].as_str().unwrap_or("").to_string()))
}

/// How a film goes to a device.
pub enum Choice {
    /// The provider's HLS, relayed.
    Hls,
    /// The file, relayed with the ranges asked for.
    File,
    /// Converted from its address.
    Convert(Box<TranscodeSpec>, Vec<String>),
}

pub fn is_hls(format: &str) -> bool {
    format.split(',').any(|f| f == "hls" || f == "applehttp")
}

/// The cheapest way that works for this device: the provider's HLS when the device plays its picture and sound,
/// the file as it is when it plays that, else a conversion (also whenever a quality is asked for by name, which
/// only a conversion keeps to).
pub fn choose(probe: &Probe, format: &str, req: &PlayRequest, tools: &Tools, hw_allowed: bool, url: &str) -> Choice {
    let baseline = Caps::baseline();
    let caps = req.caps.as_ref().unwrap_or(&baseline);
    let has = |list: &[String], v: &str| list.iter().any(|x| x.eq_ignore_ascii_case(v));
    let named = asked_height(req.quality.as_deref()).is_some();
    let hls = is_hls(format);
    if hls && !req.force_transcode && !named {
        let picture = probe.video.as_ref().is_none_or(|v| {
            v.codec == "h264"
                && v.bit_depth <= 8
                && v.pix_fmt.as_deref().is_none_or(|p| matches!(p, "yuv420p" | "yuvj420p"))
                && has(&caps.video, "h264")
                && caps.max_height.is_none_or(|most| v.height <= most)
        });
        let sound =
            probe.audio.iter().all(|a| (a.codec == "aac" && has(&caps.audio, "aac")) || (a.codec == "mp3" && has(&caps.audio, "mp3")));
        if picture && sound {
            return Choice::Hls;
        }
    }
    let path = std::path::Path::new(url);
    let decision = decide(probe, path, req, tools, hw_allowed);
    match decision.method {
        // A playlist is no file to hand a player.
        Method::Direct if !hls => Choice::File,
        Method::Transcode(spec) => Choice::Convert(spec, decision.reasons),
        Method::Direct => {
            let forced = PlayRequest { force_transcode: true, ..req.clone() };
            let decision = decide(probe, path, &forced, tools, hw_allowed);
            match decision.method {
                Method::Transcode(spec) => Choice::Convert(spec, decision.reasons),
                // Sound alone that plays as it is: relayed as the playlist it is.
                Method::Direct => Choice::Hls,
            }
        }
    }
}

/// A format's name as people know it: what ffprobe calls `mov,mp4,m4a,3gp,3g2,mj2` is MP4.
pub fn format_told(format: &str) -> String {
    let has = |n: &str| format.split(',').any(|f| f == n);
    if is_hls(format) {
        "HLS".into()
    } else if has("mp4") || has("mov") {
        "MP4".into()
    } else if has("matroska") || has("webm") {
        "Matroska".into()
    } else if has("mpegts") {
        "MPEG-TS".into()
    } else {
        format.split(',').next().filter(|f| !f.is_empty()).unwrap_or("of a kind ffprobe does not name").to_string()
    }
}

/// In words, how a film would go to a browser: for the check.
pub fn how_for_browser(probe: &Probe, format: &str) -> &'static str {
    let tools = Tools { libx264: true, ffmpeg: Some(String::new()), ..Default::default() };
    match choose(probe, format, &PlayRequest::default(), &tools, false, "http://x/") {
        Choice::Hls => "passed on untouched: the provider's own HLS, relayed by the server",
        Choice::File => "passed on untouched: the file, relayed by the server with seeking",
        Choice::Convert(..) => "converted to H.264 and AAC by the server, as it plays",
    }
}

#[derive(Deserialize)]
pub struct PlayBody {
    pub id: i64,
    /// Which of the versions the portal gives the film in ("HD", "1080p"…), when one was chosen.
    #[serde(default)]
    pub version: Option<String>,
    #[serde(flatten)]
    pub req: PlayRequest,
}

/// The sound tracks of a stream, as a player's menu lists them.
fn sound_list(probe: &Probe) -> Vec<Value> {
    probe
        .audio
        .iter()
        .map(|a| {
            let mut label = a.language.as_deref().map(|l| l.to_uppercase()).unwrap_or_default();
            let what = format!(
                "{} {}",
                a.codec.to_uppercase(),
                match a.channels {
                    1 => "mono".to_string(),
                    2 => "stereo".to_string(),
                    6 => "5.1".to_string(),
                    8 => "7.1".to_string(),
                    n => format!("{n}ch"),
                }
            );
            if label.is_empty() {
                label = what;
            } else {
                label = format!("{label}, {what}");
            }
            json!({ "ord": a.ord, "label": label, "language": a.language, "codec": a.codec, "channels": a.channels })
        })
        .collect()
}

/// One variant of an HLS master playlist: where it is, and the picture it says it has.
#[derive(Debug, PartialEq)]
pub struct Variant {
    pub url: String,
    pub width: u32,
    pub height: u32,
}

/// The variant of an HLS master playlist with the largest picture (then the most bits), where each variant carries
/// its own sound: what a conversion reads, instead of every variant at once. `None` for a playlist that is no
/// master, or whose sound comes apart from its pictures.
pub fn best_variant(text: &str, base: &str) -> Option<Variant> {
    let mut best: Option<((u32, u64), Variant)> = None;
    let mut pending = None;
    for line in text.lines().map(str::trim) {
        if let Some(attrs) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            if attribute(attrs, "AUDIO").is_some() {
                return None;
            }
            let (width, height) = attribute(attrs, "RESOLUTION")
                .and_then(|r| r.split_once(['x', 'X']))
                .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
                .unwrap_or((0, 0));
            let bits = attribute(attrs, "BANDWIDTH").and_then(|b| b.parse().ok()).unwrap_or(0);
            pending = Some((width, height, bits));
        } else if !line.is_empty() && !line.starts_with('#') {
            if let Some((width, height, bits)) = pending.take() {
                if best.as_ref().is_none_or(|(rank, _)| (height, bits) > *rank) {
                    best = Some(((height, bits), Variant { url: join(base, line), width, height }));
                }
            }
        }
    }
    best.map(|(_, variant)| variant)
}

/// One attribute of an HLS tag's list (`BANDWIDTH=…,RESOLUTION=…,CODECS="a,b"`), without its quotes.
fn attribute<'a>(attrs: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = attrs;
    while !rest.is_empty() {
        let (key, after) = rest.split_once('=')?;
        let (value, next) = if let Some(quoted) = after.strip_prefix('"') {
            let end = quoted.find('"')?;
            (&quoted[..end], quoted[end + 1..].trim_start_matches(','))
        } else {
            match after.split_once(',') {
                Some((v, n)) => (v, n),
                None => (after, ""),
            }
        };
        if key.trim().eq_ignore_ascii_case(name) {
            return Some(value.trim());
        }
        rest = next;
    }
    None
}

/// The best variant of the provider's HLS, where it is a master playlist. Blocking.
pub fn best_of(portal: &str, url: &str) -> Option<Variant> {
    let got = fetch(portal, url, None, Duration::from_secs(20)).ok().filter(|g| g.status < 400)?;
    let base = got.url.clone();
    let text = crate::live::read_capped(got.response.into_reader(), PLAYLIST_BYTES, "the film's playlist").ok()?;
    best_variant(&String::from_utf8_lossy(&text), &base).filter(|v| v.url != url)
}

/// A film of the provider's library looked at for one device: where it comes from, what it is made of, and the
/// cheapest way it goes to what that device plays.
pub struct Planned {
    /// The portal's own address, which says what a film's addresses may name.
    pub portal: String,
    /// The film's address (of the one variant a conversion reads, where it is converted).
    pub url: String,
    pub probe: Probe,
    pub choice: Choice,
    /// The versions the portal gives the film in, and the one this is.
    pub versions: Vec<String>,
    pub version: Option<String>,
    pub tools: Tools,
}

/// Asks the portal for a film's address, reads what the film is made of, and chooses how it goes to a device that
/// plays what `req` says: a browser, an app, or a television the server plays on.
pub async fn plan(app: &Arc<App>, id: i64, version: Option<&str>, req: &PlayRequest) -> Result<Planned> {
    check_online(&app.cfg)?;
    let Link { url: portal, .. } = link(&app.db).ok_or_else(|| AppError::not_found("no provider's library has been set up"))?;
    let (app2, wanted) = (app.clone(), version.map(str::to_string));
    let (mut url, versions, chosen) = tokio::task::spawn_blocking(move || stream_of(&app2, id, wanted.as_deref())).await??;
    let (app2, portal2, url2) = (app.clone(), portal.clone(), url.clone());
    let (mut probe, format) = tokio::task::spawn_blocking(move || probe_blocking(&app2, &portal2, &url2)).await??;
    let tools = app.probed_tools().await;
    if tools.ffmpeg.is_none() {
        return Err(AppError::unavailable("ffmpeg is not available on the server, so no film can be fetched"));
    }
    let hw_allowed = crate::api::blocking(|| app.db.setting_or("transcode.hwaccel", "auto")) != "off";
    let mut choice = choose(&probe, &format, req, &tools, hw_allowed, &url);
    if is_hls(&format) {
        // What ffprobe reads of a master playlist is its first variant: the best one is what the film is.
        let (portal2, url2) = (portal.clone(), url.clone());
        if let Ok(Some(best)) = tokio::task::spawn_blocking(move || best_of(&portal2, &url2)).await {
            if matches!(choice, Choice::Convert(..)) {
                // A conversion reads that variant alone, and not all of them.
                let (app2, portal2, variant) = (app.clone(), portal.clone(), best.url.clone());
                if let Ok(Ok((variant_probe, _))) = tokio::task::spawn_blocking(move || probe_blocking(&app2, &portal2, &variant)).await {
                    if let again @ Choice::Convert(..) = choose(&variant_probe, "hls", req, &tools, hw_allowed, &best.url) {
                        (choice, probe, url) = (again, variant_probe, best.url);
                    }
                }
            } else if let Some(video) = probe.video.as_mut().filter(|v| best.height > v.height) {
                // Relayed, the player goes up to it by itself.
                (video.width, video.height) = (best.width, best.height);
            }
        }
    }
    Ok(Planned { portal, url, probe, choice, versions, version: chosen, tools })
}

/// A conversion of a film read from its address: its keyframes are not known here, so the picture is made anew, and
/// ffmpeg reads the web only. Refused in words where this server cannot make it.
pub fn ready_to_convert(tools: &Tools, spec: &mut TranscodeSpec, reasons: &[String]) -> Result<()> {
    if let Some(why) = refuses(tools, spec, reasons) {
        return Err(AppError::unavailable(why));
    }
    if !(tools.libx264 || tools.vaapi_device.is_some()) {
        return Err(AppError::unavailable("this film needs converting, but ffmpeg with H.264 encoding is not available on the server"));
    }
    spec.may_copy = false;
    spec.copy = None;
    spec.input = input_args(true);
    Ok(())
}

/// `POST /portal/play`: plays a film or an episode on this device, the cheapest way it can. Answers as a film of
/// the library does (`method`, `url`, `duration`, …), so that the same player plays it.
pub async fn play(app: &Arc<App>, body: PlayBody) -> Result<Value> {
    let id = body.id;
    let Planned { portal, url, probe, choice, versions, version: chosen, tools } =
        plan(app, id, body.version.as_deref(), &body.req).await?;
    let position = crate::api::blocking(|| -> Result<Option<f64>> {
        Ok(app.db.get()?.query_row("SELECT position FROM portal_progress WHERE ref=?1", [id], |r| r.get(0)).ok())
    })?;
    let height = probe.video.as_ref().map(|v| v.height).unwrap_or(0);
    let qualities = if probe.video.is_some() { quality_options(height) } else { vec![] };
    let mut out = json!({
        "id": id,
        "duration": probe.duration,
        "audio": [],
        "audio_selected": null,
        "subtitles": [],
        "chapters": [],
        "quality_kbps": quality_rates(&qualities),
        "qualities": qualities,
        "source": source_told(&probe, 0),
        "versions": versions,
        "version": chosen,
        "position": position,
    });
    let o = out.as_object_mut().unwrap();
    match choice {
        choice @ (Choice::Hls | Choice::File) => {
            let rid = crate::util::random_hex(12);
            let played = app.plays.begin(&rid, -id, 0, None, 0);
            let hls = matches!(choice, Choice::Hls);
            app.portal.relays.open(&rid, &portal, &url, hls, played.flow.clone());
            o.insert("method".into(), json!(if hls { "hls" } else { "direct" }));
            o.insert("url".into(), json!(format!("/api/v1/portal/relay/{rid}/0")));
            o.insert("relay".into(), json!(rid));
            o.insert("play".into(), json!(rid));
            // The provider's own picture, passed on: as a player says of a film's picture repackaged.
            o.insert(
                "transcode".into(),
                if hls { json!({ "copy": true, "audio_copy": true, "relayed": true, "height": height }) } else { Value::Null },
            );
            o.insert("how".into(), json!(if hls { "relay-hls" } else { "relay-file" }));
        }
        Choice::Convert(mut spec, reasons) => {
            ready_to_convert(&tools, &mut spec, &reasons)?;
            let audio = spec.audio_ord;
            let info = spec.describe();
            let duration = spec.duration;
            let session = app.hls.create(0, -id, *spec, body.req.start.unwrap_or(0.0)).await;
            app.plays.begin(&session.id, -id, 0, Some(session.id.clone()), 0);
            o.insert("method".into(), json!("hls"));
            o.insert("url".into(), json!(format!("/api/v1/hls/{}/master.m3u8", session.id)));
            o.insert("session".into(), json!(session.id));
            o.insert("play".into(), json!(session.id));
            o.insert("transcode".into(), info);
            o.insert("duration".into(), json!(duration));
            o.insert("audio".into(), json!(sound_list(&probe)));
            o.insert("audio_selected".into(), json!(audio));
            o.insert("reasons".into(), json!(reasons));
            o.insert("how".into(), json!("convert"));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::probe::{AudioTrack, VideoInfo};

    #[test]
    fn addresses_are_read_as_a_browser_reads_them() {
        let base = "http://cdn.example:8080/vod/film/master.m3u8?token=abc";
        assert_eq!(join(base, "720/index.m3u8"), "http://cdn.example:8080/vod/film/720/index.m3u8");
        assert_eq!(join(base, "../other/x.ts?t=1"), "http://cdn.example:8080/vod/other/x.ts?t=1");
        assert_eq!(join(base, "/abs/seg.ts"), "http://cdn.example:8080/abs/seg.ts");
        assert_eq!(join(base, "//other.example/a.ts"), "http://other.example/a.ts");
        assert_eq!(join(base, "https://other.example/a.ts"), "https://other.example/a.ts");
        assert_eq!(join(base, "?part=2"), "http://cdn.example:8080/vod/film/master.m3u8?part=2");
        assert_eq!(join("http://h.example", "a.ts"), "http://h.example/a.ts");
        assert_eq!(join("http://h.example/a/b/c.m3u8", "../../../../x.ts"), "http://h.example/x.ts");
        assert_eq!(join("http://h.example/a/b/", "./c/./d.ts"), "http://h.example/a/b/c/d.ts");
    }

    #[test]
    fn a_playlist_names_only_the_servers_own_addresses() {
        let master = "#EXTM3U\r\n#EXT-X-SESSION-KEY:METHOD=AES-128,URI=\"https://keys.example/k1\"\r\n\
            #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",NAME=\"Русский\",URI=\"audio/ru.m3u8\"\r\n\
            #EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=1280x720,AUDIO=\"a\"\r\n720/index.m3u8?t=1\r\n\
            \r\n#EXT-X-STREAM-INF:BANDWIDTH=900000\r\nhttp://cdn2.example/360.m3u8\r\n\
            #EXT-X-MAP:URI=\"init.mp4\"\r\n#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://fairplay\",KEYFORMAT=\"x\"\r\nfile:///etc/passwd\r\n";
        let mut named: Vec<String> = Vec::new();
        let out = rewrite(master, "http://cdn.example/film/master.m3u8", |a| {
            named.push(a);
            Some(named.len())
        });
        assert_eq!(
            named,
            [
                "https://keys.example/k1",
                "http://cdn.example/film/audio/ru.m3u8",
                "http://cdn.example/film/720/index.m3u8?t=1",
                "http://cdn2.example/360.m3u8",
                "http://cdn.example/film/init.mp4"
            ]
        );
        assert_eq!(
            out,
            "#EXTM3U\n#EXT-X-SESSION-KEY:METHOD=AES-128,URI=\"1\"\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",NAME=\"Русский\",URI=\"2\"\n\
             #EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=1280x720,AUDIO=\"a\"\n3\n#EXT-X-STREAM-INF:BANDWIDTH=900000\n4\n\
             #EXT-X-MAP:URI=\"5\"\n#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"none\",KEYFORMAT=\"x\"\n"
        );
        // A relay that names no more leaves out what it cannot name.
        assert_eq!(rewrite("#EXTINF:2,\nseg-1.ts\n", "http://h/x.m3u8", |_| None), "#EXTINF:2,\n");
    }

    #[test]
    fn a_conversion_reads_the_best_variant_that_carries_its_own_sound() {
        let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=800000,RESOLUTION=640x360,CODECS=\"avc1.4d401e,mp4a.40.2\"\nlow/index.m3u8\n\
            #EXT-X-STREAM-INF:BANDWIDTH=5000000,RESOLUTION=1920x1080\nhigh/index.m3u8?t=1\n\
            #EXT-X-STREAM-INF:BANDWIDTH=2500000,RESOLUTION=1280x720\nmid/index.m3u8\n";
        assert_eq!(
            best_variant(master, "http://cdn.example/f/master.m3u8"),
            Some(Variant { url: "http://cdn.example/f/high/index.m3u8?t=1".into(), width: 1920, height: 1080 })
        );
        let apart = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=800000,AUDIO=\"aac\"\nv.m3u8\n";
        assert_eq!(best_variant(apart, "http://cdn.example/f/master.m3u8"), None);
        assert_eq!(best_variant("#EXTM3U\n#EXTINF:4,\nseg-1.ts\n", "http://cdn.example/f/v.m3u8"), None);
        assert_eq!(attribute("BANDWIDTH=1,CODECS=\"a,b\",RESOLUTION=2x3", "resolution"), Some("2x3"));
        assert_eq!(attribute("CODECS=\"a,b\"", "CODECS"), Some("a,b"));
    }

    fn film(codec: &str, audio: &str, container: &str) -> Probe {
        Probe {
            container: container.into(),
            duration: 600.0,
            video: Some(VideoInfo {
                codec: codec.into(),
                width: 1280,
                height: 720,
                pix_fmt: Some("yuv420p".into()),
                bit_depth: 8,
                fps: 25.0,
                profile: Some("High".into()),
                level: Some(31),
                ..Default::default()
            }),
            audio: vec![AudioTrack { codec: audio.into(), channels: 2, profile: Some("LC".into()), ..Default::default() }],
            ..Default::default()
        }
    }

    #[test]
    fn a_film_goes_the_cheapest_way_the_device_plays() {
        let tools = Tools { libx264: true, ffmpeg: Some("6.1".into()), ..Default::default() };
        let web = PlayRequest::default();
        let kind = |c: Choice| match c {
            Choice::Hls => "hls",
            Choice::File => "file",
            Choice::Convert(..) => "convert",
        };
        assert_eq!(kind(choose(&film("h264", "aac", "hls"), "hls", &web, &tools, false, "http://x/a.m3u8")), "hls");
        assert_eq!(kind(choose(&film("h264", "aac", "mp4"), "mov,mp4,m4a,3gp,3g2,mj2", &web, &tools, false, "http://x/a.mp4")), "file");
        assert_eq!(kind(choose(&film("hevc", "aac", "hls"), "hls", &web, &tools, false, "http://x/a.m3u8")), "convert");
        assert_eq!(kind(choose(&film("h264", "ac3", "hls"), "hls", &web, &tools, false, "http://x/a.m3u8")), "convert");
        assert_eq!(kind(choose(&film("h264", "ac3", "mkv"), "matroska,webm", &web, &tools, false, "http://x/a.mkv")), "convert");
        // A quality asked for by name is a conversion, and so is one asked to be converted.
        let named = PlayRequest { quality: Some("480".into()), ..Default::default() };
        assert_eq!(kind(choose(&film("h264", "aac", "hls"), "hls", &named, &tools, false, "http://x/a.m3u8")), "convert");
        let forced = PlayRequest { force_transcode: true, ..Default::default() };
        assert_eq!(kind(choose(&film("h264", "aac", "mp4"), "mov,mp4", &forced, &tools, false, "http://x/a.mp4")), "convert");
        // A device that plays HEVC is relayed the provider's HEVC as it is.
        let hevc_tv = PlayRequest {
            caps: Some(Caps {
                containers: vec!["mp4".into()],
                video: vec!["hevc".into(), "h264".into()],
                audio: vec!["aac".into()],
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(kind(choose(&film("hevc", "aac", "mp4"), "mov,mp4", &hevc_tv, &tools, false, "http://x/a.mp4")), "file");
    }

    #[test]
    fn a_conversion_reads_the_web_only_and_keeps_its_address_to_itself() {
        let args = input_args(true);
        let at = args.iter().position(|a| a == "-protocol_whitelist").unwrap();
        assert_eq!(args[at + 1], "http,https,tcp,tls,crypto");
        let mut spec = TranscodeSpec { path: "http://cdn.example/f.mkv?token=secret".into(), input: args, ..Default::default() };
        assert!(spec.remote());
        assert_eq!(
            spec.told_safely("http://cdn.example/f.mkv?token=secret: Server returned 403"),
            "the stream's address: Server returned 403"
        );
        spec.input.clear();
        assert_eq!(spec.told_safely("/films/a.mkv: error"), "/films/a.mkv: error");
    }
}
