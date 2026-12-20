//! Recording programmes.
//!
//! One press on a programme in the guide is all it takes: the server writes down what to record, and from then on
//! looks after it by itself. It starts a minute before the programme and ends three minutes after it (guides are
//! never exact), fetches the channel with an ffmpeg of its own and copies everything it sends, every sound track
//! included, untouched. If the channel drops out, it is fetched again and the recording goes on in a new piece; if
//! the server is restarted in the middle, the recording is taken up again when it is back. At the end the pieces
//! are joined into one Matroska file, which a film player can jump around in.
//!
//! Recordings are files in a folder of their own, and that folder is a library like any other: what is recorded
//! is found by the scan, gets its still and its place in "Recorded", and plays the way every film does. Until then
//! the recording is listed as what it is: due, being recorded, or failed, with the reason.

use super::stream::{input_args, reason, Input};
use super::{channel, check_online, programme, programme_at, Channel};
use crate::api::App;
use crate::db::Db;
use crate::error::{AppError, Result};
use crate::util::{now, search_key, sort_key};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::process::Child;

/// Recording begins this long before a programme is due, and goes on this long after it, unless the owner says
/// otherwise (`live.record_early_seconds`, `live.record_late_seconds`): guides and channels' clocks are rarely exact.
pub const LEAD: i64 = 60;
pub const TAIL: i64 = 180;
/// The most either of them may be set to.
pub const MOST_PADDING: i64 = 3600;
/// The longest a recording may be asked to last.
const LONGEST: i64 = 12 * 3600;
/// The most recordings that wait to be made at once.
const MOST_DUE: i64 = 500;
/// After a channel dropped out of a recording, how long until it is fetched again.
const AGAIN_AFTER: Duration = Duration::from_secs(5);
/// A recording that came to less than this has nothing in it: a transport stream's tables and not a second of
/// sound. (A radio channel sends ten times as much in a second.)
const NOTHING: u64 = 8 * 1024;
/// The name of the library recordings are kept in, as it is made. The owner may rename it.
pub const LIBRARY: &str = "Recorded";

#[derive(Default)]
pub struct Dvr {
    /// Rings when something was asked for, so it is seen to at once and not at the next look.
    wake: tokio::sync::Notify,
    /// Recordings in progress that someone asked to end now and keep, or to end and throw away.
    stop: Mutex<HashSet<i64>>,
    discard: Mutex<HashSet<i64>>,
    /// Recordings whose pieces are being joined.
    saving: Mutex<HashSet<i64>>,
    /// The server is stopping: what is being recorded lets its channel go now, to be taken up again when the server
    /// starts. Rung back once that is done.
    closing: std::sync::atomic::AtomicBool,
    closed: tokio::sync::Notify,
}

impl Dvr {
    /// Lets every channel being recorded go, before the server stops. A recorder left to the very end would still
    /// be writing when a server started again in its place began the next piece of the same recording.
    /// Has what was asked for seen to at once.
    pub fn wake(&self) {
        self.wake.notify_one();
    }

    pub async fn close(&self) {
        self.closing.store(true, std::sync::atomic::Ordering::SeqCst);
        self.wake.notify_one();
        let _ = tokio::time::timeout(Duration::from_secs(8), self.closed.notified()).await;
    }
}

/// One row of what is to be recorded, is being recorded, or was.
#[derive(Debug, Clone)]
struct Recording {
    id: i64,
    channel_id: Option<i64>,
    channel_name: String,
    title: String,
    description: Option<String>,
    start: i64,
    stop: i64,
    state: String,
    note: Option<String>,
    parts: u32,
}

const COLUMNS: &str = "id, channel_id, channel_name, title, description, start, stop, state, note, parts";

fn recording(r: &rusqlite::Row) -> rusqlite::Result<Recording> {
    Ok(Recording {
        id: r.get(0)?,
        channel_id: r.get(1)?,
        channel_name: r.get(2)?,
        title: r.get(3)?,
        description: r.get(4)?,
        start: r.get(5)?,
        stop: r.get(6)?,
        state: r.get(7)?,
        note: r.get(8)?,
        parts: r.get(9)?,
    })
}

// ───────────────────────────── where recordings are kept ─────────────────────────────

/// Reads a value for one of the two settings: a whole number of seconds, up to an hour.
pub fn padding_value(text: &str) -> Result<String> {
    match text.trim().parse::<i64>() {
        Ok(seconds) if (0..=MOST_PADDING).contains(&seconds) => Ok(seconds.to_string()),
        _ => Err(AppError::bad("how early a recording starts and how late it ends is a number of seconds, up to 3600")),
    }
}

/// How long before a programme its recording starts, and how long after it the recording goes on.
pub fn padding(db: &Db) -> (i64, i64) {
    let read = |key: &str, default: i64| {
        db.setting(key).and_then(|v| v.trim().parse::<i64>().ok()).filter(|s| (0..=MOST_PADDING).contains(s)).unwrap_or(default)
    };
    (read("live.record_early_seconds", LEAD), read("live.record_late_seconds", TAIL))
}

/// The folder recordings are written to: the one the owner chose, else `recordings` in the data folder.
pub fn folder(app: &App) -> PathBuf {
    app.db
        .setting("live.recordings_dir")
        .filter(|d| !d.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| app.cfg.data_dir.join("recordings"))
}

/// The library recordings are kept in, when there is one.
pub fn library_id(db: &Db, c: &Connection) -> Option<i64> {
    let id: i64 = db.setting("live.recordings_library")?.parse().ok()?;
    c.query_row("SELECT id FROM libraries WHERE id=?1", [id], |r| r.get(0)).optional().ok().flatten()
}

