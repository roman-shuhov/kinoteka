//! Live television: channels from a playlist, what each of them shows from a guide, and recordings.
//!
//! A subscription to television over the internet is a link to a playlist (see `m3u`): a list of channels, each
//! with an address its stream is fetched from. The owner gives the server that link, and from then on the server
//! reads the playlist and the guide it names (see `xmltv`), keeps both up to date, plays a channel to whoever asks
//! (see `stream`) and records programmes (see `dvr`).
//!
//! These are connections out of the house, so the rules of the rest of the server hold here too. Nothing is
//! contacted until the owner has added a link, and then only what serves it: the playlist's own address, the
//! guide's, a channel's logo the first time it is shown, and a channel's stream while someone watches or records
//! it. `--offline` switches all of it off. A playlist's link holds the subscription's key: it is told to nobody,
//! not even to the admin who typed it, and neither are the channels' addresses. And a playlist that came from the
//! internet does not get to name places on the home network for the server to fetch from.

pub mod dvr;
pub mod m3u;
pub mod moves;
pub mod series;
pub mod stream;
pub mod xmltv;

use crate::api::App;
use crate::config::VERSION;
use crate::db::Db;
use crate::error::{AppError, Result};
use crate::scan::probe::Probe;
use crate::util::{net_reason, now, search_key, sha256_hex};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::net::{IpAddr, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How often a playlist is read again: addresses and keys in it change now and then.
const PLAYLIST_EVERY: i64 = 24 * 3600;
/// How often a guide is read again. Guides reach a few days ahead and are corrected as the day goes.
const GUIDE_EVERY: i64 = 12 * 3600;
/// After a reading that failed, how long until the next try.
const RETRY_AFTER: i64 = 30 * 60;
/// How long a programme that has ended stays in the guide, and how far ahead programmes are kept.
const KEEP_BEHIND: i64 = 6 * 3600;
const KEEP_AHEAD: i64 = 8 * 86_400;
/// The largest playlist and the largest logo that are taken.
const PLAYLIST_BYTES: u64 = 64 * 1024 * 1024;
const LOGO_BYTES: u64 = 3 * 1024 * 1024;
/// The most of a guide that is read, as it arrives (usually gzipped, a tenth of what it unpacks to).
const GUIDE_BYTES: u64 = 1024 * 1024 * 1024;
/// How wide a channel's logo is kept.
const LOGO_WIDTH: u32 = 320;
/// A logo that could not be had is not asked for again for this long.
const NO_LOGO_FOR: i64 = 6 * 3600;

pub struct Live {
    pub streams: Arc<stream::Streams>,
    pub dvr: dvr::Dvr,
    /// Rings each time a guide was read, so that the series to record are looked for in it at once.
    pub guide_read: tokio::sync::Notify,
    /// Sources whose playlist or guide is being read right now, and which of the two.
    busy: Mutex<HashMap<i64, &'static str>>,
    logo_slots: tokio::sync::Semaphore,
    /// Logos that could not be had, and until when they are left alone.
    no_logo: Mutex<HashMap<String, i64>>,
}

impl Live {
    pub fn new(cfg: &crate::config::Config) -> Live {
        Live {
            streams: stream::Streams::new(cfg.cache_dir().join("live").join("streams"), cfg.ffmpeg.clone(), cfg.ffprobe.clone()),
            dvr: dvr::Dvr::default(),
            guide_read: tokio::sync::Notify::new(),
            busy: Mutex::default(),
            logo_slots: tokio::sync::Semaphore::new(6),
            no_logo: Mutex::default(),
        }
    }

    /// Marks a source as being read, unless it already is. The mark goes when what is returned is dropped.
    fn begin(self: &Arc<Self>, source: i64, what: &'static str) -> Option<Busy> {
        let mut busy = self.busy.lock().unwrap();
        if busy.contains_key(&source) {
            return None;
        }
        busy.insert(source, what);
        Some(Busy { live: self.clone(), source })
    }

    fn reading(&self, source: i64) -> Option<&'static str> {
        self.busy.lock().unwrap().get(&source).copied()
    }
}

struct Busy {
    live: Arc<Live>,
    source: i64,
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.live.busy.lock().unwrap().remove(&self.source);
    }
}

/// Live television reaches out of the house for everything it does: an offline server has none.
pub fn check_online(cfg: &crate::config::Config) -> Result<()> {
    if cfg.offline {
        return Err(AppError::Forbidden("the server runs in offline mode, so no television is fetched from the internet".into()));
    }
    Ok(())
}

// ───────────────────────────── addresses ─────────────────────────────

/// The host and port of a web address, the host in lower case.
pub fn host_of(url: &str) -> Option<(String, u16)> {
    let (scheme, rest) = url.split_once("://")?;
    let port = match scheme.to_ascii_lowercase().as_str() {
        "http" => 80,
        "https" => 443,
        _ => return None,
    };
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority.rsplit_once('@').map(|(_, host)| host).unwrap_or(authority);
    let (host, port) = match authority.strip_prefix('[') {
        Some(v6) => {
            let (host, after) = v6.split_once(']')?;
            (host, after.strip_prefix(':').and_then(|p| p.parse().ok()).unwrap_or(port))
        }
        None => match authority.rsplit_once(':') {
            Some((host, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => (host, p.parse().ok()?),
            _ => (authority, port),
        },
    };
    (!host.is_empty()).then(|| (host.to_ascii_lowercase(), port))
}

/// An address on this machine or on a home network: nothing a stranger's playlist should send the server to.
pub(crate) fn inner(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(a) => {
            let [first, second, ..] = a.octets();
            a.is_loopback()
                || a.is_private()
                || a.is_link_local()
                || a.is_unspecified()
                || a.is_broadcast()
                || a.is_multicast()
                // Addresses carriers and overlay networks (Tailscale) hand out behind their own gateways.
                || (first == 100 && (64..128).contains(&second))
        }
        IpAddr::V6(a) => {
            let first = a.segments()[0];
            a.is_loopback() || a.is_unspecified() || a.is_multicast() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80
        }
    }
}

pub(crate) fn resolve(host: &str, port: u16) -> Vec<IpAddr> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return vec![ip];
    }
    (host, port).to_socket_addrs().map(|found| found.map(|a| a.ip()).collect()).unwrap_or_default()
}

/// Whether an address named inside a playlist (a channel, a logo, a guide) may be fetched. A playlist that came
/// from the internet does not get to send the server to its own machine or to the home network; one that is itself
/// kept at home (a tuner, another server in the house) may name what it likes.
fn may_fetch_with(source: &str, target: &str, resolve: &dyn Fn(&str, u16) -> Vec<IpAddr>) -> bool {
    let Some((target_host, target_port)) = host_of(target) else { return false };
    let at_home = |host: &str, port: u16| resolve(host, port).into_iter().any(inner);
    if !at_home(&target_host, target_port) {
        return true;
    }
    host_of(source).is_some_and(|(host, port)| at_home(&host, port))
}

pub fn may_fetch(source: &str, target: &str) -> bool {
    may_fetch_with(source, target, &resolve)
}

/// What ffmpeg or a library said went wrong, without the addresses it quotes: they hold the subscription's key.
pub fn without_addresses(text: &str) -> String {
    addresses_as(text, "the channel's address")
}

/// The same, each address said as `word`.
pub fn addresses_as(text: &str, word: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("http://").into_iter().chain(rest.find("https://")).min() {
        out.push_str(&rest[..at]);
        out.push_str(word);
        let end = rest[at..].find(|c: char| c.is_whitespace() || matches!(c, '\'' | '"' | '>' | ')')).map(|n| at + n).unwrap_or(rest.len());
        // A sentence's own full stop or colon after the address stays with the sentence.
        let address = &rest[at..end];
        let kept = address.len() - address.trim_end_matches(['.', ':', ',']).len();
        rest = &rest[end - kept..];
    }
    out.push_str(rest);
    out
}

// ───────────────────────────── fetching ─────────────────────────────

fn agent(whole: Duration) -> ureq::Agent {
    ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(15)).timeout(whole).build()
}

/// Asks for `what` ("the playlist", "the guide", "the logo") at an address. The address is never part of what is
/// said when it fails.
fn get(url: &str, what: &str, whole: Duration) -> Result<ureq::Response> {
    match agent(whole).get(url).set("User-Agent", &format!("kinoteka/{VERSION}")).set("Accept", "*/*").call() {
        Ok(response) => Ok(response),
        Err(ureq::Error::Status(code @ (401 | 403), _)) => {
            Err(AppError::unavailable(format!("{what}'s address refused the request (status {code}): the link may have expired")))
        }
        Err(ureq::Error::Status(404 | 410, _)) => Err(AppError::unavailable(format!("there is nothing at {what}'s address (any more)"))),
        Err(ureq::Error::Status(code, _)) => Err(AppError::unavailable(format!("{what}'s address answered with status {code}"))),
        Err(e) => Err(AppError::unavailable(format!("could not reach {what}'s address ({})", net_reason(&e)))),
    }
}

pub(crate) fn read_capped(reader: impl Read, cap: u64, what: &str) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(cap + 1).read_to_end(&mut bytes).map_err(|_| AppError::unavailable(format!("{what} broke off while it was being read")))?;
    if bytes.len() as u64 > cap {
        return Err(AppError::bad(format!("{what} is larger than the {} MB the server takes", cap / 1024 / 1024)));
    }
    Ok(bytes)
}

fn fetch_playlist(url: &str) -> Result<m3u::Playlist> {
    let bytes = read_capped(get(url, "the playlist", Duration::from_secs(120))?.into_reader(), PLAYLIST_BYTES, "the playlist")?;
    m3u::parse(&crate::media::subs::decode_text(&bytes)).map_err(|why| AppError::bad(why.explain()))
}

// ───────────────────────────── sources ─────────────────────────────

#[derive(Debug, Clone)]
struct Source {
    id: i64,
    url: String,
    guide_url: Option<String>,
    guides: Vec<String>,
}

fn source(c: &Connection, id: i64) -> Result<Source> {
    c.query_row("SELECT id, url, guide_url, guides FROM live_sources WHERE id=?1", [id], |r| {
        Ok(Source {
            id: r.get(0)?,
            url: r.get(1)?,
            guide_url: r.get(2)?,
            guides: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(),
        })
    })
    .optional()?
    .ok_or_else(|| AppError::not_found("no such playlist"))
}

/// A link as it may be kept: a web address, trimmed.
fn clean_link(link: &str, what: &str) -> Result<String> {
    let link = link.trim();
    if !m3u::web_address(link) {
        return Err(AppError::bad(format!("{what} is a web address: it starts with http:// or https://")));
    }
    Ok(link.to_string())
}

