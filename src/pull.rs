//! Pulling extras (trailers, featurettes…) and theme music for one title.
//!
//! Like everything that touches the internet, this runs only when a person
//! asks for it: on a title, or for every title by saying which media a fetch
//! should also get (the setting `fetch.media`, empty unless someone fills
//! it). What exists is looked up at TMDB (videos, needs the TMDB key) and in
//! ThemerrDB, an open theme-song database kept on GitHub. The files
//! themselves come from YouTube or Vimeo through `yt-dlp`, a separate program
//! the server starts. Everything pulled is stored in the data folder and
//! plays without internet from then on.
//!
//! The pages of studios, directors and actors get their theme, trailers of the
//! films the library lacks, and interviews and documentaries the same way;
//! those found by a search on YouTube, through `yt-dlp` too.
//!
//! One download runs at a time, and what someone chose goes before what a run
//! over the library queued. Two things do not wait even for the download that
//! is under way, and come down beside it: the trailer of a film someone is
//! looking at on the release calendar (a *look*: kept in the cache folder, and
//! the pinned title's own once the film is pinned), and the first trailer of a
//! film just pinned.

use crate::config::{Config, VERSION};
use crate::db::Db;
use crate::error::{AppError, Result};
use crate::plugins::Events;
use crate::scan::probe::probe_file;
use crate::tmdb::{Kind, Tmdb};
use crate::util::{mtime_of, now, path_str};
use rusqlite::{params, OptionalExtension};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Longest a single download may take before it is stopped.
const JOB_TIMEOUT: Duration = Duration::from_secs(40 * 60);
const MAX_HEIGHT: u32 = 1080;
/// How many trailers pulled for a look are kept at most, and for how long: a look is for now, and the cache is no library.
const LOOKS_KEPT: usize = 8;
const LOOK_KEPT_FOR: Duration = Duration::from_secs(6 * 3600);
/// Seconds before a look whose download failed is tried again.
const LOOK_AGAIN_AFTER: i64 = 120;