/// Makes sure there is a folder to record into and a library that shows it, and says which. The library is made
/// the first time something is to be recorded, as a library of home videos: its titles are whatever was recorded,
/// and no film database is asked about them.
pub fn ensure_library(app: &App) -> Result<(i64, PathBuf)> {
    let dir = folder(app);
    std::fs::create_dir_all(&dir)
        .map_err(|e| AppError::unavailable(format!("the folder for recordings, {}, cannot be made: {e}", dir.display())))?;
    let dir = crate::os::real_path(&dir).unwrap_or(dir);
    let c = app.db.get()?;
    let shown = crate::util::path_str(&dir);
    if let Some(id) = library_id(&app.db, &c) {
        // The owner chose another folder since: the library shows that one too, and keeps what it had.
        let paths: String = c.query_row("SELECT paths FROM libraries WHERE id=?1", [id], |r| r.get(0))?;
        let mut paths: Vec<String> = serde_json::from_str(&paths).unwrap_or_default();
        if !paths.contains(&shown) {
            paths.push(shown);
            c.execute("UPDATE libraries SET paths=?2 WHERE id=?1", params![id, serde_json::to_string(&paths)?])?;
            app.scanner.rewatch();
        }
        return Ok((id, dir));
    }
    // Named in the language chosen for the menus, where one was chosen: a name is data and is not translated later.
    let name = if app.db.setting_or("ui.language", "auto") == "ru" { "Записи" } else { LIBRARY };
    c.execute(
        "INSERT INTO libraries(name, kind, paths, created_at) VALUES(?1, 'homevideos', ?2, ?3)",
        params![name, serde_json::to_string(&[&shown])?, now()],
    )?;
    let id = c.last_insert_rowid();
    drop(c);
    app.db.set_setting("live.recordings_library", &id.to_string())?;
    app.scanner.rewatch();
    app.scanner.request(id);
    tracing::info!("live television: recordings are kept in {} and shown as the library \"{name}\"", dir.display());
    Ok((id, dir))
}

/// A name as it may stand in a file's name: without what file systems refuse, and not too long.
pub(crate) fn file_name(text: &str) -> String {
    let clean: String = text
        .chars()
        .map(|c| if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { ' ' } else { c })
        .collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut clean = clean.trim_matches(|c: char| c == '.' || c == ' ').to_string();
    while clean.len() > 120 {
        clean.pop();
    }
    if clean.is_empty() {
        "Recording".into()
    } else {
        clean.trim_end().to_string()
    }
}

/// A moment by the server's own clock, for a file's name: `2026-12-14 21.30`.
pub(crate) fn local_stamp(at: i64) -> String {
    match crate::os::local_time(at) {
        Some(t) => format!("{:04}-{:02}-{:02} {:02}.{:02}", t.year, t.month, t.day, t.hour, t.minute),
        None => crate::util::day_of(at),
    }
}

/// Where a recording ends up: a folder for its channel, and a file named for the programme and when it was on.
/// A name that is taken gets a number.
fn final_path(dir: &Path, rec: &Recording, ext: &str) -> PathBuf {
    let folder = dir.join(file_name(&rec.channel_name));
    let base = format!("{} ({})", file_name(&rec.title), local_stamp(rec.start));
    (1..)
        .map(|n| folder.join(if n == 1 { format!("{base}.{ext}") } else { format!("{base} {n}.{ext}") }))
        .find(|p| !p.exists())
        .expect("some name is free")
}

/// Where a recording's pieces are kept until they are joined: a folder the scan passes over.
fn work_dir(dir: &Path, id: i64) -> PathBuf {
    dir.join(".recording").join(id.to_string())
}

// ───────────────────────────── asking for recordings ─────────────────────────────

fn told(c: &Connection, r: &rusqlite::Row) -> rusqlite::Result<Value> {
    let (id, channel, state): (i64, Option<i64>, String) = (r.get(0)?, r.get(1)?, r.get(9)?);
    let path: Option<String> = r.get(11)?;
    // The title it became in the library, once the scan has seen its file and it has been given the programme's name
    // (until then the library calls it by its file's name).
    let filed: Option<i64> = r.get(16)?;
    let series: Option<i64> = r.get(17)?;
    let item: Option<i64> = match &path {
        // Filed into a show: the episode it became there.
        Some(_) if state == "moved" => filed,
        Some(path) if state == "recorded" => c
            .query_row(
                "SELECT f.item_id FROM files f JOIN live_recordings r ON r.item_id=f.item_id WHERE f.path=?1 AND r.id=?2",
                params![path, id],
                |r| r.get(0),
            )
            .optional()?,
        _ => None,
    };
    let logo: bool = match channel {
        Some(ch) => c
            .query_row("SELECT logo IS NOT NULL OR guide_logo IS NOT NULL FROM live_channels WHERE id=?1", [ch], |r| r.get(0))
            .optional()?
            .unwrap_or(false),
        None => false,
    };
    Ok(json!({
        "id": id,
        "channel": channel,
        "channel_name": r.get::<_, String>(2)?,
        "logo": channel.filter(|_| logo).map(|ch| format!("/api/v1/live/channels/{ch}/logo")),
        "title": r.get::<_, String>(3)?,
        "subtitle": r.get::<_, Option<String>>(4)?,
        "description": r.get::<_, Option<String>>(5)?,
        "category": r.get::<_, Option<String>>(6)?,
        "start": r.get::<_, i64>(7)?,
        "stop": r.get::<_, i64>(8)?,
        "state": state,
        "note": r.get::<_, Option<String>>(10)?,
        "size": r.get::<_, Option<i64>>(12)?,
        "duration": r.get::<_, Option<f64>>(13)?,
        "item": item,
        "thumb": item.map(|item| format!("/api/v1/items/{item}/thumb")),
        // Its file is not where it was written: deleted by hand, or on a disk that is not there just now.
        "missing": matches!(state.as_str(), "recorded" | "moved") && path.as_deref().is_some_and(|p| !Path::new(p).exists()),
        "series": series,
        "created_at": r.get::<_, i64>(14)?,
        "finished_at": r.get::<_, Option<i64>>(15)?,
    }))
}

const TOLD: &str = "id, channel_id, channel_name, title, subtitle, description, category, start, stop, state, note, path, size, duration, created_at, finished_at, item_id, series_id";

pub(crate) fn one(c: &Connection, id: i64) -> Result<Value> {
    c.query_row(&format!("SELECT {TOLD} FROM live_recordings WHERE id=?1"), [id], |r| told(c, r))
        .optional()?
        .ok_or_else(|| AppError::not_found("no such recording"))
}