/// What is written down of a playlist just read: its channels are put in step with it. A channel that is still
/// there keeps its number here, and with it whether it is a favourite, hidden, or due to be recorded.
fn store_playlist(c: &mut Connection, source: i64, list: &m3u::Playlist) -> Result<(usize, usize)> {
    let tx = c.transaction()?;
    let before: HashMap<String, i64> = {
        let mut stmt = tx.prepare("SELECT key, id FROM live_channels WHERE source_id=?1")?;
        let rows = stmt.query_map([source], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut added = 0;
    {
        let mut put = tx.prepare(
            "INSERT INTO live_channels(source_id, key, name, search, number, grp, logo, guide_id, guide_name, shift, radio, url, user_agent, referrer, ord, archive)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
             ON CONFLICT(source_id, key) DO UPDATE SET name=excluded.name, search=excluded.search, number=excluded.number, grp=excluded.grp,
               logo=excluded.logo, guide_id=excluded.guide_id, guide_name=excluded.guide_name, shift=excluded.shift, radio=excluded.radio,
               url=excluded.url, user_agent=excluded.user_agent, referrer=excluded.referrer, ord=excluded.ord, archive=excluded.archive",
        )?;
        for (ord, ch) in list.channels.iter().enumerate() {
            added += usize::from(!before.contains_key(&ch.key));
            put.execute(params![
                source,
                ch.key,
                ch.name,
                search_key(&[Some(&ch.name), ch.group.as_deref()]),
                ch.number,
                ch.group,
                ch.logo,
                ch.guide_id,
                ch.guide_name,
                ch.shift,
                ch.radio,
                ch.url,
                ch.user_agent,
                ch.referrer,
                ord as i64,
                ch.archive
            ])?;
        }
    }
    let kept: HashSet<&str> = list.channels.iter().map(|ch| ch.key.as_str()).collect();
    let mut removed = 0;
    for (key, id) in &before {
        if !kept.contains(key.as_str()) {
            removed += tx.execute("DELETE FROM live_channels WHERE id=?1", [id])?;
        }
    }
    tx.execute(
        "UPDATE live_sources SET loaded_at=?2, tried_at=?2, error=NULL, guides=?3, left_out=?4 WHERE id=?1",
        params![
            source,
            now(),
            serde_json::to_string(&list.guides)?,
            json!({ "on_demand": list.on_demand, "refused": list.refused }).to_string()
        ],
    )?;
    if added > 0 {
        // New channels have no guide yet: it is read again at the next look.
        tx.execute("UPDATE live_sources SET guide_at=NULL WHERE id=?1", [source])?;
    }
    tx.commit()?;
    Ok((added, removed))
}

/// A playlist as the owner hands it over: the link a provider gave, which is read again every day, or the file
/// behind such a link, which stays as it is.
pub enum Given<'a> {
    Link(&'a str),
    File(&'a str),
}

/// Adds a playlist, reading it first: one that has no channels in it is not kept. Says what was found. Blocks on
/// the network when it is given as a link.
pub fn add_source(app: &App, name: Option<&str>, given: Given, guide_url: Option<&str>) -> Result<Value> {
    check_online(&app.cfg)?;
    let guide_url = guide_url.map(str::trim).filter(|g| !g.is_empty()).map(|g| clean_link(g, "the guide's link")).transpose()?;
    let (url, list) = match given {
        Given::Link(link) => {
            let url = clean_link(link, "the playlist's link")?;
            if app.db.get()?.query_row("SELECT EXISTS(SELECT 1 FROM live_sources WHERE url=?1)", [&url], |r| r.get::<_, bool>(0))? {
                return Err(AppError::bad("this playlist is here already"));
            }
            let list = fetch_playlist(&url)?;
            (url, list)
        }
        Given::File(text) => (String::new(), m3u::parse(text).map_err(|why| AppError::bad(why.explain_file()))?),
    };
    if list.channels.is_empty() {
        return Err(AppError::bad(match list.on_demand {
            0 => "the playlist has no channel with a web address",
            _ => "the playlist holds films and episodes but no channels",
        }));
    }
    let name = name.map(str::trim).filter(|n| !n.is_empty()).map(|n| n.chars().take(80).collect::<String>());
    // Named for where its link leads, unless the owner named it. A file says nothing of where it is from, and the
    // addresses inside it are nobody's to see.
    let name = name.or_else(|| host_of(&url).map(|(host, _)| host)).unwrap_or_else(|| "Television".into());
    let mut c = app.db.get()?;
    c.execute("INSERT INTO live_sources(name, url, guide_url, created_at) VALUES(?1, ?2, ?3, ?4)", params![name, url, guide_url, now()])?;
    let id = c.last_insert_rowid();
    store_playlist(&mut c, id, &list)?;
    tracing::info!("live television: a playlist of {} channels was added ({name})", list.channels.len());
    Ok(json!({ "id": id, "name": name, "channels": list.channels.len(), "on_demand": list.on_demand, "refused": list.refused,
               "guide": guide_url.is_some() || !list.guides.is_empty() }))
}

/// Reads a source's playlist again. One that was given as a file has nowhere to be read from, and stays as it is.
/// Blocks on the network.
pub fn load_playlist(app: &App, id: i64) -> Result<()> {
    check_online(&app.cfg)?;
    let src = source(&*app.db.get()?, id)?;
    if src.url.is_empty() {
        return Ok(());
    }
    match fetch_playlist(&src.url) {
        Ok(list) if list.channels.is_empty() => {
            // A playlist that suddenly lists nothing is taken for a fault at the provider, not for the end of every channel.
            let why = "the playlist came back without a channel; the channels read before are kept";
            app.db.get()?.execute("UPDATE live_sources SET tried_at=?2, error=?3 WHERE id=?1", params![id, now(), why])?;
            Err(AppError::unavailable(why))
        }
        Ok(list) => {
            let (added, removed) = store_playlist(&mut *app.db.get()?, id, &list)?;
            if added + removed > 0 {
                tracing::info!("live television: playlist {id} read again: {added} channels new, {removed} gone");
            }
            Ok(())
        }
        Err(e) => {
            app.db.get()?.execute("UPDATE live_sources SET tried_at=?2, error=?3 WHERE id=?1", params![id, now(), e.message()])?;
            Err(e)
        }
    }
}

/// A channel's name as guides and playlists are compared by it: its letters and digits, however it is spaced,
/// cased or accented. "Первый  канал" and "ПЕРВЫЙ КАНАЛ" are one name.
fn name_key(name: &str) -> String {
    search_key(&[Some(name)]).split(|c: char| !c.is_alphanumeric() && c != '+').collect()
}

/// The same without what only says how the picture is sent: how sharp it is ("HD", "4K", "orig"), how many frames a
/// second ("50"), and which town's copy of a channel shown at Moscow's own time it is ("+0 (Элиста)"). A guide lists
/// "Первый канал" once, for all of these. A channel shown hours later ("+2") is another channel, with another day.
fn loose_key(name: &str) -> String {
    // What stands in brackets names the town; it goes only together with a "+0".
    let folded = search_key(&[Some(name)]);
    let same_time = folded.split_whitespace().any(|word| word == "+0");
    let mut depth = 0;
    let plain: String = folded
        .chars()
        .filter(|c| {
            match c {
                '(' => depth += 1,
                ')' => depth = (depth - 1).max(0),
                _ => return !same_time || depth == 0,
            }
            !same_time
        })
        .collect();
    plain
        .split(|c: char| !c.is_alphanumeric() && c != '+')
        .filter(|word| !matches!(*word, "hd" | "fhd" | "uhd" | "sd" | "4k" | "hdr" | "hevc" | "h265" | "orig" | "50" | "+0" | ""))
        .collect()
}

/// How sure a match between a playlist's channel and a guide's is: by the id the playlist names, by the whole
/// name, or by the name without what only describes the picture. A surer match takes the place of a weaker one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum By {
    LooseName,
    Name,
    Id,
}

/// What one of a guide's channels has to show for itself, counted as its programmes go by.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Shown {
    programmes: usize,
    /// One of them is on at this moment.
    on_now: bool,
    /// How far ahead they reach.
    reach: i64,
}

/// Which of a guide's channels each of a playlist's channels is. A guide often lists a name more than once (a
/// channel and its copies for other towns, an entry left empty), so nothing is settled until the guide has gone by:
/// every channel of the guide that could be the one is noted, and at the end the one that has the most to show is
/// taken.
#[derive(Default)]
struct Matcher {
    /// The playlist's channels by the id they name for the guide (`tvg-id`), in lower case, and by their names.
    by_id: HashMap<String, Vec<i64>>,
    by_name: HashMap<String, Vec<i64>>,
    by_loose_name: HashMap<String, Vec<i64>>,
    /// For each of the playlist's channels, the guide's channels it could be, and how sure each match is.
    candidates: HashMap<i64, Vec<(String, By)>>,
    /// The guide's channels that are a candidate for something: their pictures, and what they have to show.
    icons: HashMap<String, String>,
    shown: HashMap<String, Shown>,
    at: i64,
}

impl Matcher {
    fn of(c: &Connection, source: i64, at: i64) -> Result<Matcher> {
        let mut m = Matcher { at, ..Default::default() };
        // A channel the owner has hidden is shown nowhere, so no guide is kept for it.
        let mut stmt = c.prepare("SELECT id, guide_id, guide_name, name FROM live_channels WHERE source_id=?1 AND hidden=0")?;
        let rows = stmt.query_map([source], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<String>>(2)?, r.get::<_, String>(3)?))
        })?;
        for row in rows {
            let (id, guide_id, guide_name, name) = row?;
            if let Some(guide_id) = guide_id {
                m.by_id.entry(guide_id.to_lowercase()).or_default().push(id);
            }
            for name in [guide_name.as_deref(), Some(name.as_str())].into_iter().flatten() {
                for (key, names) in [(name_key(name), &mut m.by_name), (loose_key(name), &mut m.by_loose_name)] {
                    let ids = names.entry(key).or_default();
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                }
            }
        }
        m.by_name.remove("");
        m.by_loose_name.remove("");
        Ok(m)
    }

    /// Notes one of the guide's channels as what some of the playlist's channels could be.
    fn offer(&mut self, ids: &[i64], guide: &str, by: By) {
        for id in ids {
            let list = self.candidates.entry(*id).or_default();
            match list.iter_mut().find(|(g, _)| g == guide) {
                Some(known) => known.1 = known.1.max(by),
                None => list.push((guide.to_string(), by)),
            }
        }
        if !ids.is_empty() {
            self.shown.entry(guide.to_string()).or_default();
        }
    }

    fn channel(&mut self, found: &xmltv::GuideChannel) {
        let mut offers: Vec<(Vec<i64>, By)> = Vec::new();
        offers.extend(self.by_id.get(&found.id.to_lowercase()).map(|ids| (ids.clone(), By::Id)));
        for name in &found.names {
            offers.extend(self.by_name.get(&name_key(name)).map(|ids| (ids.clone(), By::Name)));
            offers.extend(self.by_loose_name.get(&loose_key(name)).map(|ids| (ids.clone(), By::LooseName)));
        }
        for (ids, by) in offers {
            self.offer(&ids, &found.id, by);
        }
        if let (true, Some(icon)) = (self.shown.contains_key(&found.id), &found.icon) {
            self.icons.insert(found.id.clone(), icon.clone());
        }
    }

    /// Whether a programme is of a channel the playlist may have, and so is kept. A guide that lists no channels
    /// of its own, or lists them after their programmes, is matched by the ids the playlist names.
    fn wants(&mut self, p: &xmltv::Programme) -> bool {
        if !self.shown.contains_key(&p.channel) {
            let Some(ids) = self.by_id.get(&p.channel.to_lowercase()).cloned() else { return false };
            self.offer(&ids, &p.channel, By::Id);
        }
        let Some(shown) = self.shown.get_mut(&p.channel) else { return false };
        // One the guide gives no end is taken to last an hour, as it will be kept.
        let stop = if p.stop > p.start { p.stop } else { p.start + 3600 };
        shown.programmes += 1;
        shown.on_now |= p.start <= self.at && stop > self.at;
        shown.reach = shown.reach.max(stop);
        true
    }

    /// The guide's channel each of the playlist's channels is taken for, with its picture: of those it could be,
    /// one that is showing something now before one that is not, then the surest match, then the one whose guide
    /// reaches furthest into tomorrow, then the one with the most programmes. Where the one taken has no picture
    /// and another of them does, that picture serves.
    fn chosen(&self) -> HashMap<i64, (String, Option<String>)> {
        let mut out = HashMap::new();
        for (id, list) in &self.candidates {
            let worth = |(guide, by): &&(String, By)| {
                let shown = self.shown.get(guide).copied().unwrap_or_default();
                (shown.on_now, *by, shown.reach.min(self.at + 86_400), shown.programmes)
            };
            // Of equals, the one the guide listed first.
            let Some((guide, _)) = list.iter().rev().max_by_key(worth) else { continue };
            let icon = self.icons.get(guide).or_else(|| list.iter().find_map(|(other, _)| self.icons.get(other))).cloned();
            out.insert(*id, (guide.clone(), icon));
        }
        out
    }
}