fn is_video_id(id: &str) -> bool {
    id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The video id of a YouTube link. Only the id is ever used; the URL handed
/// to the downloader is rebuilt from it, so nothing else from a remote
/// database can reach the command line.
pub fn youtube_id(url: &str) -> Option<String> {
    let rest = url.trim().strip_prefix("https://").or_else(|| url.trim().strip_prefix("http://"))?;
    let (host, tail) = rest.split_once('/')?;
    let id = match host.to_ascii_lowercase().as_str() {
        "youtu.be" => tail.split(['?', '&', '#', '/']).next()?,
        "www.youtube.com" | "youtube.com" | "m.youtube.com" | "music.youtube.com" => {
            let query = tail.strip_prefix("watch?")?.split('#').next()?;
            query.split('&').find_map(|kv| kv.strip_prefix("v="))?
        }
        _ => return None,
    };
    is_video_id(id).then(|| id.to_string())
}

/// One downloadable thing: `youtube:<id>` or `vimeo:<id>`.
fn source_url(key: &str) -> Option<String> {
    match key.split_once(':')? {
        ("youtube", id) if is_video_id(id) => Some(format!("https://www.youtube.com/watch?v={id}")),
        ("vimeo", id) if !id.is_empty() && id.len() <= 12 && id.bytes().all(|b| b.is_ascii_digit()) => {
            Some(format!("https://vimeo.com/{id}"))
        }
        _ => None,
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct VideoRef {
    /// `youtube:<id>` — also stored with the file once it is pulled.
    pub key: String,
    pub name: String,
    /// TMDB's word for it: Trailer, Teaser, Featurette, Behind the Scenes, Clip, Bloopers…
    pub kind: String,
    pub extra_type: &'static str,
    pub official: bool,
    pub height: i64,
    pub language: Option<String>,
    pub published: Option<String>,
}

fn clean_label(s: &str) -> String {
    let t: String = s.chars().filter(|c| !c.is_control()).collect();
    t.trim().chars().take(120).collect()
}

fn kind_rank(kind: &str) -> u8 {
    match kind {
        "Trailer" => 0,
        "Teaser" => 1,
        "Featurette" => 2,
        "Behind the Scenes" => 3,
        "Clip" => 4,
        _ => 5,
    }
}

/// Turns TMDB's `/videos` answer into a tidy list, best trailer first. Among
/// trailers, one in the title's own language comes before any other.
pub fn video_refs(answer: &Value, language: &str) -> Vec<VideoRef> {
    let short = language.split('-').next().unwrap_or("en");
    let mut list: Vec<VideoRef> = answer["results"]
        .as_array()
        .map(|a| a.as_slice())
        .unwrap_or(&[])
        .iter()
        .filter_map(|v| {
            let site = v["site"].as_str()?.to_ascii_lowercase();
            let key = format!("{site}:{}", v["key"].as_str()?);
            source_url(&key)?;
            let kind = v["type"].as_str().unwrap_or("Clip").to_string();
            let extra_type = match kind.as_str() {
                "Trailer" | "Teaser" => "trailer",
                "Featurette" => "featurette",
                "Behind the Scenes" => "behindthescenes",
                "Clip" | "Opening Credits" => "clip",
                _ => "other",
            };
            let name = clean_label(v["name"].as_str().unwrap_or(""));
            Some(VideoRef {
                key,
                name: if name.is_empty() { kind.clone() } else { name },
                kind,
                extra_type,
                official: v["official"].as_bool().unwrap_or(false),
                height: v["size"].as_i64().unwrap_or(0),
                language: v["iso_639_1"].as_str().filter(|l| !l.is_empty()).map(str::to_string),
                published: v["published_at"].as_str().and_then(|d| d.get(0..10)).map(str::to_string),
            })
        })
        .collect();
    list.sort_by(|a, b| {
        let lang = |v: &VideoRef| v.language.as_deref() != Some(short);
        (kind_rank(&a.kind), lang(a), !a.official, -a.height, std::cmp::Reverse(a.published.clone())).cmp(&(
            kind_rank(&b.kind),
            lang(b),
            !b.official,
            -b.height,
            std::cmp::Reverse(b.published.clone()),
        ))
    });
    list.dedup_by(|a, b| a.key == b.key);
    list.truncate(40);
    list
}

/// Looks a title up in ThemerrDB. `Ok(None)` means it has no theme song there.
pub fn theme_lookup(cfg: &Config, kind: Kind, tmdb_id: Option<i64>, imdb_id: Option<&str>) -> Result<Option<String>> {
    if cfg.offline {
        return Err(AppError::Forbidden("the server runs in offline mode, so nothing is fetched from the internet".into()));
    }
    let mut paths = Vec::new();
    if let Some(id) = tmdb_id {
        paths.push(format!("{}/themoviedb/{id}.json", if kind == Kind::Movie { "movies" } else { "tv_shows" }));
    }
    if let (Kind::Movie, Some(imdb)) = (kind, imdb_id.filter(|i| i.len() <= 12 && i.bytes().all(|b| b.is_ascii_alphanumeric()))) {
        paths.push(format!("movies/imdb/{imdb}.json"));
    }
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout(Duration::from_secs(20)).build();
    let (mut last_error, mut answered) = (None, false);
    for path in &paths {
        for base in &cfg.themes_api {
            let url = format!("{}/{path}", base.trim_end_matches('/'));
            match agent.get(&url).set("User-Agent", &format!("kinoteka/{VERSION}")).call() {
                Ok(res) => {
                    let mut body = String::new();
                    res.into_reader().take(2 * 1024 * 1024).read_to_string(&mut body)?;
                    let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                    return Ok(v["youtube_theme_url"].as_str().and_then(youtube_id));
                }
                Err(ureq::Error::Status(404, _)) => answered = true,
                Err(e) => last_error = Some(crate::util::net_reason(&e)),
            }
        }
    }
    match (answered, last_error) {
        (false, Some(e)) => Err(AppError::unavailable(format!("could not reach the theme database ({e})"))),
        _ => Ok(None),
    }
}

/// Looks a set of films up in ThemerrDB, by TMDB's id of the set. `Ok(None)` means it has no theme song there.
pub fn set_theme_lookup(cfg: &Config, set: i64) -> Result<Option<String>> {
    if cfg.offline {
        return Err(AppError::Forbidden("the server runs in offline mode, so nothing is fetched from the internet".into()));
    }
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout(Duration::from_secs(20)).build();
    let mut last_error = None;
    for base in &cfg.themes_api {
        let url = format!("{}/movie_collections/themoviedb/{set}.json", base.trim_end_matches('/'));
        match agent.get(&url).set("User-Agent", &format!("kinoteka/{VERSION}")).call() {
            Ok(res) => {
                let mut body = String::new();
                res.into_reader().take(2 * 1024 * 1024).read_to_string(&mut body)?;
                let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                return Ok(v["youtube_theme_url"].as_str().and_then(youtube_id));
            }
            Err(ureq::Error::Status(404, _)) => return Ok(None),
            Err(e) => last_error = Some(crate::util::net_reason(&e)),
        }
    }
    match last_error {
        Some(e) => Err(AppError::unavailable(format!("could not reach the theme database ({e})"))),
        None => Ok(None),
    }
}

/// The kinds of media a fetch can be told to get as well, in the order they are kept in:
/// the one best trailer, everything TMDB lists (trailers included), the theme song.
pub const MEDIA_KINDS: [&str; 3] = ["trailer", "extras", "theme"];

/// The setting `fetch.media` as a list: the kinds of media a fetch also gets. Empty unless someone chose some.
/// A video a search on YouTube found: its id, title, length in seconds, how often it was watched, and whose it is.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub id: String,
    pub title: String,
    pub duration: f64,
    pub views: u64,
    pub channel: String,
}

/// The videos of one line of `yt-dlp --flat-playlist --dump-json`; anything else is passed over.
pub fn found_of(line: &str) -> Option<Found> {
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    let id = v["id"].as_str().filter(|id| is_video_id(id))?.to_string();
    Some(Found {
        id,
        title: v["title"].as_str().unwrap_or("").to_string(),
        duration: v["duration"].as_f64().unwrap_or(0.0),
        views: v["view_count"].as_u64().unwrap_or(0),
        channel: v["channel"].as_str().or_else(|| v["uploader"].as_str()).unwrap_or("").to_string(),
    })
}

/// Searches YouTube through yt-dlp, which lists what it finds without downloading anything: up to `max` videos.
pub fn search(cfg: &Config, query: &str, max: usize) -> Result<Vec<Found>> {
    if cfg.offline {
        return Err(AppError::Forbidden("the server runs in offline mode, so nothing is fetched from the internet".into()));
    }
    let mut cmd = Command::new(&cfg.ytdlp);
    cmd.args(["--ignore-config", "--flat-playlist", "--dump-json", "--no-colors", "--socket-timeout", "30"]);
    cmd.args(&cfg.ytdlp_args);
    // The search is one argument after "--": nothing in it can be taken for an option.
    cmd.arg("--").arg(format!("ytsearch{}:{}", max.clamp(1, 20), query.replace(['\n', '\r'], " ")));
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = crate::os::start_std(&mut cmd)
        .map_err(|e| AppError::unavailable(format!("yt-dlp could not be started ({e}); install it on the server to find videos")))?;
    let done = Arc::new(AtomicBool::new(false));
    let (flag, pid) = (done.clone(), child.id());
    std::thread::spawn(move || {
        let started = Instant::now();
        while !flag.load(Ordering::SeqCst) {
            if started.elapsed() > Duration::from_secs(90) {
                // Our own child, not waited for yet.
                crate::os::kill(pid);
                return;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    });
    let mut found = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        for line in BufReader::new(stdout).take(4 * 1024 * 1024).lines().map_while(|l| l.ok()) {
            if let Some(f) = found_of(&line) {
                found.push(f);
            }
        }
    }
    let status = child.wait();
    done.store(true, Ordering::SeqCst);
    if found.is_empty() && !status.is_ok_and(|s| s.success()) {
        return Err(AppError::unavailable("the search on YouTube did not answer"));
    }
    Ok(found)
}

pub fn media_setting(db: &Db) -> Vec<String> {
    let stored = db.setting("fetch.media").unwrap_or_default();
    MEDIA_KINDS.iter().filter(|k| stored.split(',').any(|s| s.trim() == **k)).map(|k| k.to_string()).collect()
}

/// Reads a value for `fetch.media`, a list or a comma-separated string, into the form it is stored in.
pub fn media_value(value: &Value) -> Result<String> {
    let asked: Vec<String> = match value {
        Value::Array(list) => list.iter().filter_map(|v| v.as_str()).map(|s| s.trim().to_lowercase()).collect(),
        Value::String(text) => text.split(',').map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).collect(),
        Value::Null => Vec::new(),
        _ => return Err(AppError::bad("fetch.media is a list of: trailer, extras, theme")),
    };
    if let Some(unknown) = asked.iter().find(|a| !MEDIA_KINDS.contains(&a.as_str())) {
        return Err(AppError::bad(format!("\"{unknown}\" is not a kind of media; choose from trailer, extras, theme")));
    }
    Ok(MEDIA_KINDS.iter().filter(|k| asked.iter().any(|a| a == **k)).copied().collect::<Vec<_>>().join(","))
}

/// How many gigabytes a run over the library leaves free on the disk the
/// server keeps its data on, unless the setting `fetch.keep_free_gb` says
/// otherwise. Every extra of every film can be hundreds of gigabytes, and a
/// server whose disk is full stops working.
pub const KEEP_FREE_GB: u64 = 5;

/// The setting `fetch.keep_free_gb`. Nought: a run takes whatever room there is.
pub fn keep_free_gb(db: &Db) -> u64 {
    db.setting("fetch.keep_free_gb").and_then(|v| v.trim().parse().ok()).unwrap_or(KEEP_FREE_GB)
}

/// Reads a value for `fetch.keep_free_gb`: a whole number of gigabytes.
pub fn keep_free_value(value: &Value) -> Result<String> {
    let gb = match value {
        Value::Number(n) => n.as_u64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    };
    match gb {
        Some(gb) if gb <= 1_000_000_000 => Ok(gb.to_string()),
        _ => Err(AppError::bad("fetch.keep_free_gb is a whole number of gigabytes, 0 or more")),
    }
}

/// What of a title's listing a fetch gets, for the kinds chosen: with
/// `extras` every video TMDB lists, with `trailer` alone the one that leads
/// the list if it is a trailer, with `theme` the theme song.
pub fn pick(listing: &Listing, kinds: &[String]) -> Vec<Wanted> {
    let has = |kind: &str| kinds.iter().any(|k| k == kind);
    let mut out = Vec::new();
    let videos: &[VideoRef] = if has("extras") {
        &listing.videos
    } else if has("trailer") && listing.videos.first().is_some_and(|v| v.extra_type == "trailer") {
        &listing.videos[..1]
    } else {
        &[]
    };
    for v in videos {
        out.push(Wanted { what: "video", key: v.key.clone(), name: v.name.clone(), extra_type: v.extra_type.to_string() });
    }
    if let (true, Some(key)) = (has("theme"), &listing.theme) {
        out.push(Wanted { what: "theme", key: key.clone(), name: "Theme music".into(), extra_type: "theme".into() });
    }
    out
}

/// What can be pulled for one title right now.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Listing {
    pub videos: Vec<VideoRef>,
    /// `youtube:<id>` of the theme song, when the database has one.
    pub theme: Option<String>,
    /// Plain sentences about what could not be looked up, and why.
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Job {
    pub id: u64,
    /// The title the download is for; 0 for the theme of a set of films, and for what a studio's or person's page gets.
    pub item_id: i64,
    pub item_title: String,
    /// The set of films (TMDB's id) a set's theme is for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub set_tmdb: Option<i64>,
    /// The studio or person (`company` or `person`, and TMDB's id) a page's theme or video is for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject: Option<(String, i64)>,
    /// The film a trailer on such a page is of, by TMDB's id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub film: Option<i64>,
    /// `video` or `theme`
    pub what: &'static str,
    pub key: String,
    pub name: String,
    pub extra_type: String,
    /// `queued`, `running`, `done`, `failed`, or `stopped` (the run it was part of was stopped before its turn)
    pub state: &'static str,
    /// Queued by a run over the whole library, not by someone choosing it for this title. Such a job waits for the chosen ones.
    pub auto: bool,
    /// Wanted at once: the trailer of a film someone is looking at, or has just pinned. It goes before every other
    /// job and does not wait for the download that is under way.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub now: bool,
    pub percent: f32,
    pub error: Option<String>,
    pub created_at: i64,
    pub finished_at: Option<i64>,
}

/// Whose turn it is among the jobs that wait: one wanted at once before any other, then one someone chose for a
/// title before any of a run over the library, and within each kind the one queued first. `only_now` is the turn
/// of the worker that is kept free for what is wanted at once: it takes nothing else.
fn next_in_line(jobs: &[Job], only_now: bool) -> Option<usize> {
    jobs.iter()
        .enumerate()
        .filter(|(_, j)| j.state == "queued" && (j.now || !only_now))
        .min_by_key(|(_, j)| (!j.now, j.auto, j.id))
        .map(|(n, _)| n)
}

/// Where the look at a film's trailer stands (see `PullManager::look_at`).
#[derive(Clone, Debug, Default, Serialize)]
pub struct Look {
    /// `queued`, `running`, `ready` or `failed`
    pub state: &'static str,
    pub percent: f32,
    /// What TMDB calls the trailer, and where it comes from (`youtube:<id>`).
    pub name: String,
    pub key: String,
    pub error: Option<String>,
}

/// A trailer pulled for a look, as it is kept in the cache folder.
struct Looked {
    key: String,
    name: String,
    /// The title it is a trailer of, as whoever looked was shown it.
    title: String,
    path: PathBuf,
    at: Instant,
}

pub struct Wanted {
    pub what: &'static str,
    pub key: String,
    pub name: String,
    pub extra_type: String,
}

pub struct PullManager {
    cfg: Config,
    db: Arc<Db>,
    events: Events,
    jobs: Mutex<Vec<Job>>,
    next_id: AtomicU64,
    /// Told whenever a job is queued or becomes wanted at once: a worker that waits then looks whether it is one for it.
    queued: Condvar,
    listings: Mutex<HashMap<i64, (Instant, Arc<Listing>)>>,
    /// The trailers pulled for a look that are there, by TMDB's id of the film. Taken before `jobs` wherever both are.
    looks: Mutex<HashMap<i64, Looked>>,
}

struct ItemInfo {
    kind: Kind,
    title: String,
    path: String,
    tmdb_id: Option<i64>,
    imdb_id: Option<String>,
}

impl PullManager {
    pub fn start(cfg: Config, db: Arc<Db>, events: Events) -> Arc<PullManager> {
        // Half-finished downloads from before a restart are of no use, and nobody remembers what was looked at.
        let _ = std::fs::remove_dir_all(cfg.cache_dir().join("pull"));
        let _ = std::fs::remove_dir_all(cfg.cache_dir().join("looks"));
        let mgr = Arc::new(PullManager {
            cfg,
            db,
            events,
            jobs: Mutex::new(Vec::new()),
            next_id: AtomicU64::new(1),
            queued: Condvar::new(),
            listings: Mutex::new(HashMap::new()),
            looks: Mutex::new(HashMap::new()),
        });
        // One download at a time: polite to the far end and to the home connection. A second worker is kept free for
        // what is wanted at once, a trailer someone is waiting for: that comes down beside whatever is under way.
        for (name, only_now) in [("pull", false), ("pull-now", true)] {
            let worker = mgr.clone();
            std::thread::Builder::new()
                .name(name.into())
                .spawn(move || loop {
                    let job = worker.take_next(only_now);
                    worker.run(job);
                })
                .expect("pull thread");
        }
        mgr
    }

    fn item(&self, id: i64) -> Result<ItemInfo> {
        let c = self.db.get()?;
        let (kind, title, path, tmdb_id, imdb_id): (String, String, String, Option<i64>, Option<String>) = c
            .query_row("SELECT kind, title, path, tmdb_id, imdb_id FROM items WHERE id=?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .optional()?
            .ok_or_else(|| AppError::not_found("item not found"))?;
        let kind = match kind.as_str() {
            "movie" => Kind::Movie,
            "show" => Kind::Tv,
            _ => return Err(AppError::bad("extras and music can be pulled for movies and shows")),
        };
        Ok(ItemInfo { kind, title, path, tmdb_id, imdb_id })
    }

    /// Asks TMDB for the title's videos and ThemerrDB for its theme song,
    /// each only if wanted. The second value is why a lookup failed, if one
    /// did: then what is missing from the listing is unknown, not absent.
    fn look(&self, info: &ItemInfo, videos: bool, theme: bool) -> (Listing, Option<String>) {
        let mut out = Listing::default();
        let mut failed = None;
        if videos {
            // Trailers in the language the title is named in (or the one Settings fix), then English ones.
            let language = crate::lang::for_title(&crate::lang::stored(&self.db), &info.path, &info.title).tag;
            match (info.tmdb_id, Tmdb::from_settings(&self.cfg, &self.db).map(|t| t.in_language(&language))) {
                (Some(id), Ok(tmdb)) => match tmdb.videos(info.kind, id) {
                    Ok(answer) => out.videos = video_refs(&answer, &tmdb.lang),
                    Err(e) => {
                        out.notes.push(format!("Trailers and extras could not be listed: {}", e.message()));
                        // A title TMDB no longer has is not worth asking about again: there is nothing to list.
                        if !matches!(e, AppError::NotFound(_)) {
                            failed = Some(e.message());
                        }
                    }
                },
                (None, _) => out.notes.push("Fetch the details first to list trailers and extras.".into()),
                (_, Err(e)) => {
                    out.notes.push("Add your TMDB key in Settings to list trailers and extras.".into());
                    failed = Some(e.message());
                }
            }
        }
        if theme {
            match theme_lookup(&self.cfg, info.kind, info.tmdb_id, info.imdb_id.as_deref()) {
                Ok(Some(id)) => out.theme = Some(format!("youtube:{id}")),
                Ok(None) => {}
                Err(e) => {
                    out.notes.push(format!("Theme music could not be looked up: {}", e.message()));
                    failed = failed.or(Some(e.message()));
                }
            }
        }
        (out, failed)
    }

    /// What TMDB and ThemerrDB have for this title. Remembered for ten minutes.
    pub fn listing(&self, item_id: i64, refresh: bool) -> Result<Arc<Listing>> {
        if self.cfg.offline {
            return Err(AppError::Forbidden("the server runs in offline mode, so nothing is fetched from the internet".into()));
        }
        if !refresh {
            if let Some((at, l)) = self.listings.lock().unwrap().get(&item_id) {
                if at.elapsed() < Duration::from_secs(600) {
                    return Ok(l.clone());
                }
            }
        }
        let info = self.item(item_id)?;
        if info.tmdb_id.is_none() && info.imdb_id.is_none() {
            return Err(AppError::bad("fetch the details first, so the server knows which title this is"));
        }
        let out = Arc::new(self.look(&info, true, true).0);
        let mut cache = self.listings.lock().unwrap();
        if cache.len() > 500 {
            cache.clear();
        }
        cache.insert(item_id, (Instant::now(), out.clone()));
        Ok(out)
    }

    /// What a fetch that also gets media should pull for this title, of the
    /// kinds given. Only what those kinds need is looked up. An error means a
    /// lookup failed, so the title should be looked at again another time;
    /// an empty list means there is nothing of those kinds for it.
    pub fn wanted_of(&self, item_id: i64, kinds: &[String]) -> Result<Vec<Wanted>> {
        if self.cfg.offline {
            return Err(AppError::Forbidden("the server runs in offline mode, so nothing is fetched from the internet".into()));
        }
        let info = self.item(item_id)?;
        let has = |kind: &str| kinds.iter().any(|k| k == kind);
        let (listing, failed) = self.look(&info, has("trailer") || has("extras"), has("theme"));
        match failed {
            Some(why) => Err(AppError::unavailable(why)),
            None => Ok(pick(&listing, kinds)),
        }
    }

    /// Origins (`youtube:<id>`) of what this title already has on disk.
    pub fn have(&self, item_id: i64) -> Result<Vec<String>> {
        let c = self.db.get()?;
        let mut stmt = c.prepare("SELECT origin FROM files WHERE item_id=?1 AND origin IS NOT NULL")?;
        let rows = stmt.query_map([item_id], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn jobs(&self, item: Option<i64>) -> Vec<Job> {
        self.jobs.lock().unwrap().iter().filter(|j| item.is_none_or(|i| j.item_id == i)).cloned().collect()
    }

    /// Queues downloads someone chose for a title; things already on disk or already queued are skipped.
    pub fn enqueue(&self, item_id: i64, wanted: Vec<Wanted>) -> Result<Vec<Job>> {
        self.enqueue_as(item_id, wanted, false)
    }

    /// Queues downloads. Those of a run over the library (`auto`) wait for
    /// the ones someone chose, however many of them there are.
    pub fn enqueue_as(&self, item_id: i64, wanted: Vec<Wanted>, auto: bool) -> Result<Vec<Job>> {
        if self.cfg.offline {
            return Err(AppError::Forbidden("the server runs in offline mode, so nothing is fetched from the internet".into()));
        }
        let info = self.item(item_id)?;
        let have = self.have(item_id)?;
        let mut added = Vec::new();
        let mut jobs = self.jobs.lock().unwrap();
        // Keep the list short: finished jobs beyond the last hundred are dropped.
        let finished = jobs.iter().filter(|j| j.finished_at.is_some()).count();
        if finished > 100 {
            let mut drop = finished - 100;
            jobs.retain(|j| {
                let remove = j.finished_at.is_some() && drop > 0;
                if remove {
                    drop -= 1;
                }
                !remove
            });
        }
        for w in wanted {
            if source_url(&w.key).is_none() {
                return Err(AppError::bad(format!("\"{}\" is not something that can be pulled", w.key)));
            }
            let busy = jobs.iter().any(|j| j.item_id == item_id && j.key == w.key && j.what == w.what && j.finished_at.is_none());
            if busy || have.contains(&w.key) {
                continue;
            }
            let job = Job {
                id: self.next_id.fetch_add(1, Ordering::SeqCst),
                item_id,
                item_title: info.title.clone(),
                set_tmdb: None,
                subject: None,
                film: None,
                what: w.what,
                key: w.key,
                name: w.name,
                extra_type: w.extra_type,
                state: "queued",
                auto,
                now: false,
                percent: 0.0,
                error: None,
                created_at: now(),
                finished_at: None,
            };
            added.push(job.clone());
            jobs.push(job);
        }
        self.queued.notify_all();
        Ok(added)
    }

    /// A job that still waits is wanted at once: it goes before every other, beside the download that is under way.
    pub fn at_once(&self, id: u64) {
        let mut jobs = self.jobs.lock().unwrap();
        if let Some(j) = jobs.iter_mut().find(|j| j.id == id && j.state == "queued") {
            j.now = true;
            self.queued.notify_all();
        }
    }

    /// Queues the theme of a set of films (`youtube:<id>`), unless it is queued or there already.
    pub fn enqueue_set_theme(&self, set: i64, name: &str, key: String, auto: bool) -> Result<Option<Job>> {
        if self.cfg.offline {
            return Err(AppError::Forbidden("the server runs in offline mode, so nothing is fetched from the internet".into()));
        }
        if source_url(&key).is_none() {
            return Err(AppError::bad(format!("\"{key}\" is not something that can be pulled")));
        }
        let have: Option<String> = self
            .db
            .get()?
            .query_row("SELECT origin FROM set_themes WHERE tmdb_id=?1 AND path IS NOT NULL", [set], |r| r.get(0))
            .optional()?
            .flatten();
        if have.as_deref() == Some(key.as_str()) {
            return Ok(None);
        }
        let mut jobs = self.jobs.lock().unwrap();
        if jobs.iter().any(|j| j.set_tmdb == Some(set) && j.key == key && j.finished_at.is_none()) {
            return Ok(None);
        }
        let job = Job {
            id: self.next_id.fetch_add(1, Ordering::SeqCst),
            item_id: 0,
            item_title: name.to_string(),
            set_tmdb: Some(set),
            subject: None,
            film: None,
            what: "set-theme",
            key,
            name: "Theme".into(),
            extra_type: "theme".into(),
            state: "queued",
            auto,
            now: false,
            percent: 0.0,
            error: None,
            created_at: now(),
            finished_at: None,
        };
        jobs.push(job.clone());
        self.queued.notify_all();
        Ok(Some(job))
    }

    /// The downloads for one set of films.
    pub fn set_jobs(&self, set: i64) -> Vec<Job> {
        self.jobs.lock().unwrap().iter().filter(|j| j.set_tmdb == Some(set)).cloned().collect()
    }

    /// Queues the theme (`what` = `theme`) or a video (`trailer`, `interview`, `documentary`) of a studio's or
    /// person's page, unless it is queued or there already. `label` names it on the page; `film` is the film a
    /// trailer is of.
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_subject(
        &self,
        subject: (&str, i64),
        name: &str,
        what: &str,
        key: String,
        label: &str,
        film: Option<i64>,
        auto: bool,
    ) -> Result<Option<Job>> {
        if self.cfg.offline {
            return Err(AppError::Forbidden("the server runs in offline mode, so nothing is fetched from the internet".into()));
        }
        if source_url(&key).is_none() {
            return Err(AppError::bad(format!("\"{key}\" is not something that can be pulled")));
        }
        let (kind, tmdb) = subject;
        let have: Option<i64> = self
            .db
            .get()?
            .query_row("SELECT id FROM subject_media WHERE kind=?1 AND tmdb_id=?2 AND origin=?3", params![kind, tmdb, key], |r| r.get(0))
            .optional()?;
        if have.is_some() {
            return Ok(None);
        }
        let mut jobs = self.jobs.lock().unwrap();
        let mine = |j: &Job| j.subject.as_ref().is_some_and(|(k, t)| k == kind && *t == tmdb);
        if jobs.iter().any(|j| mine(j) && j.key == key && j.finished_at.is_none()) {
            return Ok(None);
        }
        let job = Job {
            id: self.next_id.fetch_add(1, Ordering::SeqCst),
            item_id: 0,
            item_title: name.to_string(),
            set_tmdb: None,
            subject: Some((kind.to_string(), tmdb)),
            film,
            what: if what == "theme" { "subject-theme" } else { "subject-video" },
            key,
            name: label.to_string(),
            extra_type: what.to_string(),
            state: "queued",
            auto,
            now: false,
            percent: 0.0,
            error: None,
            created_at: now(),
            finished_at: None,
        };
        jobs.push(job.clone());
        self.queued.notify_all();
        Ok(Some(job))
    }

    /// The downloads for one studio's or person's page.
    pub fn subject_jobs(&self, kind: &str, tmdb: i64) -> Vec<Job> {
        self.jobs.lock().unwrap().iter().filter(|j| j.subject.as_ref().is_some_and(|(k, t)| k == kind && *t == tmdb)).cloned().collect()
    }

    fn update(&self, id: u64, f: impl FnOnce(&mut Job)) {
        if let Some(j) = self.jobs.lock().unwrap().iter_mut().find(|j| j.id == id) {
            f(j);
        }
    }

    /// Waits for the job whose turn it is and gives it, marked as running (see `next_in_line`).
    fn take_next(&self, only_now: bool) -> Job {
        let mut jobs = self.jobs.lock().unwrap();
        loop {
            if let Some(next) = next_in_line(&jobs, only_now) {
                jobs[next].state = "running";
                return jobs[next].clone();
            }
            jobs = self.queued.wait(jobs).unwrap();
        }
    }

    /// A job as it is now. A look at a film's trailer becomes the pinned film's own download when the film is pinned
    /// while it comes down: the worker that took it finds that out here.
    fn as_now(&self, job: &Job) -> Job {
        self.jobs.lock().unwrap().iter().find(|j| j.id == job.id).cloned().unwrap_or_else(|| job.clone())
    }

    /// A title that is gone (a pin taken away, or gone into its film): what waits for it leaves the queue and what
    /// was done for it is no longer listed, so that a title given its number later is not shown another's. The one
    /// being downloaded is left to finish; it finds no title to join.
    pub fn forget(&self, item: i64) {
        if item > 0 {
            self.jobs.lock().unwrap().retain(|j| j.item_id != item || j.state == "running");
        }
    }

    /// Takes jobs that still wait out of the queue. The one being downloaded is left to finish.
    pub fn cancel(&self, ids: &[u64]) -> usize {
        let mut jobs = self.jobs.lock().unwrap();
        let mut stopped = 0;
        for j in jobs.iter_mut().filter(|j| j.state == "queued" && ids.contains(&j.id)) {
            j.state = "stopped";
            j.finished_at = Some(now());
            stopped += 1;
        }
        stopped
    }

    fn run(&self, job: Job) {
        let id = job.id;
        let result = self.download(&job);
        let _ = std::fs::remove_dir_all(self.work_dir(id));
        let job = self.as_now(&job);
        match result {
            Ok(()) => {
                tracing::info!("pulled {} \"{}\" for {}", job.what, job.name, job.item_title);
                self.update(id, |j| {
                    j.state = "done";
                    j.percent = 100.0;
                    j.finished_at = Some(now());
                });
                // A title's own: not a set's or a page's, and not a look at a film the library does not have.
                if job.item_id > 0 && job.set_tmdb.is_none() && job.subject.is_none() {
                    let payload = self.db.get().map(|c| crate::api::items::item_event(&c, job.item_id)).unwrap_or(Value::Null);
                    self.events.emit("item.updated", payload);
                }
            }
            Err(e) => {
                let message = e.message();
                tracing::warn!("could not pull {} \"{}\" for {}: {message}", job.what, job.name, job.item_title);
                self.update(id, |j| {
                    j.state = "failed";
                    j.error = Some(message);
                    j.finished_at = Some(now());
                });
            }
        }
    }

    fn work_dir(&self, id: u64) -> PathBuf {
        self.cfg.cache_dir().join("pull").join(id.to_string())
    }

    fn download(&self, job: &Job) -> Result<()> {
        let url = source_url(&job.key).ok_or_else(|| AppError::bad("not a source the server downloads from"))?;
        let work = self.work_dir(job.id);
        let _ = std::fs::remove_dir_all(&work);
        std::fs::create_dir_all(&work)?;
        let theme = matches!(job.what, "theme" | "set-theme" | "subject-theme");

        let mut cmd = Command::new(&self.cfg.ytdlp);
        cmd.args([
            "--ignore-config",
            "--no-playlist",
            "--newline",
            "--no-colors",
            "--no-mtime",
            "--socket-timeout",
            "30",
            "--retries",
            "3",
        ]);
        cmd.args(["--max-filesize", "4G", "--cache-dir"]).arg(self.cfg.cache_dir().join("yt-dlp"));
        if let Some(dir) = self.cfg.ffmpeg.parent().filter(|d| d.is_absolute()) {
            cmd.arg("--ffmpeg-location").arg(dir);
        }
        if theme {
            cmd.args(["-f", "ba[ext=m4a]/ba/b", "-x", "--audio-format", "m4a"]);
            cmd.arg("-o").arg(work.join("theme.%(ext)s"));
        } else {
            // H.264 with AAC in MP4 whenever the site has it: that plays everywhere without converting.
            let h = MAX_HEIGHT;
            cmd.arg("-f")
                .arg(format!("bv*[height<={h}][vcodec^=avc1]+ba[ext=m4a]/b[height<={h}][ext=mp4]/bv*[height<={h}]+ba/b[height<={h}]/b"));
            cmd.args(["--merge-output-format", "mp4"]);
            cmd.arg("-o").arg(work.join("video.%(ext)s"));
        }
        // The operator's own options (a JavaScript runtime, a proxy…) come last, so they win.
        cmd.args(&self.cfg.ytdlp_args);
        cmd.arg("--").arg(&url);
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(target_os = "linux")]
        // SAFETY: prctl is async-signal-safe; the download stops if the server dies.
        unsafe {
            use std::os::unix::process::CommandExt;
            cmd.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                Ok(())
            });
        }
        let mut child = crate::os::start_std(&mut cmd).map_err(|e| {
            AppError::unavailable(format!("yt-dlp could not be started ({e}); install it on the server to pull extras and music"))
        })?;

        // Stop a download that hangs.
        let done = Arc::new(AtomicBool::new(false));
        let (flag, pid) = (done.clone(), child.id());
        std::thread::spawn(move || {
            let started = Instant::now();
            while !flag.load(Ordering::SeqCst) {
                if started.elapsed() > JOB_TIMEOUT {
                    // Our own child, not waited for yet.
                    crate::os::kill(pid);
                    return;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        });
        let errors = child.stderr.take().map(|stderr| {
            std::thread::spawn(move || {
                let mut text = String::new();
                let _ = BufReader::new(stderr).take(64 * 1024).read_to_string(&mut text);
                text
            })
        });
        if let Some(stdout) = child.stdout.take() {
            for line in BufReader::new(stdout).lines().map_while(|l| l.ok()) {
                // "[download]  42.3% of ~12.34MiB at …"
                let percent = line
                    .strip_prefix("[download]")
                    .and_then(|l| l.trim_start().split('%').next())
                    .and_then(|p| p.trim().parse::<f32>().ok());
                if let Some(p) = percent {
                    self.update(job.id, |j| j.percent = p.clamp(0.0, 99.0));
                }
            }
        }
        let status = child.wait();
        done.store(true, Ordering::SeqCst);
        let errors = errors.and_then(|t| t.join().ok()).unwrap_or_default();
        if !status.is_ok_and(|s| s.success()) {
            let line =
                errors.lines().rev().find(|l| l.starts_with("ERROR")).or_else(|| errors.lines().rev().find(|l| !l.trim().is_empty()));
            let reason: String =
                line.unwrap_or("the download stopped without saying why").trim_start_matches("ERROR:").trim().chars().take(300).collect();
            return Err(AppError::unavailable(reason));
        }

        // Whatever the downloader left behind is the result.
        let produced = std::fs::read_dir(&work)?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && !matches!(crate::scan::names::ext_of(p).as_str(), "part" | "ytdl" | "json" | "tmp"))
            .max_by_key(|p| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0))
            .ok_or_else(|| AppError::unavailable("the download finished but produced no file"))?;
        let ext = crate::scan::names::ext_of(&produced);
        let safe_key = job.key.replace(':', "-");
        // A page's video, and a trailer pulled for a look, play as they are on every screen: H.264 and AAC in MP4,
        // converted here once if they came otherwise.
        let plain = matches!(job.what, "subject-video" | "look");
        let produced = if plain { self.plain_mp4(&produced, &work)? } else { produced };
        let ext = if plain { "mp4".to_string() } else { ext };
        // A look is kept, or is the pinned film's own by now: nobody pins the film between the one and the other
        // (`adopt_look` waits here, and then finds the trailer kept).
        let mut looks = (job.what == "look").then(|| self.looks.lock().unwrap());
        let job = &self.as_now(job);
        if let ("look", Some(tmdb), Some(looks)) = (job.what, job.film, looks.as_mut()) {
            let dir = self.cfg.cache_dir().join("looks");
            std::fs::create_dir_all(&dir)?;
            let dest = dir.join(format!("{tmdb}-{safe_key}.{ext}"));
            if std::fs::rename(&produced, &dest).is_err() {
                std::fs::copy(&produced, &dest)?;
            }
            if let Some(old) = looks.insert(
                tmdb,
                Looked {
                    key: job.key.clone(),
                    name: job.name.clone(),
                    title: job.item_title.clone(),
                    path: dest.clone(),
                    at: Instant::now(),
                },
            ) {
                if old.path != dest {
                    let _ = std::fs::remove_file(old.path);
                }
            }
            keep_few(looks);
            return Ok(());
        }
        let dir = match (&job.subject, job.set_tmdb) {
            (Some((kind, tmdb)), _) => crate::subjects::folder(&self.cfg, kind, *tmdb),
            (None, Some(set)) => crate::sets::folder(&self.cfg, set),
            (None, None) => self.cfg.meta_dir().join("items").join(job.item_id.to_string()).join(if theme { "music" } else { "extras" }),
        };
        std::fs::create_dir_all(&dir)?;
        let dest = match &job.subject {
            Some(_) => dir.join(format!("{}-{safe_key}.{ext}", job.extra_type)),
            None => dir.join(format!("{safe_key}.{ext}")),
        };
        if std::fs::rename(&produced, &dest).is_err() {
            std::fs::copy(&produced, &dest)?; // the cache may live on another disk
        }
        match (&job.subject, job.set_tmdb) {
            (Some((kind, tmdb)), _) => self.record_subject(kind, *tmdb, job, &dest),
            (None, Some(set)) => self.record_set_theme(set, job, &dest),
            (None, None) => self.record(job.item_id, job.what == "theme", &job.extra_type, &job.name, &job.key, &dest),
        }
    }

    /// Where the look at the trailer of a film the library does not have stands; where no trailer of it is there or
    /// on its way, its download is started: ahead of every other, beside whatever is coming down (see the module's
    /// first lines). A download that failed is tried again after two minutes. `video` is the trailer, as TMDB lists it.
    pub fn look_at(&self, tmdb: i64, title: &str, video: &VideoRef) -> Result<Look> {
        if self.cfg.offline {
            return Err(AppError::Forbidden("the server runs in offline mode, so nothing is fetched from the internet".into()));
        }
        if source_url(&video.key).is_none() {
            return Err(AppError::bad(format!("\"{}\" is not something that can be pulled", video.key)));
        }
        let looks = self.looks.lock().unwrap();
        if let Some(l) = looks.get(&tmdb).filter(|l| l.path.is_file()) {
            return Ok(Look { state: "ready", percent: 100.0, name: l.name.clone(), key: l.key.clone(), error: None });
        }
        let mut jobs = self.jobs.lock().unwrap();
        if let Some(j) = jobs.iter().rev().find(|j| j.what == "look" && j.film == Some(tmdb)) {
            let again = j.finished_at.is_some_and(|at| j.state != "failed" || now() - at >= LOOK_AGAIN_AFTER);
            if !again {
                return Ok(Look { state: j.state, percent: j.percent, name: j.name.clone(), key: j.key.clone(), error: j.error.clone() });
            }
        }
        jobs.push(Job {
            id: self.next_id.fetch_add(1, Ordering::SeqCst),
            item_id: 0,
            item_title: title.to_string(),
            set_tmdb: None,
            subject: None,
            film: Some(tmdb),
            what: "look",
            key: video.key.clone(),
            name: video.name.clone(),
            extra_type: "trailer".into(),
            state: "queued",
            auto: false,
            now: true,
            percent: 0.0,
            error: None,
            created_at: now(),
            finished_at: None,
        });
        self.queued.notify_all();
        Ok(Look { state: "queued", percent: 0.0, name: video.name.clone(), key: video.key.clone(), error: None })
    }

    /// The trailer pulled for a look at a film, once it is there.
    pub fn look_file(&self, tmdb: i64) -> Option<PathBuf> {
        self.looks.lock().unwrap().get(&tmdb).map(|l| l.path.clone()).filter(|p| p.is_file())
    }

    /// What TMDB calls the trailer pulled for a look, and the title it is of.
    pub fn look_words(&self, tmdb: i64) -> (Option<String>, Option<String>) {
        match self.looks.lock().unwrap().get(&tmdb) {
            Some(l) => (Some(l.name.clone()), Some(l.title.clone())),
            None => (None, None),
        }
    }

    /// Nobody looks at the film any more: its trailer, where it still waits for its turn, is not pulled. One that is
    /// coming down is left to finish, and is there for the next look. Gives how many waited.
    pub fn look_away(&self, tmdb: i64) -> usize {
        let waiting: Vec<u64> = self
            .jobs
            .lock()
            .unwrap()
            .iter()
            .filter(|j| j.what == "look" && j.film == Some(tmdb) && j.state == "queued")
            .map(|j| j.id)
            .collect();
        self.cancel(&waiting)
    }

    /// A film that was looked at is pinned as `item`: the trailer pulled for the look is the pinned title's own from
    /// here on, there at once and not pulled a second time (the look keeps its copy, which may be playing). One
    /// still on its way arrives as the title's. Gives whether there was one.
    pub fn adopt_look(&self, tmdb: i64, item: i64) -> Result<bool> {
        let looks = self.looks.lock().unwrap();
        if let Some(l) = looks.get(&tmdb).filter(|l| l.path.is_file()) {
            let dir = self.cfg.meta_dir().join("items").join(item.to_string()).join("extras");
            std::fs::create_dir_all(&dir)?;
            let dest = dir.join(format!("{}.mp4", l.key.replace(':', "-")));
            if !dest.exists() && std::fs::hard_link(&l.path, &dest).is_err() {
                std::fs::copy(&l.path, &dest)?; // the cache may live on another disk
            }
            self.record(item, false, "trailer", &l.name, &l.key, &dest)?;
            return Ok(true);
        }
        let mut jobs = self.jobs.lock().unwrap();
        let on_its_way = jobs.iter_mut().find(|j| j.what == "look" && j.film == Some(tmdb) && j.finished_at.is_none());
        Ok(match on_its_way {
            Some(j) => {
                j.what = "video";
                j.item_id = item;
                j.film = None;
                true
            }
            None => false,
        })
    }

    /// The video as H.264 with AAC in MP4: as it came when it was so already, else converted once.
    fn plain_mp4(&self, path: &Path, work: &Path) -> Result<PathBuf> {
        let probe = probe_file(&self.cfg.ffprobe, path).map_err(|e| AppError::unavailable(format!("the video cannot be read: {e}")))?;
        let h264 = probe.video.as_ref().is_some_and(|v| v.codec == "h264");
        let aac = probe.audio.iter().all(|a| a.codec == "aac");
        if h264 && aac && crate::scan::names::ext_of(path) == "mp4" {
            return Ok(path.to_path_buf());
        }
        let out = work.join("converted.mp4");
        let status = Command::new(&self.cfg.ffmpeg)
            .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y", "-i"])
            .arg(path)
            .args(["-map", "0:v:0", "-map", "0:a:0?", "-c:v", "libx264", "-preset", "veryfast", "-crf", "22", "-pix_fmt", "yuv420p"])
            .args(["-c:a", "aac", "-b:a", "160k", "-movflags", "+faststart"])
            .arg(&out)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| AppError::unavailable(format!("ffmpeg could not be started to convert the video ({e})")))?;
        if !status.success() || !out.is_file() {
            return Err(AppError::unavailable("the video could not be converted to play everywhere"));
        }
        Ok(out)
    }

    /// Keeps a page's downloaded theme or video. A new theme replaces the one there was.
    fn record_subject(&self, kind: &str, tmdb: i64, job: &Job, path: &Path) -> Result<()> {
        let duration = probe_file(&self.cfg.ffprobe, path).ok().map(|p| p.duration).filter(|d| *d > 0.0);
        let what = job.extra_type.as_str();
        let c = self.db.get()?;
        if what == "theme" {
            let old: Vec<(i64, String)> = {
                let mut stmt = c.prepare("SELECT id, path FROM subject_media WHERE kind=?1 AND tmdb_id=?2 AND what='theme'")?;
                let rows = stmt.query_map(params![kind, tmdb], |r| Ok((r.get(0)?, r.get(1)?)))?;
                rows.collect::<rusqlite::Result<_>>()?
            };
            for (id, old) in old.into_iter().filter(|(_, p)| Path::new(p) != path) {
                c.execute("DELETE FROM subject_media WHERE id=?1", [id])?;
                if Path::new(&old).starts_with(self.cfg.meta_dir()) {
                    let _ = std::fs::remove_file(old);
                }
            }
        }
        let ord: i64 = c.query_row(
            "SELECT COALESCE(MAX(ord), -1) + 1 FROM subject_media WHERE kind=?1 AND tmdb_id=?2 AND what=?3",
            params![kind, tmdb, what],
            |r| r.get(0),
        )?;
        c.execute(
            "INSERT INTO subject_media(kind, tmdb_id, what, label, path, origin, film, duration, ord, added_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(path) DO UPDATE SET label=excluded.label, origin=excluded.origin, film=excluded.film, duration=excluded.duration",
            params![kind, tmdb, what, job.name, path_str(path), job.key, job.film, duration, ord, now()],
        )?;
        Ok(())
    }

    /// Keeps a set's downloaded theme as the set's; the one it replaces is removed.
    fn record_set_theme(&self, set: i64, job: &Job, path: &Path) -> Result<()> {
        let c = self.db.get()?;
        let old: Option<String> = c.query_row("SELECT path FROM set_themes WHERE tmdb_id=?1", [set], |r| r.get(0)).optional()?.flatten();
        c.execute(
            "INSERT INTO set_themes(tmdb_id, path, origin, checked_at) VALUES(?1, ?2, ?3, ?4)
             ON CONFLICT(tmdb_id) DO UPDATE SET path=excluded.path, origin=excluded.origin, checked_at=excluded.checked_at",
            params![set, path_str(path), job.key, now()],
        )?;
        if let Some(old) = old.filter(|o| Path::new(o) != path && Path::new(o).starts_with(self.cfg.meta_dir())) {
            let _ = std::fs::remove_file(old);
        }
        Ok(())
    }

    /// Adds the downloaded file to the title, analysed and ready to play: its theme, or an extra of the kind and
    /// name given, come from `key`.
    fn record(&self, item: i64, theme: bool, extra_type: &str, name: &str, key: &str, path: &Path) -> Result<()> {
        let meta = std::fs::metadata(path)?;
        let probe = probe_file(&self.cfg.ffprobe, path).ok().and_then(|p| serde_json::to_string(&p).ok());
        let (role, extra_type, label) =
            if theme { ("music", "theme", "Theme".to_string()) } else { ("extra", extra_type, name.to_string()) };
        let c = self.db.get()?;
        // The title may have been removed while the download ran.
        if c.query_row("SELECT 1 FROM items WHERE id=?1", [item], |_| Ok(())).optional()?.is_none() {
            let _ = std::fs::remove_file(path);
            return Err(AppError::not_found("the title was removed while its download ran"));
        }
        c.execute(
            "INSERT INTO files(item_id, path, size, mtime, role, extra_type, label, probed, probe, origin)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8, ?9)
             ON CONFLICT(path) DO UPDATE SET item_id=excluded.item_id, size=excluded.size, mtime=excluded.mtime, role=excluded.role,
               extra_type=excluded.extra_type, label=excluded.label, probed=1, probe=excluded.probe, origin=excluded.origin",
            params![item, path_str(path), meta.len() as i64, mtime_of(&meta), role, extra_type, label, probe, key],
        )?;
        Ok(())
    }

    /// Removes a pulled file again. Files found by a scan are never touched.
    pub fn remove(&self, file_id: i64) -> Result<i64> {
        let c = self.db.get()?;
        let (item, path, origin): (i64, String, Option<String>) = c
            .query_row("SELECT item_id, path, origin FROM files WHERE id=?1", [file_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()?
            .ok_or_else(|| AppError::not_found("file not found"))?;
        if origin.is_none() || !Path::new(&path).starts_with(self.cfg.meta_dir()) {
            return Err(AppError::bad("only extras and music pulled by the server can be removed here"));
        }
        c.execute("DELETE FROM files WHERE id=?1", [file_id])?;
        let _ = std::fs::remove_file(&path);
        Ok(item)
    }
}

/// Keeps the newest few looks, and none for long; the files of the others go.
fn keep_few(looks: &mut HashMap<i64, Looked>) {
    let mut gone: Vec<i64> =
        looks.iter().filter(|(_, l)| l.at.elapsed() > LOOK_KEPT_FOR || !l.path.is_file()).map(|(film, _)| *film).collect();
    let mut newest: Vec<(i64, Instant)> = looks.iter().filter(|(film, _)| !gone.contains(film)).map(|(film, l)| (*film, l.at)).collect();
    newest.sort_by_key(|(_, at)| std::cmp::Reverse(*at));
    gone.extend(newest.into_iter().skip(LOOKS_KEPT).map(|(film, _)| film));
    for film in gone {
        if let Some(l) = looks.remove(&film) {
            let _ = std::fs::remove_file(l.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn youtube_links() {
        for (url, id) in [
            ("https://www.youtube.com/watch?v=SLBACEP6LsI", "SLBACEP6LsI"),
            ("https://youtu.be/AeFwEnyMl8A", "AeFwEnyMl8A"),
            ("https://youtu.be/AeFwEnyMl8A?t=12", "AeFwEnyMl8A"),
            ("https://music.youtube.com/watch?list=x&v=ilfYnhXD-bE&t=3", "ilfYnhXD-bE"),
            ("http://youtube.com/watch?v=abc_DEF-123", "abc_DEF-123"),
        ] {
            assert_eq!(youtube_id(url).as_deref(), Some(id), "{url}");
        }
        for bad in [
            "",
            "https://example.com/watch?v=SLBACEP6LsI",
            "https://www.youtube.com.evil.example/watch?v=SLBACEP6LsI",
            "https://www.youtube.com/watch?v=short",
            "https://www.youtube.com/watch?v=SLBACEP6LsI;rm -rf",
            "https://www.youtube.com/watch?v=--exec=evil",
            "https://www.youtube.com/playlist?list=PL123",
            "file:///etc/passwd",
            "-o/tmp/x",
        ] {
            assert_eq!(youtube_id(bad), None, "{bad}");
        }
    }

    #[test]
    fn only_known_sources_reach_the_downloader() {
        assert_eq!(source_url("youtube:SLBACEP6LsI").as_deref(), Some("https://www.youtube.com/watch?v=SLBACEP6LsI"));
        assert_eq!(source_url("vimeo:123456789").as_deref(), Some("https://vimeo.com/123456789"));
        // An id may begin with dashes; it only ever travels inside the URL, after `--`.
        assert_eq!(source_url("youtube:--version12").as_deref(), Some("https://www.youtube.com/watch?v=--version12"));
        for bad in ["youtube:abc", "vimeo:12a", "vimeo:", "http://x", "other:SLBACEP6LsI", "youtube:SLBACEP6LsI&x"] {
            assert_eq!(source_url(bad), None, "{bad}");
        }
    }

    #[test]
    fn what_a_fetch_also_gets() {
        let answer = json!({ "results": [
            { "site": "YouTube", "key": "aaaaaaaaaaa", "type": "Clip", "name": "A scene", "official": true, "size": 1080, "iso_639_1": "en" },
            { "site": "YouTube", "key": "ccccccccccc", "type": "Trailer", "name": "Official Trailer", "official": true, "size": 1080, "iso_639_1": "en" },
            { "site": "YouTube", "key": "bbbbbbbbbbb", "type": "Trailer", "name": "Second trailer", "official": true, "size": 720, "iso_639_1": "en" },
            { "site": "Vimeo", "key": "1234567", "type": "Behind the Scenes", "name": "Making of", "official": true, "size": 720 },
        ]});
        let listing = Listing { videos: video_refs(&answer, "en-US"), theme: Some("youtube:ttttttttttt".into()), notes: Vec::new() };
        let got = |listing: &Listing, kinds: &[&str]| -> Vec<String> {
            pick(listing, &kinds.iter().map(|k| k.to_string()).collect::<Vec<_>>())
                .into_iter()
                .map(|w| format!("{} {}", w.what, w.key))
                .collect()
        };
        assert!(got(&listing, &[]).is_empty(), "nothing is chosen, nothing is downloaded");
        assert_eq!(got(&listing, &["trailer"]), ["video youtube:ccccccccccc"], "the one trailer that leads the list");
        assert_eq!(got(&listing, &["theme"]), ["theme youtube:ttttttttttt"]);
        assert_eq!(got(&listing, &["trailer", "theme"]), ["video youtube:ccccccccccc", "theme youtube:ttttttttttt"]);
        let all = ["video youtube:ccccccccccc", "video youtube:bbbbbbbbbbb", "video vimeo:1234567", "video youtube:aaaaaaaaaaa"];
        assert_eq!(got(&listing, &["extras"]), all, "every video TMDB lists, the trailers among them");
        assert_eq!(got(&listing, &["trailer", "extras"]), all);
        // A title TMDB has only a clip of has no trailer to get, and one without a theme song no theme.
        let bare = Listing { videos: listing.videos[3..].to_vec(), theme: None, notes: Vec::new() };
        assert!(got(&bare, &["trailer", "theme"]).is_empty());
        assert_eq!(got(&bare, &["extras", "theme"]), ["video youtube:aaaaaaaaaaa"]);
    }

    #[test]
    fn the_room_to_keep_free_is_a_whole_number_of_gigabytes() {
        assert_eq!(keep_free_value(&json!(20)).unwrap(), "20");
        assert_eq!(keep_free_value(&json!(" 0 ")).unwrap(), "0");
        for wrong in [json!(-1), json!(2.5), json!("plenty"), json!(true), json!(null), json!([5])] {
            assert!(keep_free_value(&wrong).is_err(), "{wrong}");
        }
        // The disk this test runs on has a size, and room on it is counted in bytes.
        let free = crate::util::free_space(&std::env::temp_dir()).unwrap();
        assert!(free > 0 && crate::util::free_space(std::path::Path::new("/no/such/folder")).is_none());
    }

    #[test]
    fn the_kinds_of_media_are_read_strictly() {
        assert_eq!(media_value(&json!(["theme", "trailer"])).unwrap(), "trailer,theme", "kept in one order whatever order they come in");
        assert_eq!(media_value(&json!("extras, Theme")).unwrap(), "extras,theme");
        assert_eq!(media_value(&json!([])).unwrap(), "");
        assert_eq!(media_value(&json!("")).unwrap(), "");
        assert_eq!(media_value(&Value::Null).unwrap(), "");
        assert!(media_value(&json!(["trailer", "posters"])).is_err());
        assert!(media_value(&json!(true)).is_err());
    }

    #[test]
    fn a_download_someone_chose_goes_before_a_run_over_the_library_and_one_wanted_at_once_before_both() {
        let job = |id: u64, auto: bool, state: &'static str| Job {
            id,
            item_id: 1,
            item_title: String::new(),
            set_tmdb: None,
            subject: None,
            film: None,
            what: "video",
            key: format!("youtube:{id:011}"),
            name: String::new(),
            extra_type: "trailer".into(),
            state,
            auto,
            now: false,
            percent: 0.0,
            error: None,
            created_at: 0,
            finished_at: None,
        };
        let turn = |jobs: &[Job]| next_in_line(jobs, false).map(|n| jobs[n].id);
        let at_once = |jobs: &[Job]| next_in_line(jobs, true).map(|n| jobs[n].id);
        let mut jobs =
            vec![job(1, true, "running"), job(2, true, "queued"), job(3, true, "queued"), job(4, false, "queued"), job(5, false, "queued")];
        assert_eq!(at_once(&jobs), None, "the worker kept free takes nothing that can wait");
        // A trailer someone is waiting for, queued last: first for either worker, though a download is under way.
        jobs.push(Job { now: true, ..job(6, false, "queued") });
        assert_eq!((turn(&jobs), at_once(&jobs)), (Some(6), Some(6)));
        jobs[5].state = "running";
        assert_eq!(at_once(&jobs), None);
        assert_eq!(turn(&jobs), Some(4), "chosen for a title: next, though it was queued last");
        jobs[3].state = "done";
        assert_eq!(turn(&jobs), Some(5));
        jobs[4].state = "failed";
        assert_eq!(turn(&jobs), Some(2), "then the run's own, in the order they were queued");
        jobs[1].state = "stopped";
        assert_eq!(turn(&jobs), Some(3));
        jobs[2].state = "running";
        assert_eq!(turn(&jobs), None);
    }

    #[test]
    fn the_newest_few_looks_are_kept_and_the_files_of_the_others_go() {
        let dir = tempfile::tempdir().unwrap();
        let mut looks = HashMap::new();
        let started = Instant::now();
        for film in 0..(LOOKS_KEPT as i64 + 3) {
            let path = dir.path().join(format!("{film}.mp4"));
            std::fs::write(&path, b"trailer").unwrap();
            // Each a little newer than the one before.
            let at = started + Duration::from_millis(film as u64);
            looks.insert(film, Looked { key: format!("youtube:{film:011}"), name: "Trailer".into(), title: String::new(), path, at });
        }
        // One whose file is gone is no look any more.
        std::fs::remove_file(dir.path().join("5.mp4")).unwrap();
        keep_few(&mut looks);
        let mut kept: Vec<i64> = looks.keys().copied().collect();
        kept.sort_unstable();
        assert_eq!(kept, vec![2, 3, 4, 6, 7, 8, 9, 10], "the eight newest that are there");
        assert!(!dir.path().join("0.mp4").exists() && !dir.path().join("1.mp4").exists() && dir.path().join("10.mp4").exists());
    }

    #[test]
    fn tmdb_videos_are_ranked() {
        let answer = json!({ "results": [
            { "site": "YouTube", "key": "aaaaaaaaaaa", "type": "Clip", "name": "A scene", "official": true, "size": 1080, "iso_639_1": "en" },
            { "site": "YouTube", "key": "bbbbbbbbbbb", "type": "Trailer", "name": "Fan cut", "official": false, "size": 2160, "iso_639_1": "en" },
            { "site": "YouTube", "key": "ccccccccccc", "type": "Trailer", "name": "Official Trailer", "official": true, "size": 1080, "iso_639_1": "en", "published_at": "2010-09-30T10:00:00.000Z" },
            { "site": "YouTube", "key": "ddddddddddd", "type": "Trailer", "name": "Трейлер", "official": true, "size": 1080, "iso_639_1": "ru" },
            { "site": "Vimeo", "key": "1234567", "type": "Behind the Scenes", "name": "Making of\u{7}", "official": true, "size": 720 },
            { "site": "YouTube", "key": "../../etc", "type": "Trailer", "name": "bad key" },
            { "site": "Dailymotion", "key": "x8abcde", "type": "Trailer", "name": "unsupported site" },
            { "site": "YouTube", "key": "eeeeeeeeeee", "type": "Bloopers", "name": "" },
        ]});
        let list = video_refs(&answer, "en-US");
        let keys: Vec<&str> = list.iter().map(|v| v.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "youtube:ccccccccccc",
                "youtube:bbbbbbbbbbb",
                "youtube:ddddddddddd",
                "vimeo:1234567",
                "youtube:aaaaaaaaaaa",
                "youtube:eeeeeeeeeee"
            ]
        );
        assert_eq!(list[0].published.as_deref(), Some("2010-09-30"));
        assert_eq!((list[3].extra_type, list[3].name.as_str()), ("behindthescenes", "Making of"));
        assert_eq!((list[5].extra_type, list[5].name.as_str()), ("other", "Bloopers"));
        // For a title in Russian its Russian trailer comes first, whoever uploaded it; then the English ones, the official one ahead.
        let ru: Vec<String> = video_refs(&answer, "ru-RU").into_iter().take(3).map(|v| v.key).collect();
        assert_eq!(ru, ["youtube:ddddddddddd", "youtube:ccccccccccc", "youtube:bbbbbbbbbbb"]);
    }
}