/// Everything that is to be recorded, is being recorded or was: what is in progress first, then what is due,
/// soonest first, then what is done or failed, newest first.
pub fn list(app: &App) -> Result<Value> {
    let c = app.db.get()?;
    let mut stmt = c.prepare(&format!(
        "SELECT {TOLD} FROM live_recordings WHERE state<>'moved' OR series_id IS NOT NULL
         ORDER BY CASE state WHEN 'recording' THEN 0 WHEN 'saving' THEN 0 WHEN 'scheduled' THEN 1 ELSE 2 END,
                  CASE WHEN state='scheduled' THEN start ELSE -start END, id"
    ))?;
    let recordings: Vec<Value> = stmt.query_map([], |r| told(&c, r))?.collect::<rusqlite::Result<_>>()?;
    let dir = folder(app);
    let (lead, tail) = padding(&app.db);
    Ok(json!({
        "recordings": recordings,
        "library": library_id(&app.db, &c),
        "folder": crate::util::path_str(&dir),
        "free_bytes": crate::util::free_space(if dir.exists() { &dir } else { &app.cfg.data_dir }),
        "lead": lead,
        "tail": tail,
        "at": now(),
    }))
}

/// Writes down a programme to record: the one that starts at `start` on a channel, the one that is on now, or,
/// where the guide says nothing, the next `minutes` of the channel. Asked for twice, it is recorded once.
pub fn schedule(app: &App, channel_id: i64, start: Option<i64>, minutes: Option<i64>) -> Result<Value> {
    check_online(&app.cfg)?;
    let at = now();
    let (ch, listed) = {
        let c = app.db.get()?;
        let ch = channel(&c, channel_id)?;
        let listed = match (start, minutes) {
            (Some(start), _) => {
                Some(programme(&c, &ch, start)?.ok_or_else(|| AppError::not_found("the guide has no such programme (any more)"))?)
            }
            (None, Some(_)) => None,
            (None, None) => Some(programme_at(&c, &ch, at)?.ok_or_else(|| {
                AppError::bad("the guide does not say what this channel shows now: say for how many minutes to record it")
            })?),
        };
        (ch, listed)
    };
    let (title, subtitle, description, category, start, stop) = match listed {
        Some(p) => (p.title, p.subtitle, p.description, p.category, p.start, p.stop),
        None => {
            let minutes = minutes.unwrap_or(60);
            if !(1..=LONGEST / 60).contains(&minutes) {
                return Err(AppError::bad("a recording lasts from one minute to twelve hours"));
            }
            (ch.name.clone(), None, None, None, at, at + minutes * 60)
        }
    };
    if stop <= at {
        return Err(AppError::bad("this programme is over: only what is on now or still to come can be recorded"));
    }
    if stop - start.max(at) > LONGEST {
        return Err(AppError::bad("a recording lasts twelve hours at most"));
    }
    // The folder and its library are there from the first press, so that what is due can be seen where it will be.
    ensure_library(app)?;
    let c = app.db.get()?;
    let pending = "state IN ('scheduled', 'recording', 'saving')";
    if let Some(id) = c
        .query_row(&format!("SELECT id FROM live_recordings WHERE channel_id=?1 AND start=?2 AND {pending}"), params![ch.id, start], |r| {
            r.get::<_, i64>(0)
        })
        .optional()?
    {
        return one(&c, id);
    }
    if c.query_row("SELECT COUNT(*) FROM live_recordings WHERE state='scheduled'", [], |r| r.get::<_, i64>(0))? >= MOST_DUE {
        return Err(AppError::bad("too many recordings are waiting already"));
    }
    c.execute(
        "INSERT INTO live_recordings(channel_id, channel_name, title, subtitle, description, category, start, stop, state, created_at)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'scheduled', ?9)",
        params![ch.id, ch.name, title, subtitle, description, category, start, stop, at],
    )?;
    let id = c.last_insert_rowid();
    app.live.dvr.wake.notify_one();
    one(&c, id)
}

/// Ends a recording in progress now and keeps what there is of it.
pub fn stop(app: &App, id: i64) -> Result<()> {
    let c = app.db.get()?;
    let state: String = c
        .query_row("SELECT state FROM live_recordings WHERE id=?1", [id], |r| r.get(0))
        .optional()?
        .ok_or_else(|| AppError::not_found("no such recording"))?;
    if state != "recording" {
        return Err(AppError::bad("this recording is not in progress"));
    }
    app.live.dvr.stop.lock().unwrap().insert(id);
    app.live.dvr.wake.notify_one();
    Ok(())
}