/// Writes a batch of programmes down. One that is there already and says the same is left as it is: a guide read
/// again is mostly the guide read before, and nothing is rewritten for it.
fn put_programmes(c: &mut Connection, source: i64, batch: &mut Vec<xmltv::Programme>) -> Result<()> {
    let tx = c.transaction()?;
    {
        let mut put = tx.prepare(
            "INSERT INTO guide.programmes(source_id, channel, start, stop, title, subtitle, description, category, icon, search)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(source_id, channel, start) DO UPDATE SET
               stop=CASE WHEN excluded.stop>excluded.start THEN excluded.stop ELSE stop END,
               title=excluded.title, subtitle=excluded.subtitle, description=excluded.description, category=excluded.category, icon=excluded.icon,
               search=excluded.search
             WHERE (excluded.stop>excluded.start AND stop IS NOT excluded.stop) OR title IS NOT excluded.title OR subtitle IS NOT excluded.subtitle
                OR description IS NOT excluded.description OR category IS NOT excluded.category OR icon IS NOT excluded.icon
                OR search IS NOT excluded.search",
        )?;
        for p in batch.drain(..) {
            let words = search_key(&[Some(&p.title), p.subtitle.as_deref()]);
            put.execute(params![source, p.channel, p.start, p.stop, p.title, p.subtitle, p.description, p.category, p.icon, words])?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// Gives the room that deleted programmes left back to the disk, and folds what was written into the guide's file.
/// (The first answers with a row for every page it frees, so it is read to its end rather than run once.)
fn settle(c: &Connection) {
    if let Ok(mut st) = c.prepare("PRAGMA guide.incremental_vacuum") {
        if let Ok(mut rows) = st.query([]) {
            while let Ok(Some(_)) = rows.next() {}
        }
    }
    let _ = c.execute_batch("PRAGMA guide.wal_checkpoint(TRUNCATE);");
}

/// Reads one guide into a source's channels. Says how many of the playlist's channels it has, and how many
/// programmes of theirs were kept.
fn read_guide(app: &App, src: &Source, url: &str) -> Result<(usize, usize)> {
    let response = get(url, "the guide", Duration::from_secs(20 * 60))?;
    let input = xmltv::open(response.into_reader().take(GUIDE_BYTES)).map_err(AppError::unavailable)?;
    let at = now();
    let mut matcher = Matcher::of(&*app.db.get()?, src.id, at)?;
    let (from, until) = (at - KEEP_BEHIND - 86_400, at + KEEP_AHEAD);
    let mut batch: Vec<xmltv::Programme> = Vec::with_capacity(4096);
    // Every programme this reading kept, by its channel and its start: what an earlier reading had and this one
    // lacks is known by it at the end. The guide's ids of its channels are counted off, to keep this small.
    let mut numbers: HashMap<String, u32> = HashMap::new();
    let mut kept: HashSet<(u32, i64)> = HashSet::new();
    let mut failed: Option<AppError> = None;
    let read = xmltv::read(input, |item| {
        match item {
            xmltv::Item::Channel(found) => matcher.channel(&found),
            xmltv::Item::Programme(p) => {
                // A programme without an end is kept by its start; the end is filled in once the next one is known.
                if p.start < until && p.stop.max(p.start) > from && matcher.wants(&p) {
                    let next = numbers.len() as u32;
                    kept.insert((*numbers.entry(p.channel.clone()).or_insert(next), p.start));
                    batch.push(p);
                }
            }
        }
        if batch.len() >= 4000 {
            // Written in pieces as it arrives: a guide takes minutes to come in, and nothing else waits for it meanwhile.
            if let Err(e) = app.db.get().map_err(AppError::from).and_then(|mut c| put_programmes(&mut c, src.id, &mut batch)) {
                failed = Some(e);
                return false;
            }
        }
        true
    });
    if let Some(e) = failed {
        return Err(e);
    }
    let read = read.map_err(AppError::unavailable)?;
    let mut c = app.db.get()?;
    put_programmes(&mut c, src.id, &mut batch)?;
    if read.programmes == 0 {
        return Err(AppError::unavailable("the guide lists no programmes"));
    }
    let chosen = matcher.chosen();
    let taken: HashSet<&str> = chosen.values().map(|(guide, _)| guide.as_str()).collect();
    // What is there now and should not be: programmes of the guide's channels that were not taken in the end (they
    // were kept for every channel that could have been one of the playlist's), and, when the whole guide was read,
    // programmes an earlier reading had that this one lacks, which are no longer on.
    let gone: Vec<(String, i64)> = {
        let mut stmt = c.prepare("SELECT channel, start FROM guide.programmes WHERE source_id=?1")?;
        let rows = stmt.query_map([src.id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        let mut gone = Vec::new();
        for row in rows {
            let (channel, start) = row?;
            let read_now = numbers.get(&channel).is_some_and(|n| kept.contains(&(*n, start)));
            if !taken.contains(channel.as_str()) || (!read.cut_short && !read_now) {
                gone.push((channel, start));
            }
        }
        gone
    };
    let tx = c.transaction()?;
    {
        let mut drop = tx.prepare("DELETE FROM guide.programmes WHERE source_id=?1 AND channel=?2 AND start=?3")?;
        for (channel, start) in &gone {
            drop.execute(params![src.id, channel, start])?;
        }
        let mut set = tx.prepare(
            "UPDATE live_channels SET guide_channel=?2, guide_logo=?3 WHERE id=?1 AND (guide_channel IS NOT ?2 OR guide_logo IS NOT ?3)",
        )?;
        for (id, (guide_channel, icon)) in &chosen {
            set.execute(params![id, guide_channel, icon])?;
        }
    }
    if !read.cut_short {
        // A channel the guide had and has no longer.
        let ids: Vec<i64> = {
            let mut stmt = tx.prepare("SELECT id FROM live_channels WHERE source_id=?1 AND guide_channel IS NOT NULL")?;
            let rows = stmt.query_map([src.id], |r| r.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for id in ids.iter().filter(|id| !chosen.contains_key(id)) {
            tx.execute("UPDATE live_channels SET guide_channel=NULL, guide_logo=NULL WHERE id=?1", [id])?;
        }
    }
    // A programme the guide gave no end lasts until the next one on its channel starts, or an hour.
    tx.execute(
        "UPDATE guide.programmes AS p SET stop=COALESCE((SELECT MIN(n.start) FROM guide.programmes n
             WHERE n.source_id=p.source_id AND n.channel=p.channel AND n.start>p.start), p.start+3600)
         WHERE p.source_id=?1 AND p.stop<=p.start",
        [src.id],
    )?;
    tx.execute("DELETE FROM guide.programmes WHERE source_id=?1 AND stop<?2", params![src.id, at - KEEP_BEHIND])?;
    tx.commit()?;
    // What this reading wrote and deleted is settled into the guide's file, and the room it no longer needs goes
    // back to the disk. Neither matters to what the guide says: when something else is reading, it waits for next time.
    settle(&c);
    Ok((chosen.len(), kept.len()))
}

/// Reads a source's guide: the one given by hand, else the ones its playlist names, in their order, until one of
/// them reads. Blocks on the network, for minutes when the guide is large.
pub fn load_guide(app: &App, id: i64) -> Result<()> {
    check_online(&app.cfg)?;
    let src = source(&*app.db.get()?, id)?;
    let by_hand = src.guide_url.is_some();
    let links: Vec<String> = src.guide_url.clone().into_iter().chain(src.guides.iter().filter(|_| !by_hand).cloned()).collect();
    let mut last: Option<AppError> = None;
    for link in &links {
        // A guide the playlist names is an address from the playlist, and held to the same rule as its channels.
        if !by_hand && !may_fetch(&src.url, link) {
            last = Some(AppError::unavailable(
                "the playlist names a guide on the home network, which only a playlist read from the home network may do",
            ));
            continue;
        }
        match read_guide(app, &src, link) {
            Ok((channels, programmes)) => {
                app.db
                    .get()?
                    .execute("UPDATE live_sources SET guide_at=?2, guide_tried_at=?2, guide_error=NULL WHERE id=?1", params![id, now()])?;
                tracing::info!("live television: the guide of playlist {id} was read: {programmes} programmes for {channels} channels");
                app.live.guide_read.notify_one();
                return Ok(());
            }
            Err(e) => last = Some(e),
        }
    }
    let c = app.db.get()?;
    match last {
        Some(e) => {
            c.execute("UPDATE live_sources SET guide_tried_at=?2, guide_error=?3 WHERE id=?1", params![id, now(), e.message()])?;
            Err(e)
        }
        // No guide to read is no fault: the channels simply have no programmes listed.
        None => {
            c.execute("UPDATE live_sources SET guide_at=?2, guide_tried_at=?2, guide_error=NULL WHERE id=?1", params![id, now()])?;
            Ok(())
        }
    }
}

/// Reads a source's playlist (when `playlist`) and then its guide, in the background. Nothing happens when that
/// source is being read already.
pub fn refresh(app: &Arc<App>, id: i64, playlist: bool) {
    let Some(mut busy) = app.live.begin(id, if playlist { "playlist" } else { "guide" }) else { return };
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        if playlist {
            if let Err(e) = load_playlist(&app, id) {
                tracing::warn!("live television: playlist {id} could not be read: {}", e.message());
            }
            // The mark says what is being read now.
            drop(busy);
            let Some(again) = app.live.begin(id, "guide") else { return };
            busy = again;
        }
        if let Err(e) = load_guide(&app, id) {
            tracing::warn!("live television: the guide of playlist {id} could not be read: {}", e.message());
        }
        drop(busy);
    });
}

/// The sources whose playlist (`true`) or guide (`false`) is due to be read again.
fn due(c: &Connection, at: i64) -> Result<Vec<(i64, bool)>> {
    let mut stmt = c.prepare(
        "SELECT id,
                url<>'' AND COALESCE(loaded_at, 0) < ?1 - ?2 AND COALESCE(tried_at, 0) < ?1 - ?4,
                COALESCE(guide_at, 0) < ?1 - ?3 AND COALESCE(guide_tried_at, 0) < ?1 - ?4
         FROM live_sources ORDER BY id",
    )?;
    let rows = stmt.query_map(params![at, PLAYLIST_EVERY, GUIDE_EVERY, RETRY_AFTER], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?, r.get::<_, bool>(2)?))
    })?;
    let mut out = Vec::new();
    for row in rows {
        match row? {
            (id, true, _) => out.push((id, true)),
            (id, false, true) => out.push((id, false)),
            _ => {}
        }
    }
    Ok(out)
}

