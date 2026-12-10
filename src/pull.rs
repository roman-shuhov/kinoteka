//! Pulling extras (trailers, featurettes…) and theme music for one title.
//!
//! Like everything that touches the internet, this runs only when a person
//! asks for it on a title. What exists is looked up at TMDB (videos, needs
//! the TMDB key) and in ThemerrDB, an open theme-song database kept on
//! GitHub. The files themselves come from YouTube or Vimeo through `yt-dlp`,
//! a separate program the server starts. Everything pulled is stored in the
//! data folder and plays without internet from then on.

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
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

/// Longest a single download may take before it is stopped.
const JOB_TIMEOUT: Duration = Duration::from_secs(40 * 60);
const MAX_HEIGHT: u32 = 1080;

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
    pub item_id: i64,
    pub item_title: String,
    /// `video` or `theme`
    pub what: &'static str,
    pub key: String,
    pub name: String,
    pub extra_type: String,
    /// `queued`, `running`, `done` or `failed`
    pub state: &'static str,
    pub percent: f32,
    pub error: Option<String>,
    pub created_at: i64,
    pub finished_at: Option<i64>,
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
    queue: Mutex<mpsc::Sender<u64>>,
    listings: Mutex<HashMap<i64, (Instant, Arc<Listing>)>>,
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
        let (tx, rx) = mpsc::channel::<u64>();
        // Half-finished downloads from before a restart are of no use.
        let _ = std::fs::remove_dir_all(cfg.cache_dir().join("pull"));
        let mgr = Arc::new(PullManager {
            cfg,
            db,
            events,
            jobs: Mutex::new(Vec::new()),
            next_id: AtomicU64::new(1),
            queue: Mutex::new(tx),
            listings: Mutex::new(HashMap::new()),
        });
        let worker = mgr.clone();
        // One download at a time: polite to the far end and to the home connection.
        std::thread::Builder::new()
            .name("pull".into())
            .spawn(move || {
                for id in rx {
                    worker.run(id);
                }
            })
            .expect("pull thread");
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
        let mut out = Listing::default();
        if info.tmdb_id.is_none() && info.imdb_id.is_none() {
            return Err(AppError::bad("fetch the details first, so the server knows which title this is"));
        }
        // Trailers in the language the title is named in (or the one Settings fix), then English ones.
        let language = crate::lang::for_title(&crate::lang::stored(&self.db), &info.path, &info.title).tag;
        match (info.tmdb_id, Tmdb::from_settings(&self.cfg, &self.db).map(|t| t.in_language(&language))) {
            (Some(id), Ok(tmdb)) => match tmdb.videos(info.kind, id) {
                Ok(answer) => out.videos = video_refs(&answer, &tmdb.lang),
                Err(e) => out.notes.push(format!("Trailers and extras could not be listed: {}", e.message())),
            },
            (None, _) => out.notes.push("Fetch the details first to list trailers and extras.".into()),
            (_, Err(_)) => out.notes.push("Add your TMDB key in Settings to list trailers and extras.".into()),
        }
        match theme_lookup(&self.cfg, info.kind, info.tmdb_id, info.imdb_id.as_deref()) {
            Ok(Some(id)) => out.theme = Some(format!("youtube:{id}")),
            Ok(None) => {}
            Err(e) => out.notes.push(format!("Theme music could not be looked up: {}", e.message())),
        }
        let out = Arc::new(out);
        let mut cache = self.listings.lock().unwrap();
        if cache.len() > 500 {
            cache.clear();
        }
        cache.insert(item_id, (Instant::now(), out.clone()));
        Ok(out)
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

    /// Queues downloads; things already on disk or already queued are skipped.
    pub fn enqueue(&self, item_id: i64, wanted: Vec<Wanted>) -> Result<Vec<Job>> {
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
                what: w.what,
                key: w.key,
                name: w.name,
                extra_type: w.extra_type,
                state: "queued",
                percent: 0.0,
                error: None,
                created_at: now(),
                finished_at: None,
            };
            let _ = self.queue.lock().unwrap().send(job.id);
            added.push(job.clone());
            jobs.push(job);
        }
        Ok(added)
    }

    fn update(&self, id: u64, f: impl FnOnce(&mut Job)) {
        if let Some(j) = self.jobs.lock().unwrap().iter_mut().find(|j| j.id == id) {
            f(j);
        }
    }

    fn run(&self, id: u64) {
        let Some(job) = self.jobs.lock().unwrap().iter().find(|j| j.id == id).cloned() else { return };
        self.update(id, |j| j.state = "running");
        let result = self.download(&job);
        let _ = std::fs::remove_dir_all(self.work_dir(id));
        match result {
            Ok(()) => {
                tracing::info!("pulled {} \"{}\" for {}", job.what, job.name, job.item_title);
                self.update(id, |j| {
                    j.state = "done";
                    j.percent = 100.0;
                    j.finished_at = Some(now());
                });
                let payload = self.db.get().map(|c| crate::api::items::item_event(&c, job.item_id)).unwrap_or(Value::Null);
                self.events.emit("item.updated", payload);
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
        let theme = job.what == "theme";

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
        let mut child = cmd.spawn().map_err(|e| {
            AppError::unavailable(format!("yt-dlp could not be started ({e}); install it on the server to pull extras and music"))
        })?;

        // Stop a download that hangs.
        let done = Arc::new(AtomicBool::new(false));
        let (flag, pid) = (done.clone(), child.id() as i32);
        std::thread::spawn(move || {
            let started = Instant::now();
            while !flag.load(Ordering::SeqCst) {
                if started.elapsed() > JOB_TIMEOUT {
                    // SAFETY: signalling our own child process.
                    unsafe { libc::kill(pid, libc::SIGKILL) };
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
        let dir = self.cfg.meta_dir().join("items").join(job.item_id.to_string()).join(if theme { "music" } else { "extras" });
        std::fs::create_dir_all(&dir)?;
        let dest = dir.join(format!("{safe_key}.{ext}"));
        if std::fs::rename(&produced, &dest).is_err() {
            std::fs::copy(&produced, &dest)?; // the cache may live on another disk
        }
        self.record(job, &dest)
    }

    /// Adds the downloaded file to the title, analysed and ready to play.
    fn record(&self, job: &Job, path: &Path) -> Result<()> {
        let meta = std::fs::metadata(path)?;
        let probe = probe_file(&self.cfg.ffprobe, path).ok().and_then(|p| serde_json::to_string(&p).ok());
        let (role, extra_type, label) = if job.what == "theme" {
            ("music", "theme", "Theme".to_string())
        } else {
            ("extra", job.extra_type.as_str(), job.name.clone())
        };
        let c = self.db.get()?;
        // The title may have been removed while the download ran.
        if c.query_row("SELECT 1 FROM items WHERE id=?1", [job.item_id], |_| Ok(())).optional()?.is_none() {
            let _ = std::fs::remove_file(path);
            return Err(AppError::not_found("the title was removed while its download ran"));
        }
        c.execute(
            "INSERT INTO files(item_id, path, size, mtime, role, extra_type, label, probed, probe, origin)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8, ?9)
             ON CONFLICT(path) DO UPDATE SET item_id=excluded.item_id, size=excluded.size, mtime=excluded.mtime, role=excluded.role,
               extra_type=excluded.extra_type, label=excluded.label, probed=1, probe=excluded.probe, origin=excluded.origin",
            params![job.item_id, path_str(path), meta.len() as i64, mtime_of(&meta), role, extra_type, label, probe, job.key],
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