/// Takes a recording away, whatever its state: one that is due is not made, one in progress is ended and thrown
/// away, one that is done is deleted from disk, one that failed is forgotten. The file is the server's own making,
/// in its own folder, so this needs no leave to delete the owner's files.
pub fn remove(app: &App, id: i64) -> Result<()> {
    let c = app.db.get()?;
    let (state, path): (String, Option<String>) = c
        .query_row("SELECT state, path FROM live_recordings WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?
        .ok_or_else(|| AppError::not_found("no such recording"))?;
    match state.as_str() {
        "moving" => return Err(AppError::bad("it is being moved just now: delete it once it is there")),
        // Whoever looks after recordings ends it and takes the row away with what was recorded so far.
        "recording" | "saving" => {
            app.live.dvr.discard.lock().unwrap().insert(id);
            app.live.dvr.wake.notify_one();
            return Ok(());
        }
        "recorded" => {
            if let Some(path) = path.map(PathBuf::from) {
                // Only ever a file under the recordings' own folder: what the row names is not taken on trust.
                let inside = crate::os::real_path(&folder(app))
                    .ok()
                    .zip(crate::os::real_path(&path).ok())
                    .is_some_and(|(dir, file)| file.starts_with(dir));
                if inside {
                    std::fs::remove_file(&path)
                        .map_err(|e| AppError::unavailable(format!("the recording's file could not be deleted: {e}")))?;
                    // A channel's folder that is empty now goes with its last recording.
                    if let Some(parent) = path.parent() {
                        let _ = std::fs::remove_dir(parent);
                    }
                }
                if let Some(library) = library_id(&app.db, &c) {
                    app.scanner.request(library);
                }
            }
        }
        // One a series wrote down, taken off by hand: that airing is not written down again.
        "scheduled" => super::series::skip(&c, id),
        _ => {}
    }
    c.execute("DELETE FROM live_recordings WHERE id=?1", [id])?;
    Ok(())
}

// ───────────────────────────── making recordings ─────────────────────────────

/// The command that records a channel for `seconds`: everything it sends, as it is, into one piece.
pub fn record_args(input: &Input, seconds: i64, piece: &Path) -> Vec<String> {
    let mut a = input_args(input);
    a.extend(
        [
            "-map",
            "0:v:0?",
            "-map",
            "0:a?",
            "-sn",
            "-dn",
            "-map_metadata",
            "-1",
            "-c",
            "copy",
            "-t",
            &seconds.max(1).to_string(),
            "-f",
            "mpegts",
        ]
        .map(String::from),
    );
    a.push(crate::util::path_str(piece));
    a
}

/// The command that joins a recording's pieces into one Matroska file, with what it is and when it was on written
/// into it. `list` names the pieces for ffmpeg when there are several.
pub fn join_args(pieces: &[PathBuf], list: &Path, rec_title: &str, description: Option<&str>, start: i64, out: &Path) -> Vec<String> {
    let mut a: Vec<String> = ["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-fflags", "+genpts"].map(String::from).to_vec();
    match pieces {
        [only] => a.extend(["-i".to_string(), crate::util::path_str(only)]),
        _ => a.extend(["-f", "concat", "-safe", "0", "-i", &crate::util::path_str(list)].map(String::from)),
    }
    a.extend(["-map", "0:v?", "-map", "0:a?", "-c", "copy", "-avoid_negative_ts", "make_zero"].map(String::from));
    let day = crate::util::day_of(start);
    let t = start.rem_euclid(86_400);
    a.extend(["-metadata".to_string(), format!("title={rec_title}")]);
    a.extend(["-metadata".to_string(), format!("creation_time={day}T{:02}:{:02}:{:02}Z", t / 3600, t / 60 % 60, t % 60)]);
    if let Some(description) = description.filter(|d| !d.is_empty()) {
        a.extend(["-metadata".to_string(), format!("description={description}")]);
    }
    a.extend(["-f".to_string(), "matroska".to_string(), crate::util::path_str(out)]);
    a
}

/// The list ffmpeg joins pieces by: one line each, by name, as they lie beside the list.
fn concat_list(pieces: &[PathBuf]) -> String {
    pieces.iter().filter_map(|p| p.file_name()).map(|name| format!("file '{}'\n", name.to_string_lossy().replace('\'', "'\\''"))).collect()
}

/// The pieces of a recording that are there, in order, and what they weigh together.
fn pieces_of(work: &Path) -> (Vec<PathBuf>, u64) {
    let mut found: Vec<(u32, PathBuf, u64)> = std::fs::read_dir(work)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    let n: u32 = name.strip_prefix("part-")?.strip_suffix(".ts")?.parse().ok()?;
                    let size = e.metadata().ok()?.len();
                    (size > 0).then(|| (n, e.path(), size))
                })
                .collect()
        })
        .unwrap_or_default();
    found.sort();
    let size = found.iter().map(|(_, _, size)| size).sum();
    (found.into_iter().map(|(_, path, _)| path).collect(), size)
}

/// A recording being made: the ffmpeg that fetches the channel, and the piece it writes.
struct Active {
    child: Child,
    stderr: Arc<Mutex<String>>,
}

fn set_state(db: &Db, id: i64, state: &str, note: Option<&str>) {
    if let Ok(c) = db.get() {
        let _ = c.execute(
            "UPDATE live_recordings SET state=?2, note=COALESCE(?3, note), finished_at=CASE WHEN ?2 IN ('recorded', 'failed') THEN ?4 ELSE finished_at END WHERE id=?1",
            params![id, state, note, now()],
        );
    }
}

/// Runs every one of these to its end, side by side.
async fn all_at_once(all: Vec<impl std::future::Future<Output = ()> + Send + 'static>) {
    let handles: Vec<_> = all.into_iter().map(tokio::spawn).collect();
    for handle in handles {
        let _ = handle.await;
    }
}

async fn end_gently(mut child: Child) {
    if let Some(pid) = child.id() {
        // A child of ours that has not been waited for. Asked to stop, ffmpeg writes out what it still holds.
        crate::os::ask_to_stop(pid);
    }
    if tokio::time::timeout(Duration::from_secs(4), child.wait()).await.is_err() {
        crate::os::stop(&mut child);
        let _ = child.wait().await;
    }
}

/// Starts fetching a channel into the next piece of a recording, until the recording is due to end.
async fn begin_piece(app: &Arc<App>, rec: &Recording, ch: &Channel, dir: &Path, tail: i64) -> std::result::Result<Active, String> {
    let work = work_dir(dir, rec.id);
    tokio::fs::create_dir_all(&work).await.map_err(|e| format!("the folder for recordings cannot be written to: {e}"))?;
    let piece = work.join(format!("part-{}.ts", rec.parts));
    let args = record_args(&Input::of(ch), rec.stop + tail - now(), &piece);
    tracing::debug!("ffmpeg {}", super::stream::loggable(&args));
    let mut cmd = tokio::process::Command::new(&app.cfg.ffmpeg);
    cmd.args(&args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).kill_on_drop(true);
    #[cfg(target_os = "linux")]
    // SAFETY: prctl is async-signal-safe; it has the kernel stop ffmpeg if the server dies without cleaning up.
    unsafe {
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            Ok(())
        });
    }
    let mut child = crate::os::start(&mut cmd).map_err(|e| format!("cannot start ffmpeg: {e}"))?;
    let stderr = Arc::new(Mutex::new(String::new()));
    if let Some(mut err) = child.stderr.take() {
        let tail = stderr.clone();
        tokio::spawn(async move {
            let mut buf = [0u8; 2048];
            while let Ok(n) = err.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                let mut t = tail.lock().unwrap();
                t.push_str(&String::from_utf8_lossy(&buf[..n]));
                if t.len() > 6000 {
                    let cut = (t.len() - 4000..t.len()).find(|i| t.is_char_boundary(*i)).unwrap_or(0);
                    *t = t[cut..].to_string();
                }
            }
        });
    }
    let _ = crate::api::blocking(|| app.db.get().map(|c| c.execute("UPDATE live_recordings SET parts=parts+1 WHERE id=?1", [rec.id])));
    Ok(Active { child, stderr })
}