/// Keeps every playlist and guide up to date for as long as the server runs. With no playlist added, and on an
/// offline server, it does nothing at all.
pub async fn keep_fresh(app: Arc<App>) {
    if app.cfg.offline {
        return;
    }
    let mut wait = Duration::from_secs(20);
    loop {
        tokio::time::sleep(wait).await;
        wait = Duration::from_secs(5 * 60);
        let found = crate::api::blocking(|| app.db.get().map_err(AppError::from).and_then(|c| due(&c, now())));
        for (id, playlist) in found.unwrap_or_default() {
            refresh(&app, id, playlist);
        }
    }
}

/// The host of a link, which is all of it that is ever shown.
fn shown(url: &str) -> String {
    host_of(url).map(|(host, _)| host).unwrap_or_default()
}

/// The playlists as an admin is told of them. Their links are never part of it: only where they lead.
pub fn sources_json(app: &App) -> Result<Value> {
    let c = app.db.get()?;
    let mut stmt = c.prepare(
        "SELECT s.id, s.name, s.url, s.guide_url, s.guides, s.loaded_at, s.error, s.left_out, s.guide_at, s.guide_error,
                (SELECT COUNT(*) FROM live_channels c WHERE c.source_id=s.id),
                (SELECT COUNT(*) FROM live_channels c WHERE c.source_id=s.id AND c.guide_channel IS NOT NULL),
                (SELECT COUNT(*) FROM live_channels c WHERE c.source_id=s.id AND c.hidden=1)
         FROM live_sources s ORDER BY s.id",
    )?;
    let rows = stmt.query_map([], |r| {
        let (id, url): (i64, String) = (r.get(0)?, r.get(2)?);
        let guide_url: Option<String> = r.get(3)?;
        let guides: Vec<String> = serde_json::from_str(&r.get::<_, String>(4)?).unwrap_or_default();
        let left_out: Value = serde_json::from_str(&r.get::<_, String>(7)?).unwrap_or_default();
        Ok(json!({
            "id": id,
            "name": r.get::<_, String>(1)?,
            // Where the playlist is read from; nothing for one that was given as a file.
            "host": Some(shown(&url)).filter(|host| !host.is_empty()),
            // Where the guide comes from: given by hand, named by the playlist, or nowhere.
            "guide_host": guide_url.as_deref().or(guides.first().map(String::as_str)).map(shown),
            "guide_by_hand": guide_url.is_some(),
            "loaded_at": r.get::<_, Option<i64>>(5)?,
            "error": r.get::<_, Option<String>>(6)?,
            "on_demand": left_out["on_demand"].as_u64().unwrap_or(0),
            "refused": left_out["refused"].as_u64().unwrap_or(0),
            "guide_at": r.get::<_, Option<i64>>(8)?,
            "guide_error": r.get::<_, Option<String>>(9)?,
            "channels": r.get::<_, i64>(10)?,
            "with_guide": r.get::<_, i64>(11)?,
            "hidden": r.get::<_, i64>(12)?,
            "reading": app.live.reading(id),
        }))
    })?;
    Ok(Value::Array(rows.collect::<rusqlite::Result<_>>()?))
}

/// Changes a source: its name, its link (read again at once by whoever calls), or the guide given by hand
/// (`Some("")` takes it away).
pub fn update_source(app: &App, id: i64, name: Option<&str>, url: Option<&str>, guide_url: Option<&str>) -> Result<()> {
    let c = app.db.get()?;
    source(&c, id)?;
    if let Some(name) = name.map(str::trim).filter(|n| !n.is_empty()) {
        c.execute("UPDATE live_sources SET name=?2 WHERE id=?1", params![id, name.chars().take(80).collect::<String>()])?;
    }
    if let Some(url) = url.map(str::trim).filter(|u| !u.is_empty()) {
        check_online(&app.cfg)?;
        c.execute(
            "UPDATE live_sources SET url=?2, loaded_at=NULL, tried_at=NULL WHERE id=?1",
            params![id, clean_link(url, "the playlist's link")?],
        )?;
    }
    if let Some(guide) = guide_url.map(str::trim) {
        let guide = if guide.is_empty() { None } else { Some(clean_link(guide, "the guide's link")?) };
        c.execute("UPDATE live_sources SET guide_url=?2, guide_at=NULL, guide_tried_at=NULL WHERE id=?1", params![id, guide])?;
    }
    Ok(())
}

/// Takes a playlist away, with its channels and their guide. Recordings made from it stay.
pub fn remove_source(app: &App, id: i64) -> Result<()> {
    let c = app.db.get()?;
    if c.execute("DELETE FROM live_sources WHERE id=?1", [id])? == 0 {
        return Err(AppError::not_found("no such playlist"));
    }
    // The guide is kept in a file of its own, where the database's own tidying does not reach.
    c.execute("DELETE FROM guide.programmes WHERE source_id=?1", [id])?;
    Ok(())
}

// ───────────────────────────── channels and their guide ─────────────────────────────

/// A channel, with what it takes to fetch it. Never sent to a client as it is.
#[derive(Debug, Clone)]
pub struct Channel {
    pub id: i64,
    pub source_id: i64,
    pub name: String,
    pub url: String,
    pub user_agent: Option<String>,
    pub referrer: Option<String>,
    /// Seconds the guide's times are off by for this channel.
    pub shift: i64,
    pub guide_channel: Option<String>,
    /// What its stream was found to be made of, the last time it was looked at.
    pub probe: Option<Probe>,
    /// The link of the playlist it came in.
    pub source_url: String,
}

pub fn channel(c: &Connection, id: i64) -> Result<Channel> {
    c.query_row(
        "SELECT c.id, c.source_id, c.name, c.url, c.user_agent, c.referrer, c.shift, c.guide_channel, c.probe, s.url
         FROM live_channels c JOIN live_sources s ON s.id=c.source_id WHERE c.id=?1",
        [id],
        |r| {
            Ok(Channel {
                id: r.get(0)?,
                source_id: r.get(1)?,
                name: r.get(2)?,
                url: r.get(3)?,
                user_agent: r.get(4)?,
                referrer: r.get(5)?,
                shift: r.get::<_, i64>(6)? * 60,
                guide_channel: r.get(7)?,
                probe: r.get::<_, Option<String>>(8)?.and_then(|p| serde_json::from_str(&p).ok()),
                source_url: r.get(9)?,
            })
        },
    )
    .optional()?
    .ok_or_else(|| AppError::not_found("no such channel"))
}

/// Writes down what a channel's stream was found to be made of.
pub fn remember_probe(db: &Db, channel: i64, probe: &Probe) {
    if let (Ok(c), Ok(text)) = (db.get(), serde_json::to_string(probe)) {
        let _ = c.execute("UPDATE live_channels SET probe=?2 WHERE id=?1", params![channel, text]);
    }
}

/// How live television stands, for every visitor: whether there is any, how the channels are grouped, and where
/// recordings are kept.
pub fn summary(app: &App) -> Result<Value> {
    let c = app.db.get()?;
    let count = |sql: &str| -> i64 { c.query_row(sql, [], |r| r.get(0)).unwrap_or(0) };
    let mut stmt = c.prepare("SELECT grp, COUNT(*) FROM live_channels WHERE hidden=0 GROUP BY grp ORDER BY MIN(source_id), MIN(ord)")?;
    let groups: Vec<Value> = stmt
        .query_map([], |r| Ok(json!({ "name": r.get::<_, Option<String>>(0)?, "count": r.get::<_, i64>(1)? })))?
        .collect::<rusqlite::Result<_>>()?;
    let series = series::counts(&c);
    Ok(json!({
        "enabled": !app.cfg.offline,
        "sources": count("SELECT COUNT(*) FROM live_sources"),
        "channels": count("SELECT COUNT(*) FROM live_channels WHERE hidden=0"),
        "favorites": count("SELECT COUNT(*) FROM live_channels WHERE hidden=0 AND favorite=1"),
        "with_guide": count("SELECT COUNT(*) FROM live_channels WHERE hidden=0 AND guide_channel IS NOT NULL"),
        "groups": groups,
        "recordings_library": dvr::library_id(&app.db, &c),
        "recording": count("SELECT COUNT(*) FROM live_recordings WHERE state IN ('recording', 'saving')"),
        "scheduled": count("SELECT COUNT(*) FROM live_recordings WHERE state='scheduled'"),
        "series": series.0,
        "series_missing": series.1,
    }))
}

/// Which channels to list.
#[derive(Debug, Default, Clone)]
pub struct Filter {
    pub group: Option<String>,
    /// Channels the playlist puts in no group.
    pub ungrouped: bool,
    pub favorites: bool,
    pub q: Option<String>,
    pub ids: Vec<i64>,
    /// Hidden channels too, for whoever manages them.
    pub hidden: bool,
    /// Only the hidden ones, to choose which to show again.
    pub only_hidden: bool,
    pub offset: i64,
    pub limit: i64,
}

fn programme_json(start: i64, stop: i64, r: &rusqlite::Row, shift: i64, recording: Option<&(i64, String)>) -> rusqlite::Result<Value> {
    Ok(json!({
        "start": start + shift,
        "stop": stop + shift,
        "title": r.get::<_, String>(2)?,
        "subtitle": r.get::<_, Option<String>>(3)?,
        "description": r.get::<_, Option<String>>(4)?,
        "category": r.get::<_, Option<String>>(5)?,
        "recording": recording.map(|(id, state)| json!({ "id": id, "state": state })),
    }))
}

/// The recordings asked of some channels that are not done with, or done: by channel and by when they start.
fn recordings_of(c: &Connection, channels: &[i64]) -> Result<HashMap<(i64, i64), (i64, String)>> {
    if channels.is_empty() {
        return Ok(HashMap::new());
    }
    let mut stmt = c.prepare(&format!(
        "SELECT channel_id, start, id, state FROM live_recordings WHERE state<>'failed' AND channel_id IN ({}) ORDER BY id",
        crate::db::placeholders(channels.len())
    ))?;
    let rows = stmt.query_map(rusqlite::params_from_iter(channels.iter()), |r| Ok(((r.get(0)?, r.get(1)?), (r.get(2)?, r.get(3)?))))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Channels as a client lists them: each with its logo's address, and what it shows now and next. Never with the
/// address it is fetched from.
pub fn channels(c: &Connection, f: &Filter, at: i64) -> Result<Value> {
    let mut conditions: Vec<String> = Vec::new();
    let mut values: Vec<rusqlite::types::Value> = Vec::new();
    if f.only_hidden {
        conditions.push("c.hidden=1".into());
    } else if !f.hidden {
        conditions.push("c.hidden=0".into());
    }
    if f.favorites {
        conditions.push("c.favorite=1".into());
    }
    if f.ungrouped {
        conditions.push("c.grp IS NULL".into());
    } else if let Some(group) = f.group.as_deref().filter(|g| !g.is_empty()) {
        conditions.push("c.grp=?".into());
        values.push(group.to_string().into());
    }
    if let Some(q) = f.q.as_deref().map(|q| search_key(&[Some(q)])).filter(|q| !q.trim().is_empty()) {
        conditions.push("c.search LIKE ? ESCAPE '\\'".into());
        values.push(format!("%{}%", q.trim().replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")).into());
    }
    if !f.ids.is_empty() {
        conditions.push(format!("c.id IN ({})", crate::db::placeholders(f.ids.len())));
        values.extend(f.ids.iter().map(|id| rusqlite::types::Value::from(*id)));
    }
    let filter = if conditions.is_empty() { String::new() } else { format!("WHERE {}", conditions.join(" AND ")) };
    let total: i64 =
        c.query_row(&format!("SELECT COUNT(*) FROM live_channels c {filter}"), rusqlite::params_from_iter(values.iter()), |r| r.get(0))?;
    let mut stmt = c.prepare(&format!(
        "SELECT c.id, c.name, c.number, c.grp, c.logo IS NOT NULL OR c.guide_logo IS NOT NULL, c.favorite, c.hidden, c.radio,
                c.guide_channel, c.shift, c.source_id
         FROM live_channels c {filter} ORDER BY c.source_id, c.ord LIMIT {} OFFSET {}",
        f.limit.clamp(1, 500),
        f.offset.max(0)
    ))?;
    struct Row {
        id: i64,
        told: Value,
        guide: Option<String>,
        shift: i64,
        source: i64,
    }
    let rows: Vec<Row> = stmt
        .query_map(rusqlite::params_from_iter(values.iter()), |r| {
            let id: i64 = r.get(0)?;
            let guide: Option<String> = r.get(8)?;
            Ok(Row {
                id,
                told: json!({
                    "id": id,
                    "name": r.get::<_, String>(1)?,
                    "number": r.get::<_, Option<i64>>(2)?,
                    "group": r.get::<_, Option<String>>(3)?,
                    "logo": r.get::<_, bool>(4)?.then(|| format!("/api/v1/live/channels/{id}/logo")),
                    "favorite": r.get::<_, bool>(5)?,
                    "hidden": r.get::<_, bool>(6)?,
                    "radio": r.get::<_, bool>(7)?,
                    "guide": guide.is_some(),
                    "now": Value::Null,
                    "next": Value::Null,
                }),
                guide,
                shift: r.get::<_, i64>(9)? * 60,
                source: r.get(10)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let asked = recordings_of(c, &rows.iter().map(|r| r.id).collect::<Vec<_>>())?;
    let mut on = c.prepare(
        "SELECT start, stop, title, subtitle, description, category FROM guide.programmes
         WHERE source_id=?1 AND channel=?2 AND stop>?3 ORDER BY start LIMIT 2",
    )?;
    let mut out = Vec::with_capacity(rows.len());
    for mut row in rows {
        if let Some(guide) = &row.guide {
            // The guide's clock for this channel: its own times are off by the channel's shift.
            let there = at - row.shift;
            let mut found = on.query(params![row.source, guide, there])?;
            let mut slot = "now";
            while let Some(r) = found.next()? {
                let (start, stop): (i64, i64) = (r.get(0)?, r.get(1)?);
                if slot == "now" && start > there {
                    // Nothing is listed for this moment: what comes is what is next.
                    slot = "next";
                }
                row.told[slot] = programme_json(start, stop, r, row.shift, asked.get(&(row.id, start + row.shift)))?;
                if slot == "next" {
                    break;
                }
                slot = "next";
            }
        }
        out.push(row.told);
    }
    Ok(json!({ "channels": out, "total": total, "at": at }))
}

/// The most programmes a search of the guide answers with.
const MOST_FOUND: i64 = 300;

/// Programmes whose title or subtitle has the words searched for (in that order, any case, `ё` as `е`), from what
/// is on at `at` onwards, soonest first, on every channel that is listed; each with its channel.
pub fn find_programmes(c: &Connection, words: &str, at: i64, limit: i64) -> Result<Value> {
    let folded = search_key(&[Some(words)]);
    let words: Vec<&str> = folded.split_whitespace().take(8).collect();
    if words.is_empty() {
        return Ok(json!({ "programmes": [], "more": false, "at": at }));
    }
    let escape = |w: &str| w.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
    let pattern = format!("%{}%", words.iter().map(|w| escape(w)).collect::<Vec<_>>().join("%"));
    let limit = limit.clamp(1, MOST_FOUND);
    // A channel's shift is in minutes; the guide's times are by its own clock.
    let mut stmt = c.prepare(
        "SELECT p.start, p.stop, p.title, p.subtitle, p.description, p.category, c.id, c.shift * 60
         FROM live_channels c JOIN guide.programmes p ON p.source_id=c.source_id AND p.channel=c.guide_channel
         WHERE c.hidden=0 AND c.guide_channel IS NOT NULL AND p.stop + c.shift * 60 > ?1
           AND COALESCE(p.search, kt_fold(p.title || ' ' || COALESCE(p.subtitle, ''))) LIKE ?2 ESCAPE '\\'
         ORDER BY p.start + c.shift * 60, c.source_id, c.ord LIMIT ?3",
    )?;
    let found: Vec<(i64, i64, Value)> = stmt
        .query_map(params![at, pattern, limit + 1], |r| {
            let (start, stop, channel, shift): (i64, i64, i64, i64) = (r.get(0)?, r.get(1)?, r.get(6)?, r.get(7)?);
            Ok((channel, start + shift, programme_json(start, stop, r, shift, None)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let more = found.len() as i64 > limit;
    let found = &found[..found.len().min(limit as usize)];
    let mut ids: Vec<i64> = found.iter().map(|(id, _, _)| *id).collect();
    ids.sort_unstable();
    ids.dedup();
    let asked = recordings_of(c, &ids)?;
    let mut told: HashMap<i64, Value> = HashMap::new();
    for chunk in ids.chunks(500) {
        let listed = channels(c, &Filter { ids: chunk.to_vec(), limit: 500, ..Default::default() }, at)?;
        for ch in listed["channels"].as_array().into_iter().flatten() {
            let mut ch = ch.clone();
            // What it shows now is not what was searched for.
            if let Some(o) = ch.as_object_mut() {
                o.remove("now");
                o.remove("next");
            }
            told.insert(ch["id"].as_i64().unwrap_or(0), ch);
        }
    }
    let programmes: Vec<Value> = found
        .iter()
        .filter_map(|(id, start, p)| {
            let mut p = p.clone();
            p["recording"] = asked.get(&(*id, *start)).map_or(Value::Null, |(rid, state)| json!({ "id": rid, "state": state }));
            p["channel"] = told.get(id)?.clone();
            Some(p)
        })
        .collect();
    Ok(json!({ "programmes": programmes, "more": more, "at": at }))
}

/// One channel as a client is told of it.
pub fn channel_json(c: &Connection, id: i64, at: i64) -> Result<Value> {
    let found = channels(c, &Filter { ids: vec![id], hidden: true, limit: 1, ..Default::default() }, at)?;
    found["channels"].as_array().and_then(|list| list.first().cloned()).ok_or_else(|| AppError::not_found("no such channel"))
}

/// What a channel shows between two moments, in order, with which of it is to be recorded or was; and how far the
/// guide reaches for it either way (`first`, `last`), for a client to know which days there are.
pub fn guide(c: &Connection, id: i64, from: i64, to: i64, at: i64) -> Result<Value> {
    let ch = channel(c, id)?;
    let told = channel_json(c, id, at)?;
    let Some(guide) = &ch.guide_channel else {
        return Ok(json!({ "channel": told, "programmes": [], "first": null, "last": null, "at": at }));
    };
    let asked = recordings_of(c, &[id])?;
    let mut stmt = c.prepare(
        "SELECT start, stop, title, subtitle, description, category FROM guide.programmes
         WHERE source_id=?1 AND channel=?2 AND stop>?3 AND start<?4 ORDER BY start LIMIT 2000",
    )?;
    let programmes: Vec<Value> = stmt
        .query_map(params![ch.source_id, guide, from - ch.shift, to - ch.shift], |r| {
            let (start, stop): (i64, i64) = (r.get(0)?, r.get(1)?);
            programme_json(start, stop, r, ch.shift, asked.get(&(id, start + ch.shift)))
        })?
        .collect::<rusqlite::Result<_>>()?;
    // The airings a rule records every week say so.
    let rules = series::of_channel(c, id)?;
    let programmes: Vec<Value> = programmes
        .into_iter()
        .map(|mut p| {
            let title = p["title"].as_str().unwrap_or_default().to_string();
            let found = series::rule_for(&rules, &title, p["subtitle"].as_str(), p["start"].as_i64().unwrap_or(0));
            p["series"] = json!(found);
            p
        })
        .collect();
    let (first, last): (Option<i64>, Option<i64>) = c.query_row(
        "SELECT MIN(start), MAX(stop) FROM guide.programmes WHERE source_id=?1 AND channel=?2",
        params![ch.source_id, guide],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok(
        json!({ "channel": told, "programmes": programmes, "first": first.map(|t| t + ch.shift), "last": last.map(|t| t + ch.shift), "at": at }),
    )
}

/// A programme of a channel, by the moment it starts as a client was told it.
pub struct Listed {
    pub start: i64,
    pub stop: i64,
    pub title: String,
    pub subtitle: Option<String>,
    pub description: Option<String>,
    pub category: Option<String>,
}

pub fn programme(c: &Connection, ch: &Channel, start: i64) -> Result<Option<Listed>> {
    let Some(guide) = &ch.guide_channel else { return Ok(None) };
    Ok(c.query_row(
        "SELECT start, stop, title, subtitle, description, category FROM guide.programmes WHERE source_id=?1 AND channel=?2 AND start=?3",
        params![ch.source_id, guide, start - ch.shift],
        |r| {
            Ok(Listed {
                start: r.get::<_, i64>(0)? + ch.shift,
                stop: r.get::<_, i64>(1)? + ch.shift,
                title: r.get(2)?,
                subtitle: r.get(3)?,
                description: r.get(4)?,
                category: r.get(5)?,
            })
        },
    )
    .optional()?)
}

/// What a channel shows at a moment, if the guide says.
pub fn programme_at(c: &Connection, ch: &Channel, at: i64) -> Result<Option<Listed>> {
    let Some(guide) = &ch.guide_channel else { return Ok(None) };
    let start: Option<i64> = c
        .query_row(
            "SELECT start FROM guide.programmes WHERE source_id=?1 AND channel=?2 AND start<=?3 AND stop>?3 ORDER BY start DESC LIMIT 1",
            params![ch.source_id, guide, at - ch.shift],
            |r| r.get(0),
        )
        .optional()?;
    match start {
        Some(start) => programme(c, ch, start + ch.shift),
        None => Ok(None),
    }
}

// ───────────────────────────── logos ─────────────────────────────

/// Decodes a picture that came from somewhere a playlist named and writes it as a PNG of a logo's size. Whatever
/// is not a picture this server reads itself is not kept: nothing a stranger sent is handed to another program.
fn keep_logo(bytes: &[u8], to: &std::path::Path) -> anyhow::Result<()> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    (limits.max_image_width, limits.max_image_height, limits.max_alloc) = (Some(4096), Some(4096), Some(96 * 1024 * 1024));
    reader.limits(limits);
    let mut picture = reader.decode()?;
    if picture.width() > LOGO_WIDTH {
        let height = ((picture.height() as u64 * LOGO_WIDTH as u64) / picture.width().max(1) as u64).max(1) as u32;
        picture = picture.thumbnail_exact(LOGO_WIDTH, height);
    }
    let tmp = to.with_extension(format!("tmp{}", crate::util::random_hex(4)));
    picture.write_to(&mut std::io::BufWriter::new(std::fs::File::create(&tmp)?), image::ImageFormat::Png)?;
    std::fs::rename(&tmp, to)?;
    Ok(())
}

/// A channel's logo as a file on this server: the picture its playlist names, else the guide's. It is fetched the
/// first time it is asked for and kept from then on. `None` where the channel has none, or it cannot be had.
pub async fn logo(app: &Arc<App>, id: i64) -> Result<Option<PathBuf>> {
    let found = crate::api::blocking(|| -> Result<Option<(String, String)>> {
        let c = app.db.get()?;
        Ok(c.query_row(
            "SELECT COALESCE(c.logo, c.guide_logo), s.url FROM live_channels c JOIN live_sources s ON s.id=c.source_id WHERE c.id=?1",
            [id],
            |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?
        .and_then(|(logo, source)| logo.map(|logo| (logo, source))))
    })?;
    let Some((url, source)) = found else { return Ok(None) };
    let key = sha256_hex(url.as_bytes())[..32].to_string();
    let path = app.cfg.cache_dir().join("live").join("logos").join(format!("{key}.png"));
    if tokio::fs::try_exists(&path).await.unwrap_or(false) {
        return Ok(Some(path));
    }
    if app.cfg.offline || app.live.no_logo.lock().unwrap().get(&key).is_some_and(|until| *until > now()) {
        return Ok(None);
    }
    let _slot = app.live.logo_slots.acquire().await;
    // Another request may have fetched it while this one waited its turn.
    if tokio::fs::try_exists(&path).await.unwrap_or(false) {
        return Ok(Some(path));
    }
    let to = path.clone();
    let fetched = tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        if !may_fetch(&source, &url) {
            anyhow::bail!("on the home network");
        }
        let response = get(&url, "the logo", Duration::from_secs(20)).map_err(|e| anyhow::anyhow!(e.message()))?;
        let bytes = read_capped(response.into_reader(), LOGO_BYTES, "the logo").map_err(|e| anyhow::anyhow!(e.message()))?;
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        keep_logo(&bytes, &to)
    })
    .await?;
    match fetched {
        Ok(()) => Ok(Some(path)),
        Err(e) => {
            tracing::debug!("live television: no logo for channel {id}: {e:#}");
            let mut none = app.live.no_logo.lock().unwrap();
            let at = now();
            none.retain(|_, until| *until > at);
            none.insert(key, at + NO_LOGO_FOR);
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> (tempfile::TempDir, Arc<Db>) {
        let tmp = tempfile::tempdir().unwrap();
        let db = Db::open(&tmp.path().join("kinoteka.db")).unwrap();
        (tmp, db)
    }

    #[test]
    fn hosts_are_read_from_addresses() {
        assert_eq!(host_of("http://TV.example/key/1.m3u8"), Some(("tv.example".into(), 80)));
        assert_eq!(host_of("https://tv.example:8443/a?b=c"), Some(("tv.example".into(), 8443)));
        assert_eq!(host_of("https://user:secret@tv.example/list"), Some(("tv.example".into(), 443)));
        assert_eq!(host_of("http://[fd00::1]:8080/x"), Some(("fd00::1".into(), 8080)));
        assert_eq!(host_of("http://[2001:db8::1]/x"), Some(("2001:db8::1".into(), 80)));
        assert_eq!(host_of("http://192.168.2.10:5004/auto/v1"), Some(("192.168.2.10".into(), 5004)));
        for bad in ["tv.example/list", "ftp://tv.example/list", "http:///list", "", "http://"] {
            assert_eq!(host_of(bad), None, "{bad}");
        }
        assert_eq!(shown("https://tv.example:8443/secret-key/list.m3u"), "tv.example");
    }

    #[test]
    fn a_playlist_from_outside_does_not_name_places_at_home() {
        // Names resolve as the test says, so nothing here asks a real name server.
        let resolve = |host: &str, _port: u16| -> Vec<IpAddr> {
            match host {
                "tv.example" => vec!["203.0.113.5".parse().unwrap()],
                "cdn.example" => vec!["198.51.100.9".parse().unwrap(), "2001:db8::9".parse().unwrap()],
                "sly.example" => vec!["203.0.113.6".parse().unwrap(), "192.168.2.1".parse().unwrap()],
                "tuner.lan" => vec!["192.168.2.40".parse().unwrap()],
                other => other.parse().map(|ip| vec![ip]).unwrap_or_default(),
            }
        };
        let may = |source: &str, target: &str| may_fetch_with(source, target, &resolve);
        let outside = "http://tv.example/key/list.m3u";
        assert!(may(outside, "http://tv.example/key/1.m3u8") && may(outside, "https://cdn.example/logos/1.png"));
        for inside in [
            "http://127.0.0.1:8321/api/v1/settings",
            "http://localhost.sly.example/",
            "http://192.168.2.1/admin",
            "http://10.0.0.5/x",
            "http://172.20.1.1/x",
            "http://169.254.169.254/latest/meta-data",
            "http://100.100.1.1/x",
            "http://0.0.0.0/x",
            "http://[::1]/x",
            "http://[fd12:3456::1]/x",
            "http://[fe80::1]/x",
            "http://[::ffff:192.168.2.1]/x",
            "http://tuner.lan/lineup.m3u",
            // One address of several at home is enough to refuse.
            "http://sly.example/x",
        ] {
            let refused = inside != "http://localhost.sly.example/";
            assert_eq!(may(outside, inside), !refused, "{inside}");
        }
        // A playlist that is itself kept at home names what it likes, at home and outside.
        let at_home = "http://tuner.lan/lineup.m3u";
        assert!(
            may(at_home, "http://192.168.2.40:5004/auto/v2.1") && may(at_home, "http://127.0.0.1:9981/stream") && may(at_home, outside)
        );
        // What is no web address is never fetched.
        assert!(!may(outside, "file:///etc/passwd") && !may(at_home, "udp://239.0.0.1:1234") && !may(outside, ""));
    }

    #[test]
    fn what_went_wrong_is_told_without_the_addresses() {
        assert_eq!(
            without_addresses("Error opening input file http://tv.example/secret-key/1.m3u8.\nServer returned 404 Not Found"),
            "Error opening input file the channel's address.\nServer returned 404 Not Found"
        );
        assert_eq!(
            without_addresses("[https @ 0x1] 'https://tv.example/k?t=1': timed out"),
            "[https @ 0x1] 'the channel's address': timed out"
        );
        assert_eq!(
            without_addresses("two: http://a.example/1 and https://b.example/2"),
            "two: the channel's address and the channel's address"
        );
        assert_eq!(without_addresses("Connection refused"), "Connection refused");
    }

    #[test]
    fn names_are_compared_whole_first_and_then_without_what_only_describes_the_picture() {
        assert_eq!(name_key("Первый  канал"), name_key("ПЕРВЫЙ КАНАЛ"));
        assert_ne!(name_key("Первый канал HD"), name_key("Первый канал"));
        assert_eq!(name_key("Матч! ТВ"), "матчтв");
        for same in
            ["Первый канал HD", "Первый канал UHD", "ПЕРВЫЙ КАНАЛ FHD orig", "Первый канал 4K HDR", "Первый канал +0 (Невинномысск)"]
        {
            assert_eq!(loose_key(same), "первыйканал", "{same}");
        }
        assert_eq!(loose_key("Sky Sports News HD 50 UK"), "skysportsnewsuk");
        assert_eq!(loose_key("Ёлки 4K"), "елки");
        // A channel shown two hours later is another channel, with another day's programmes; so is a town's own.
        assert_ne!(loose_key("Первый канал +2"), loose_key("Первый канал"));
        assert_eq!(loose_key("Россия 1 +4 (Алтай)"), "россия1+4алтай");
        assert_eq!(loose_key("ТВА (Чернівці) UA"), "твачернівціua");
        assert_eq!((name_key("HD"), loose_key("HD")), ("hd".to_string(), String::new()));
    }

    fn entry(key: &str, name: &str, guide_id: Option<&str>, url: &str) -> m3u::Entry {
        m3u::Entry { key: key.into(), name: name.into(), guide_id: guide_id.map(str::to_string), url: url.into(), ..Default::default() }
    }

    fn add(db: &Db, list: &m3u::Playlist) -> i64 {
        let mut c = db.get().unwrap();
        c.execute("INSERT INTO live_sources(name, url, created_at) VALUES('Test', 'http://tv.example/list.m3u', 0)", []).unwrap();
        let id = c.last_insert_rowid();
        store_playlist(&mut c, id, list).unwrap();
        id
    }

    #[test]
    fn a_playlist_read_again_keeps_the_channels_that_are_still_there() {
        let (_tmp, db) = db();
        let mut list = m3u::Playlist {
            channels: vec![
                entry("first", "First", Some("first"), "http://tv.example/1"),
                entry("second", "Second", None, "http://tv.example/2"),
                entry("third", "Third", None, "http://tv.example/3"),
            ],
            guides: vec!["http://tv.example/guide.xml".into()],
            on_demand: 4,
            ..Default::default()
        };
        let source = add(&db, &list);
        let ids = |c: &Connection| -> Vec<(i64, String, String)> {
            c.prepare("SELECT id, name, url FROM live_channels ORDER BY ord")
                .unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap()
                .flatten()
                .collect()
        };
        let mut c = db.get().unwrap();
        let before = ids(&c);
        assert_eq!(before.len(), 3);
        c.execute("UPDATE live_channels SET favorite=1, hidden=1 WHERE key='second'", []).unwrap();
        c.execute("UPDATE live_sources SET guide_at=5 WHERE id=?1", [source]).unwrap();

        // The provider moved one channel to a new address and a new place, dropped one and added one.
        list.channels = vec![
            entry("fourth", "Fourth", None, "http://tv.example/4"),
            entry("second", "Second HD", None, "http://tv.example/new/2"),
            entry("first", "First", Some("first"), "http://tv.example/1"),
        ];
        assert_eq!(store_playlist(&mut c, source, &list).unwrap(), (1, 1));
        let after = ids(&c);
        assert_eq!(after.iter().map(|r| r.1.as_str()).collect::<Vec<_>>(), ["Fourth", "Second HD", "First"]);
        // The same channel is the same row: what was chosen for it, and what is to be recorded from it, stays.
        assert_eq!((after[1].0, after[1].2.as_str()), (before[1].0, "http://tv.example/new/2"));
        assert_eq!(after[2].0, before[0].0);
        let kept: (bool, bool) =
            c.query_row("SELECT favorite, hidden FROM live_channels WHERE key='second'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(kept, (true, true));
        // A new channel has no guide yet, so the guide is due again; nothing new leaves it be.
        let guide_at = |c: &Connection| c.query_row("SELECT guide_at FROM live_sources", [], |r| r.get::<_, Option<i64>>(0)).unwrap();
        assert_eq!(guide_at(&c), None);
        c.execute("UPDATE live_sources SET guide_at=5", []).unwrap();
        assert_eq!(store_playlist(&mut c, source, &list).unwrap(), (0, 0));
        assert_eq!(guide_at(&c), Some(5));
        let told: (String, String) = c.query_row("SELECT guides, left_out FROM live_sources", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(told, ("[\"http://tv.example/guide.xml\"]".to_string(), "{\"on_demand\":4,\"refused\":0}".to_string()));
    }

    #[test]
    fn of_the_guides_channels_a_playlists_channel_could_be_the_one_with_most_to_show_is_taken() {
        let (_tmp, db) = db();
        let source = add(
            &db,
            &m3u::Playlist {
                channels: vec![
                    entry("first", "Первый канал HD", Some("First.RU"), "http://tv.example/1"),
                    entry("news", "News 24", None, "http://tv.example/2"),
                    entry("lost", "Nobody lists this", Some("nobody"), "http://tv.example/3"),
                    entry("late", "Late", Some("late-id"), "http://tv.example/4"),
                    entry("sport", "Спорт UHD", None, "http://tv.example/5"),
                    entry("town", "Спорт +0 (Элиста)", None, "http://tv.example/6"),
                ],
                ..Default::default()
            },
        );
        let c = db.get().unwrap();
        let id = |key: &str| c.query_row("SELECT id FROM live_channels WHERE key=?1", [key], |r| r.get::<_, i64>(0)).unwrap();
        let at = 1_000_000;
        let mut m = Matcher::of(&c, source, at).unwrap();
        let found = |id: &str, names: &[&str], icon: Option<&str>| xmltv::GuideChannel {
            id: id.into(),
            names: names.iter().map(|n| n.to_string()).collect(),
            icon: icon.map(str::to_string),
        };
        let on = |channel: &str, start: i64, stop: i64| xmltv::Programme {
            channel: channel.into(),
            start,
            stop,
            title: "x".into(),
            ..Default::default()
        };
        for listed in [
            // Three entries the first channel could be: by its name without "HD", by its whole name, by its id.
            found("plain-first", &["Первый канал"], None),
            found("hd-first", &["ПЕРВЫЙ  КАНАЛ HD"], Some("http://tv.example/hd.png")),
            found("first.ru", &["Первый"], Some("http://tv.example/1.png")),
            // Two entries of one name: the first one is empty, as guides have them.
            found("n24-empty", &["News 24"], Some("http://tv.example/n24.png")),
            found("n24", &["Новости", "NEWS 24"], None),
            found("stranger", &["Somebody else"], None),
            found("sport", &["Спорт"], Some("http://tv.example/sport.png")),
        ] {
            m.channel(&listed);
        }
        // What is nobody's candidate is not kept; what is, is, whichever is taken in the end.
        assert!(!m.wants(&on("stranger", at - 60, at + 60)) && !m.wants(&on("nobody-else", at, at + 60)));
        for (channel, start, stop) in [
            ("plain-first", at - 600, at + 600),
            ("hd-first", at - 600, at + 600),
            ("first.ru", at - 600, at + 600),
            ("n24", at - 7200, at - 3600),
            // No end given: it is taken to last an hour.
            ("n24", at - 600, 0),
            ("sport", at + 3600, at + 7200),
            // A guide that lists no channel for an id the playlist names: its programmes say it is there.
            ("Late-ID", at - 60, at + 60),
        ] {
            assert!(m.wants(&on(channel, start, stop)), "{channel}");
        }
        assert_eq!(m.shown["n24"], Shown { programmes: 2, on_now: true, reach: at + 3000 });
        assert_eq!(m.shown["n24-empty"], Shown::default());
        let chosen = m.chosen();
        // All three have something on: the surest match wins.
        assert_eq!(chosen[&id("first")], ("first.ru".to_string(), Some("http://tv.example/1.png".to_string())));
        // The entry with programmes is taken over the empty one listed first, whose picture still serves.
        assert_eq!(chosen[&id("news")], ("n24".to_string(), Some("http://tv.example/n24.png".to_string())));
        assert_eq!(chosen[&id("late")], ("Late-ID".to_string(), None));
        // A sharper copy of a channel, and a town's copy at the same hour, show what the channel shows.
        assert_eq!(chosen[&id("sport")].0, "sport");
        assert_eq!(chosen[&id("town")], ("sport".to_string(), Some("http://tv.example/sport.png".to_string())));
        assert!(!chosen.contains_key(&id("lost")));

        // With nothing on anywhere, the surest match still decides; with something on, what is on does.
        let mut m = Matcher::of(&c, source, at).unwrap();
        m.channel(&found("plain-first", &["Первый канал"], None));
        m.channel(&found("hd-first", &["Первый канал HD"], None));
        assert_eq!(m.chosen()[&id("first")].0, "hd-first");
        assert!(m.wants(&on("plain-first", at - 60, at + 60)));
        assert_eq!(m.chosen()[&id("first")].0, "plain-first");
    }

    #[test]
    fn channels_are_listed_with_what_they_show_now_and_next() {
        let (_tmp, db) = db();
        let mut list = m3u::Playlist {
            channels: vec![
                entry("first", "Первый канал", Some("first"), "http://tv.example/key/1"),
                entry("news", "News 24", None, "http://tv.example/key/2"),
                entry("music", "Ёлки FM", None, "http://tv.example/key/3"),
            ],
            ..Default::default()
        };
        (list.channels[0].group, list.channels[1].group) = (Some("Эфир".into()), Some("News".into()));
        (list.channels[0].logo, list.channels[0].number) = (Some("http://tv.example/1.png".into()), Some(1));
        // The guide's times for the news channel are an hour behind what is really shown.
        list.channels[1].shift = 60;
        let source = add(&db, &list);
        let c = db.get().unwrap();
        c.execute("UPDATE live_channels SET guide_channel=key WHERE key IN ('first', 'news')", []).unwrap();
        let at = 1_000_000;
        for (channel, start, stop, title) in [
            ("first", at - 7200, at - 3600, "Earlier"),
            ("first", at - 3600, at + 600, "On now"),
            ("first", at + 600, at + 4200, "Up next"),
            ("first", at + 4200, at + 9000, "Later"),
            // By the guide's own clock this ended ten minutes ago; an hour on, it is what is shown.
            ("news", at - 4200, at - 600, "Shifted into now"),
            ("news", at + 3000, at + 6600, "Shifted and later"),
        ] {
            c.execute(
                "INSERT INTO guide.programmes(source_id, channel, start, stop, title, description) VALUES(?1, ?2, ?3, ?4, ?5, 'About it')",
                params![source, channel, start, stop, title],
            )
            .unwrap();
        }
        let all = channels(&c, &Filter { limit: 50, ..Default::default() }, at).unwrap();
        assert_eq!(all["total"], 3);
        let first = &all["channels"][0];
        assert_eq!(
            (first["name"].as_str(), first["number"].as_i64(), first["group"].as_str()),
            (Some("Первый канал"), Some(1), Some("Эфир"))
        );
        assert_eq!(first["logo"].as_str().map(|l| l.ends_with("/logo")), Some(true));
        assert_eq!(
            (first["now"]["title"].as_str(), first["now"]["start"].as_i64(), first["next"]["title"].as_str()),
            (Some("On now"), Some(at - 3600), Some("Up next"))
        );
        assert_eq!(first["now"]["description"], "About it");
        // Nothing of where a channel is fetched from is ever part of what a client is told.
        assert!(!all.to_string().contains("tv.example/key") && first.get("url").is_none());
        let news = &all["channels"][1];
        assert_eq!(
            (news["now"]["title"].as_str(), news["now"]["start"].as_i64(), news["now"]["stop"].as_i64()),
            (Some("Shifted into now"), Some(at - 600), Some(at + 3000))
        );
        assert_eq!(news["next"]["start"].as_i64(), Some(at + 6600));
        // A channel the guide does not have says so, and one with a gap in its guide shows what comes.
        assert_eq!((all["channels"][2]["guide"].as_bool(), all["channels"][2]["now"].is_null()), (Some(false), true));
        let gap = channels(&c, &Filter { limit: 50, ..Default::default() }, at - 3601 + 7200 + 5000).unwrap();
        assert!(gap["channels"][1]["now"].is_null() || gap["channels"][1]["now"]["title"] == "Shifted and later");

        // Filters: a group, a search that folds case and "ё", favourites, hidden ones only for whoever manages.
        let names = |f: Filter| -> Vec<String> {
            channels(&c, &f, at).unwrap()["channels"]
                .as_array()
                .unwrap()
                .iter()
                .map(|ch| ch["name"].as_str().unwrap().to_string())
                .collect()
        };
        assert_eq!(names(Filter { group: Some("News".into()), limit: 50, ..Default::default() }), ["News 24"]);
        assert_eq!(names(Filter { ungrouped: true, limit: 50, ..Default::default() }), ["Ёлки FM"]);
        assert_eq!(names(Filter { q: Some("ЕЛКИ".into()), limit: 50, ..Default::default() }), ["Ёлки FM"]);
        assert_eq!(names(Filter { q: Some("100%".into()), limit: 50, ..Default::default() }), Vec::<String>::new());
        c.execute("UPDATE live_channels SET favorite=1 WHERE key='music'", []).unwrap();
        c.execute("UPDATE live_channels SET hidden=1 WHERE key='news'", []).unwrap();
        assert_eq!(names(Filter { favorites: true, limit: 50, ..Default::default() }), ["Ёлки FM"]);
        assert_eq!(names(Filter { limit: 50, ..Default::default() }), ["Первый канал", "Ёлки FM"]);
        assert_eq!(names(Filter { hidden: true, limit: 50, ..Default::default() }).len(), 3);
        assert_eq!(names(Filter { limit: 1, offset: 1, ..Default::default() }), ["Ёлки FM"]);

        // A channel's day, with how far its guide reaches, and a programme found again by when it starts.
        let first_id = first["id"].as_i64().unwrap();
        let day = guide(&c, first_id, at, at + 5000, at).unwrap();
        let titles: Vec<&str> = day["programmes"].as_array().unwrap().iter().map(|p| p["title"].as_str().unwrap()).collect();
        assert_eq!(titles, ["On now", "Up next", "Later"]);
        assert_eq!((day["first"].as_i64(), day["last"].as_i64()), (Some(at - 7200), Some(at + 9000)));
        let news_ch = channel(&c, news["id"].as_i64().unwrap()).unwrap();
        assert_eq!(news_ch.shift, 3600);
        let found = programme(&c, &news_ch, at - 600).unwrap().unwrap();
        assert_eq!((found.title.as_str(), found.start, found.stop), ("Shifted into now", at - 600, at + 3000));
        assert_eq!(programme_at(&c, &news_ch, at).unwrap().map(|p| p.title).as_deref(), Some("Shifted into now"));
        assert!(programme(&c, &news_ch, at).unwrap().is_none() && programme_at(&c, &news_ch, at + 3001).unwrap().is_none());
    }

    #[test]
    fn the_guide_is_searched_by_what_a_programme_is_called_and_told_at_any_moment() {
        let (_tmp, db) = db();
        let mut list = m3u::Playlist {
            channels: vec![
                entry("first", "Первый канал", Some("first"), "http://tv.example/key/1"),
                entry("news", "News 24", None, "http://tv.example/key/2"),
            ],
            ..Default::default()
        };
        list.channels[1].shift = 60;
        let source = add(&db, &list);
        let c = db.get().unwrap();
        c.execute("UPDATE live_channels SET guide_channel=key", []).unwrap();
        let at = 1_000_000;
        for (channel, start, stop, title, subtitle) in [
            ("first", at - 7200, at - 3600, "Ирония судьбы", None),
            ("first", at - 600, at + 3000, "Ирония судьбы, или С лёгким паром!", None),
            ("first", at + 3000, at + 6000, "Новости", Some("Ирония дня")),
            ("first", at + 86_400, at + 90_000, "ИРОНИЯ СУДЬБЫ. ПРОДОЛЖЕНИЕ", None),
            // By the guide's own clock an hour earlier: in truth it is on now.
            ("news", at - 4200, at - 600, "Ирония в новостях", None),
        ] {
            c.execute(
                "INSERT INTO guide.programmes(source_id, channel, start, stop, title, subtitle) VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
                params![source, channel, start, stop, title, subtitle],
            )
            .unwrap();
        }
        let found = |words: &str, limit: i64| -> (Vec<(String, String, i64)>, bool) {
            let r = find_programmes(&c, words, at, limit).unwrap();
            let list = r["programmes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| {
                    (
                        p["title"].as_str().unwrap().to_string(),
                        p["channel"]["name"].as_str().unwrap().to_string(),
                        p["start"].as_i64().unwrap(),
                    )
                })
                .collect();
            (list, r["more"].as_bool().unwrap())
        };
        // In any case, "ё" as "е", the words in their order; what is over is not found, and a subtitle is.
        let (fate, more) = found("ирония СУДЬБЫ", 50);
        assert_eq!(
            fate,
            [
                ("Ирония судьбы, или С лёгким паром!".to_string(), "Первый канал".to_string(), at - 600),
                ("ИРОНИЯ СУДЬБЫ. ПРОДОЛЖЕНИЕ".to_string(), "Первый канал".to_string(), at + 86_400)
            ]
        );
        assert!(!more);
        assert_eq!(found("легким", 50).0.len(), 1);
        assert_eq!(found("судьбы ирония", 50).0.len(), 0);
        let (all, _) = found("ирония", 50);
        assert_eq!(
            all.iter().map(|(t, ch, start)| (t.as_str(), ch.as_str(), *start)).collect::<Vec<_>>(),
            [
                ("Ирония судьбы, или С лёгким паром!", "Первый канал", at - 600),
                ("Ирония в новостях", "News 24", at - 600),
                ("Новости", "Первый канал", at + 3000),
                ("ИРОНИЯ СУДЬБЫ. ПРОДОЛЖЕНИЕ", "Первый канал", at + 86_400)
            ]
        );
        let (two, more) = found("ирония", 2);
        assert_eq!((two.len(), more), (2, true));
        assert!(found("   ", 50).0.is_empty() && found("100%", 50).0.is_empty());
        let one = find_programmes(&c, "новост", at, 50).unwrap();
        assert!(one["programmes"][0]["channel"]["now"].is_null() && one["programmes"][0]["channel"]["logo"].is_null());
        // A hidden channel's programmes are not found.
        c.execute("UPDATE live_channels SET hidden=1 WHERE key='news'", []).unwrap();
        assert_eq!(found("ирония", 50).0.len(), 3);

        // What each channel shows at another moment: tomorrow evening, a slice through their schedules.
        let slice = channels(&c, &Filter { limit: 50, ..Default::default() }, at + 87_000).unwrap();
        assert_eq!(slice["at"], at + 87_000);
        assert_eq!(slice["channels"][0]["now"]["title"], "ИРОНИЯ СУДЬБЫ. ПРОДОЛЖЕНИЕ");
        assert!(slice["channels"][0]["next"].is_null());
    }

    #[test]
    fn only_pictures_are_kept_as_logos() {
        let tmp = tempfile::tempdir().unwrap();
        let to = tmp.path().join("logo.png");
        let mut png = Vec::new();
        image::DynamicImage::new_rgba8(800, 400).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        keep_logo(&png, &to).unwrap();
        let kept = image::open(&to).unwrap();
        assert_eq!((kept.width(), kept.height()), (LOGO_WIDTH, 160));
        // A playlist in a picture's place, a script, a page: none of it is written anywhere.
        let other = tmp.path().join("other.png");
        for not_a_picture in
            [&b"#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXTINF:4,\nfile:///etc/passwd\n"[..], b"<svg onload='x()'/>", b"<html>", b""]
        {
            assert!(keep_logo(not_a_picture, &other).is_err());
        }
        assert!(!other.exists());
    }

    #[test]
    fn playlists_and_guides_are_due_when_they_are_old_and_not_tried_lately() {
        let (_tmp, db) = db();
        let c = db.get().unwrap();
        let at = 10_000_000;
        let put = |name: &str, loaded: Option<i64>, tried: Option<i64>, guide: Option<i64>, guide_tried: Option<i64>| {
            c.execute(
                "INSERT INTO live_sources(name, url, created_at, loaded_at, tried_at, guide_at, guide_tried_at) VALUES(?1, ?1, 0, ?2, ?3, ?4, ?5)",
                params![name, loaded, tried, guide, guide_tried],
            )
            .unwrap();
            c.last_insert_rowid()
        };
        let fresh = put("fresh", Some(at - 100), Some(at - 100), Some(at - 100), Some(at - 100));
        let old_list = put("old list", Some(at - PLAYLIST_EVERY - 1), Some(at - PLAYLIST_EVERY - 1), Some(at - 100), Some(at - 100));
        let old_guide = put("old guide", Some(at - 100), Some(at - 100), Some(at - GUIDE_EVERY - 1), Some(at - GUIDE_EVERY - 1));
        let no_guide_yet = put("new", Some(at - 100), Some(at - 100), None, None);
        // A guide that failed a minute ago waits for its next try; so does a playlist.
        let failing = put("failing", Some(at - PLAYLIST_EVERY - 1), Some(at - 60), None, Some(at - 60));
        // A playlist that was given as a file is never read again; its guide is.
        let file = put("", Some(at - PLAYLIST_EVERY - 1), Some(at - PLAYLIST_EVERY - 1), Some(at - GUIDE_EVERY - 1), None);
        let found = due(&c, at).unwrap();
        assert_eq!(found, vec![(old_list, true), (old_guide, false), (no_guide_yet, false), (file, false)]);
        assert!(!found.iter().any(|(id, _)| *id == fresh || *id == failing));
    }
}