/// Joins a recording's pieces into its file and writes down how it ended. Runs for as long as copying the
/// recording once takes.
async fn save(app: Arc<App>, rec: Recording, dir: PathBuf, why_short: Option<String>) {
    let work = work_dir(&dir, rec.id);
    let outcome = join(&app, &rec, &dir, &work).await;
    let _ = tokio::fs::remove_dir_all(&work).await;
    app.live.dvr.saving.lock().unwrap().remove(&rec.id);
    if app.live.dvr.discard.lock().unwrap().remove(&rec.id) {
        // Thrown away while it was being saved.
        if let Ok((path, _, _)) = &outcome {
            let _ = tokio::fs::remove_file(path).await;
        }
        let _ = crate::api::blocking(|| app.db.get().map(|c| c.execute("DELETE FROM live_recordings WHERE id=?1", [rec.id])));
        return;
    }
    match outcome {
        Ok((path, size, duration)) => {
            // What was missed of it is said with it: a recording that is shorter than its programme says why.
            let wanted = (rec.stop - rec.start) as f64;
            // A piece of its own each time the channel was fetched again: between two, something is missing.
            let dropped = match rec.parts {
                0 | 1 => None,
                2 => Some("it has a gap, where the channel dropped out or the server was not running".to_string()),
                n => Some(format!("it has {} gaps, where the channel dropped out or the server was not running", n - 1)),
            };
            let note = match (why_short, dropped) {
                (Some(short), Some(dropped)) => Some(format!("{short}; {dropped}")),
                (short, dropped) => short.or(dropped),
            };
            let note = note.filter(|_| rec.parts > 1 || duration < wanted * 0.9);
            let _ = crate::api::blocking(|| -> Result<()> {
                app.db.get()?.execute(
                    "UPDATE live_recordings SET state='recorded', path=?2, size=?3, duration=?4, note=?5, finished_at=?6 WHERE id=?1",
                    params![rec.id, crate::util::path_str(&path), size as i64, duration, note, now()],
                )?;
                Ok(())
            });
            tracing::info!("live television: recorded \"{}\" from {} ({} MB)", rec.title, rec.channel_name, size / 1024 / 1024);
            app.events.emit("recording.finished", json!({ "id": rec.id, "title": rec.title, "channel": rec.channel_name, "path": crate::util::path_str(&path), "seconds": duration }));
            if let Some(library) = crate::api::blocking(|| app.db.get().ok().and_then(|c| library_id(&app.db, &c))) {
                app.scanner.request(library);
            }
            // A series' recording goes into its show.
            crate::api::blocking(|| super::series::file_away(&app, rec.id));
        }
        Err(why) => {
            let why = why_short.map(|short| format!("{short}; {why}")).unwrap_or(why);
            tracing::warn!("live television: \"{}\" from {} was not recorded: {why}", rec.title, rec.channel_name);
            crate::api::blocking(|| set_state(&app.db, rec.id, "failed", Some(&why)));
            app.events.emit("recording.failed", json!({ "id": rec.id, "title": rec.title, "channel": rec.channel_name, "reason": why }));
        }
    }
    app.live.dvr.wake.notify_one();
}

/// The joining itself: says where the file is, what it weighs and how long it runs.
async fn join(app: &Arc<App>, rec: &Recording, dir: &Path, work: &Path) -> std::result::Result<(PathBuf, u64, f64), String> {
    let work_owned = work.to_path_buf();
    let (pieces, size) = tokio::task::spawn_blocking(move || pieces_of(&work_owned)).await.map_err(|e| e.to_string())?;
    if size < NOTHING {
        return Err(rec.note.clone().unwrap_or_else(|| "nothing of the channel arrived".into()));
    }
    let list = work.join("pieces.txt");
    tokio::fs::write(&list, concat_list(&pieces)).await.map_err(|e| e.to_string())?;
    let joined = work.join("joined.mkv");
    let args = join_args(&pieces, &list, &rec.title, rec.description.as_deref(), rec.start, &joined);
    let mut cmd = tokio::process::Command::new(&app.cfg.ffmpeg);
    cmd.args(&args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).kill_on_drop(true);
    let done = crate::os::output(&mut cmd).await;
    let (rec2, dir2) = (rec.clone(), dir.to_path_buf());
    // Joined, it is a file that plays for as long as anything: what ffprobe says of it, not its size.
    let joined_ok = matches!(&done, Ok(out) if out.status.success()) && {
        let (ffprobe, probed) = (app.cfg.ffprobe.clone(), joined.clone());
        tokio::task::spawn_blocking(move || crate::scan::probe::probe_file(&ffprobe, &probed).is_ok_and(|p| p.duration > 0.0))
            .await
            .unwrap_or(false)
    };
    let from = if joined_ok {
        joined
    } else {
        // Whatever it is about this channel that will not go into Matroska: the pieces as they came play too.
        if let Ok(out) = &done {
            tracing::warn!(
                "live television: \"{}\" could not be joined into one file ({}); it is kept as it came",
                rec.title,
                reason(&String::from_utf8_lossy(&out.stderr))
            );
        }
        let whole = work.join("joined.ts");
        let (pieces2, whole2) = (pieces.clone(), whole.clone());
        tokio::task::spawn_blocking(move || -> std::io::Result<()> {
            let mut out = std::io::BufWriter::new(std::fs::File::create(&whole2)?);
            for piece in &pieces2 {
                std::io::copy(&mut std::fs::File::open(piece)?, &mut out)?;
            }
            Ok(())
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("the recording could not be written: {e}"))?;
        whole
    };
    let ext = if joined_ok { "mkv" } else { "ts" };
    let to = tokio::task::spawn_blocking(move || -> std::io::Result<PathBuf> {
        let to = final_path(&dir2, &rec2, ext);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::rename(&from, &to)?;
        Ok(to)
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("the recording could not be put in its place: {e}"))?;
    let (ffprobe, probed) = (app.cfg.ffprobe.clone(), to.clone());
    let duration =
        tokio::task::spawn_blocking(move || crate::scan::probe::probe_file(&ffprobe, &probed).map(|p| p.duration).unwrap_or(0.0))
            .await
            .unwrap_or(0.0);
    let size = tokio::fs::metadata(&to).await.map(|m| m.len()).unwrap_or(size);
    Ok((to, size, duration))
}

/// What the library calls a recording once its file has been scanned: the programme's own name, what the guide
/// said about it, and the channel, in place of the file's name. Held against later scans; a file that became
/// another title (its library was made again, say) is named again.
fn name_in_library(c: &Connection, at: i64) -> Result<usize> {
    let mut stmt = c.prepare(
        "SELECT r.id, f.item_id, r.title, r.description, r.channel_name FROM live_recordings r JOIN files f ON f.path=r.path
         WHERE r.state='recorded' AND f.item_id IS NOT NULL AND r.item_id IS NOT f.item_id",
    )?;
    let found: Vec<(i64, i64, String, Option<String>, String)> =
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?.collect::<rusqlite::Result<_>>()?;
    for (id, item, title, description, channel) in &found {
        c.execute(
            "UPDATE items SET title=?2, sort_title=?3, search=?4, overview=?5, studio=?6, updated_at=?7,
                              locks=json_patch(locks, '{\"title\":\"manual\",\"overview\":\"manual\",\"studio\":\"manual\"}')
             WHERE id=?1",
            params![item, title, sort_key(title), search_key(&[Some(title.as_str()), Some(channel.as_str())]), description, channel, at],
        )?;
        c.execute("UPDATE live_recordings SET item_id=?2 WHERE id=?1", params![id, item])?;
    }
    Ok(found.len())
}

/// Looks after every recording for as long as the server runs: starts what is due, fetches a channel again when
/// it drops out, ends what is over or was asked to end, and has the pieces joined. On an offline server there is
/// nothing to record.
pub async fn keep(app: Arc<App>) {
    let dvr = &app.live.dvr;
    if app.cfg.offline {
        // Nothing is ever recorded here, so there is never anything to let go of.
        dvr.closed.notify_one();
        return;
    }
    let mut active: HashMap<i64, Active> = HashMap::new();
    // Recordings whose channel dropped out, and when each is fetched again.
    let mut again: HashMap<i64, Instant> = HashMap::new();
    let mut first = true;
    // The moment the next recording is due, so that it begins on that second and not a round of this loop later.
    let mut next_due: Option<i64> = None;
    loop {
        if !first {
            let clock = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
            let wait = next_due.map_or(3.0, |due| (due as f64 - clock).clamp(0.05, 3.0));
            let _ = tokio::time::timeout(Duration::from_secs_f64(wait), dvr.wake.notified()).await;
        }
        first = false;
        if dvr.closing.load(std::sync::atomic::Ordering::SeqCst) {
            // Asked to stop, every recorder writes out what it holds, at the same time. Their recordings stay "in
            // progress": the next start takes each up again in a piece of its own.
            let children: Vec<Child> = active.drain().map(|(_, running)| running.child).collect();
            all_at_once(children.into_iter().map(end_gently).collect()).await;
            dvr.closed.notify_one();
            return;
        }
        let at = now();
        let (lead, tail) = crate::api::blocking(|| padding(&app.db));
        let rows = crate::api::blocking(|| -> Result<(Vec<Recording>, Option<i64>)> {
            let c = app.db.get()?;
            let _ = name_in_library(&c, at);
            let mut stmt = c.prepare(&format!(
                "SELECT {COLUMNS} FROM live_recordings WHERE state IN ('recording', 'saving') OR (state='scheduled' AND start<=?1) ORDER BY start, id"
            ))?;
            let rows = stmt.query_map([at + lead], recording)?.collect::<rusqlite::Result<_>>()?;
            let next: Option<i64> =
                c.query_row("SELECT MIN(start) FROM live_recordings WHERE state='scheduled' AND start>?1", [at + lead], |r| r.get(0))?;
            Ok((rows, next))
        });
        let Ok((rows, next)) = rows else { continue };
        next_due = next.map(|start| start - lead);
        if rows.is_empty() && active.is_empty() {
            continue;
        }
        let dir = folder(&app);
        // Nearly no room left: what is being recorded ends here, and nothing new begins.
        let keep_free = crate::api::blocking(|| crate::pull::keep_free_gb(&app.db)) * 1024 * 1024 * 1024;
        let full = keep_free > 0
            && crate::util::free_space(if dir.exists() { &dir } else { &app.cfg.data_dir }).is_some_and(|free| free < keep_free);
        const FULL: &str = "the disk recordings are kept on is nearly full";
        for rec in rows {
            let id = rec.id;
            let over = at >= rec.stop + tail;
            let discard = dvr.discard.lock().unwrap().contains(&id);
            if rec.state == "saving" {
                // A joining the server was stopped in the middle of is done again.
                if !discard && dvr.saving.lock().unwrap().insert(id) {
                    tokio::spawn(save(app.clone(), rec, dir.clone(), None));
                }
                continue;
            }
            if discard {
                if let Some(running) = active.remove(&id) {
                    end_gently(running.child).await;
                }
                again.remove(&id);
                dvr.discard.lock().unwrap().remove(&id);
                crate::os::remove_folder(&work_dir(&dir, id)).await;
                let _ = crate::api::blocking(|| app.db.get().map(|c| c.execute("DELETE FROM live_recordings WHERE id=?1", [id])));
                continue;
            }
            // How a recording in progress stands: its ffmpeg still runs, or has stopped.
            let mut stopped: Option<String> = None;
            if let Some(running) = active.get_mut(&id) {
                match running.child.try_wait() {
                    Ok(None) => {}
                    _ => {
                        stopped = Some(reason(&running.stderr.lock().unwrap()));
                        active.remove(&id);
                    }
                }
            }
            let asked_to_stop = dvr.stop.lock().unwrap().remove(&id);
            // ffmpeg ends a piece by the channel's own clock, which may be a few seconds ahead of the server's:
            // one that stops this close to the end has not dropped out, it is done.
            let done = stopped.is_some() && at >= rec.stop + tail - 20;
            if rec.state == "recording" && (over || done || asked_to_stop || full) {
                if let Some(running) = active.remove(&id) {
                    end_gently(running.child).await;
                }
                again.remove(&id);
                let why_short = if full && !over && !done && !asked_to_stop {
                    Some(format!("stopped early: {FULL}"))
                } else if asked_to_stop && !over && !done {
                    Some("stopped before the programme was over".to_string())
                } else {
                    None
                };
                crate::api::blocking(|| set_state(&app.db, id, "saving", None));
                dvr.saving.lock().unwrap().insert(id);
                tokio::spawn(save(app.clone(), rec, dir.clone(), why_short));
                continue;
            }
            if active.contains_key(&id) {
                continue;
            }
            if rec.state == "scheduled" && over {
                crate::api::blocking(|| set_state(&app.db, id, "failed", Some("the server was not running when it was on")));
                continue;
            }
            if full {
                if rec.state == "scheduled" {
                    crate::api::blocking(|| set_state(&app.db, id, "failed", Some(FULL)));
                }
                continue;
            }
            if let Some(why) = stopped {
                // The channel dropped out: it is fetched again in a moment, into a new piece.
                tracing::debug!("live television: recording \"{}\": {why}; fetching the channel again", rec.title);
                crate::api::blocking(|| set_state(&app.db, id, "recording", Some(&why)));
                again.insert(id, Instant::now() + AGAIN_AFTER);
                continue;
            }
            if again.get(&id).is_some_and(|when| Instant::now() < *when) {
                continue;
            }
            again.remove(&id);
            // Due, or to be taken up again: the channel as the playlist has it now.
            let found = crate::api::blocking(|| -> Result<Option<Channel>> {
                let c = app.db.get()?;
                Ok(match rec.channel_id {
                    Some(ch) => channel(&c, ch).ok(),
                    None => None,
                })
            });
            let ch = match found {
                Ok(Some(ch)) if super::may_fetch(&ch.source_url, &ch.url) => ch,
                Ok(Some(_)) => {
                    crate::api::blocking(|| {
                        set_state(
                            &app.db,
                            id,
                            "saving",
                            Some("the channel's address is on the home network, which only a playlist read from the home network may name"),
                        )
                    });
                    continue;
                }
                _ => {
                    // The channel left the playlist: what there is of the recording is kept.
                    crate::api::blocking(|| set_state(&app.db, id, "saving", Some("the channel is no longer in the playlist")));
                    continue;
                }
            };
            match begin_piece(&app, &rec, &ch, &dir, tail).await {
                Ok(running) => {
                    if rec.state == "scheduled" {
                        let _ = crate::api::blocking(|| {
                            app.db.get().map(|c| {
                                c.execute("UPDATE live_recordings SET state='recording', started_at=?2 WHERE id=?1", params![id, at])
                            })
                        });
                        tracing::info!("live television: recording \"{}\" from {}", rec.title, rec.channel_name);
                        app.events.emit(
                            "recording.started",
                            json!({ "id": id, "title": rec.title, "channel": rec.channel_name, "start": rec.start, "stop": rec.stop }),
                        );
                    }
                    active.insert(id, running);
                }
                Err(why) => crate::api::blocking(|| set_state(&app.db, id, "failed", Some(&why))),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(title: &str, channel: &str) -> Recording {
        Recording {
            id: 7,
            channel_id: Some(1),
            channel_name: channel.into(),
            title: title.into(),
            description: None,
            start: 1_797_260_400,
            stop: 1_797_262_200,
            state: "recording".into(),
            note: None,
            parts: 1,
        }
    }

    #[test]
    fn names_are_made_fit_for_files() {
        assert_eq!(file_name("Вечерние новости"), "Вечерние новости");
        assert_eq!(file_name("  Что? Где? Когда?: финал  "), "Что Где Когда финал");
        assert_eq!(file_name("AC/DC: Live <1991> | \"Monsters\"\\of*rock"), "AC DC Live 1991 Monsters of rock");
        assert_eq!(file_name("..hidden.. "), "hidden");
        assert_eq!(file_name("a\tb\nc\u{0}d"), "a b c d");
        assert_eq!(file_name(" /:*? "), "Recording");
        let long = file_name(&"Очень длинное название ".repeat(30));
        assert!(long.len() <= 120 && long.is_char_boundary(long.len()) && !long.ends_with(' '), "{}", long.len());
    }

    #[test]
    fn a_recording_is_put_in_its_channels_folder_under_its_own_name() {
        let tmp = tempfile::tempdir().unwrap();
        let r = rec("Что? Где? Когда?", "Первый канал HD");
        let first = final_path(tmp.path(), &r, "mkv");
        let name = first.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(first.parent().unwrap(), tmp.path().join("Первый канал HD"));
        // When it was on, by the server's own clock, whatever that is set to.
        assert!(
            name.starts_with("Что Где Когда (2026-12-1")
                && name.ends_with(").mkv")
                && name.len() == "Что Где Когда (2026-12-14 15.00).mkv".len(),
            "{name}"
        );
        // The same programme recorded again does not write over the first.
        std::fs::create_dir_all(first.parent().unwrap()).unwrap();
        std::fs::write(&first, b"x").unwrap();
        let second = final_path(tmp.path(), &r, "mkv");
        assert!(second != first && second.to_string_lossy().ends_with(") 2.mkv"), "{}", second.display());
        // The pieces wait where a scan does not look.
        assert_eq!(work_dir(tmp.path(), 7), tmp.path().join(".recording").join("7"));
    }

    #[test]
    fn a_channel_is_recorded_as_it_comes_and_its_pieces_are_joined_without_being_made_anew() {
        let input = Input { url: "http://tv.example/key/1.m3u8".into(), user_agent: None, referrer: None };
        let recorded = record_args(&input, 1980, Path::new("/rec/.recording/7/part-0.ts")).join(" ");
        assert!(
            recorded.starts_with("-hide_banner -loglevel error -nostdin -y -protocol_whitelist http,https,tcp,tls,crypto "),
            "{recorded}"
        );
        assert!(
            recorded.ends_with("-i http://tv.example/key/1.m3u8 -map 0:v:0? -map 0:a? -sn -dn -map_metadata -1 -c copy -t 1980 -f mpegts /rec/.recording/7/part-0.ts"),
            "{recorded}"
        );
        assert!(record_args(&input, -5, Path::new("/x.ts")).join(" ").contains("-t 1 -f mpegts"));

        let one = [PathBuf::from("/rec/.recording/7/part-0.ts")];
        let joined = join_args(
            &one,
            Path::new("/rec/.recording/7/pieces.txt"),
            "Вечерние новости",
            Some("Что случилось за день."),
            1_797_260_400,
            Path::new("/rec/.recording/7/joined.mkv"),
        );
        assert_eq!(
            joined,
            [
                "-hide_banner",
                "-loglevel",
                "error",
                "-nostdin",
                "-y",
                "-fflags",
                "+genpts",
                "-i",
                "/rec/.recording/7/part-0.ts",
                "-map",
                "0:v?",
                "-map",
                "0:a?",
                "-c",
                "copy",
                "-avoid_negative_ts",
                "make_zero",
                "-metadata",
                "title=Вечерние новости",
                "-metadata",
                "creation_time=2026-12-14T15:00:00Z",
                "-metadata",
                "description=Что случилось за день.",
                "-f",
                "matroska",
                "/rec/.recording/7/joined.mkv"
            ]
        );
        // Several pieces are joined by a list of their names; nothing is said of a description there is none of.
        let two = [PathBuf::from("/rec/.recording/7/part-0.ts"), PathBuf::from("/rec/.recording/7/part-1.ts")];
        let joined = join_args(&two, Path::new("/rec/.recording/7/pieces.txt"), "T", None, 0, Path::new("/o.mkv")).join(" ");
        assert!(
            joined.contains("-fflags +genpts -f concat -safe 0 -i /rec/.recording/7/pieces.txt -map 0:v?")
                && !joined.contains("description"),
            "{joined}"
        );
        assert_eq!(concat_list(&two), "file 'part-0.ts'\nfile 'part-1.ts'\n");
        assert_eq!(
            concat_list(&[PathBuf::from("/it's/part-0.ts"), PathBuf::from("/x/o'clock.ts")]),
            "file 'part-0.ts'\nfile 'o'\\''clock.ts'\n"
        );
    }

    #[test]
    fn the_pieces_of_a_recording_are_found_in_order() {
        let tmp = tempfile::tempdir().unwrap();
        for (name, bytes) in [
            ("part-10.ts", 30),
            ("part-2.ts", 20),
            ("part-0.ts", 10),
            ("part-3.ts", 0),
            ("pieces.txt", 5),
            ("part-x.ts", 5),
            ("joined.mkv", 5),
        ] {
            std::fs::write(tmp.path().join(name), vec![0u8; bytes]).unwrap();
        }
        let (pieces, size) = pieces_of(tmp.path());
        let names: Vec<String> = pieces.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        // By their numbers, not their names; an empty piece is none.
        assert_eq!((names, size), (vec!["part-0.ts".to_string(), "part-2.ts".to_string(), "part-10.ts".to_string()], 60));
        assert_eq!(pieces_of(&tmp.path().join("gone")), (vec![], 0));
    }

    #[test]
    fn a_recording_takes_the_programmes_name_in_the_library_once_its_file_is_scanned() {
        let tmp = tempfile::tempdir().unwrap();
        let db = Db::open(&tmp.path().join("kinoteka.db")).unwrap();
        let c = db.get().unwrap();
        c.execute_batch(
            "INSERT INTO libraries(id, name, kind, created_at) VALUES(1, 'Recorded', 'homevideos', 0);
             INSERT INTO items(id, library_id, kind, path, title, sort_title, search, added_at, updated_at)
               VALUES(5, 1, 'video', '/rec/First/News (2026-12-14 18.00).mkv', 'News (2026-12-14 18.00)', 'news (2026-12-14 18.00)', 'news', 0, 0);
             INSERT INTO files(id, item_id, path, size, mtime) VALUES(9, 5, '/rec/First/News (2026-12-14 18.00).mkv', 10, 0);
             INSERT INTO live_recordings(id, channel_name, title, description, start, stop, state, path, created_at)
               VALUES(3, 'First', 'Вечерние новости', 'Что случилось за день.', 100, 200, 'recorded', '/rec/First/News (2026-12-14 18.00).mkv', 0);
             INSERT INTO live_recordings(id, channel_name, title, start, stop, state, path, created_at)
               VALUES(4, 'First', 'Not scanned yet', 300, 400, 'recorded', '/rec/First/Other.mkv', 0);",
        )
        .unwrap();
        // Scanned, and not named yet: a client is not sent to a title that still has its file's name.
        assert_eq!(one(&c, 3).unwrap()["item"], Value::Null);
        assert_eq!(name_in_library(&c, 50).unwrap(), 1);
        let item: (String, String, String, Option<String>, Option<String>, String) = c
            .query_row("SELECT title, sort_title, search, overview, studio, locks FROM items WHERE id=5", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
            })
            .unwrap();
        assert_eq!((item.0.as_str(), item.1.as_str(), item.2.as_str()), ("Вечерние новости", "вечерние новости", "вечерние новости first"));
        assert_eq!((item.3.as_deref(), item.4.as_deref()), (Some("Что случилось за день."), Some("First")));
        // A later scan, which only knows the file's name, leaves these as they are.
        let locks: Value = serde_json::from_str(&item.5).unwrap();
        assert_eq!((locks["title"].as_str(), locks["overview"].as_str()), (Some("manual"), Some("manual")));
        // Done once: the recording knows its title now, and the other still waits for its scan.
        assert_eq!(name_in_library(&c, 60).unwrap(), 0);
        let linked: Vec<Option<i64>> =
            c.prepare("SELECT item_id FROM live_recordings ORDER BY id").unwrap().query_map([], |r| r.get(0)).unwrap().flatten().collect();
        assert_eq!(linked, [Some(5), None]);
        let told = one(&c, 3).unwrap();
        assert_eq!(
            (told["item"].as_i64(), told["thumb"].as_str(), told["state"].as_str()),
            (Some(5), Some("/api/v1/items/5/thumb"), Some("recorded"))
        );
        assert_eq!(one(&c, 4).unwrap()["item"], Value::Null);
        assert!(one(&c, 99).is_err());
        // Its library made again, the file is another title, which is named in its turn.
        c.execute_batch(
            "INSERT INTO libraries(id, name, kind, created_at) VALUES(2, 'Recorded', 'homevideos', 0);
             INSERT INTO items(id, library_id, kind, path, title, sort_title, search, added_at, updated_at)
               VALUES(6, 2, 'video', '/rec/First/News (2026-12-14 18.00).mkv', 'News (2026-12-14 18.00)', 'n', 'n', 0, 0);
             UPDATE files SET item_id=6 WHERE id=9;",
        )
        .unwrap();
        assert_eq!(one(&c, 3).unwrap()["item"], Value::Null);
        assert_eq!(name_in_library(&c, 70).unwrap(), 1);
        assert_eq!(c.query_row("SELECT title FROM items WHERE id=6", [], |r| r.get::<_, String>(0)).unwrap(), "Вечерние новости");
        assert_eq!(one(&c, 3).unwrap()["item"].as_i64(), Some(6));
    }
}
