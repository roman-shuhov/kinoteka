//! Saving a film of the provider's library into a library of films: one press on its page, and it is fetched as it
//! is (nothing converted: ffmpeg copies its picture and sound into one file), written into the library's folder as
//! `Title (Year)`, scanned, and given its details, trailer and extras like any film found there.
//!
//! One film is saved at a time: a subscription that lets one connection through at once is still watchable while
//! a film is saved. What is waiting is kept in the database, and taken up again after a restart.

use super::{link, relay, stream_of, Link};
use crate::api::App;
use crate::error::{AppError, Result};
use crate::util::now;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use tokio::io::AsyncBufReadExt;

/// Room left on the disk a film is saved to, besides the film itself.
const KEEP_FREE: u64 = 2 * 1024 * 1024 * 1024;
/// What a film is reckoned to weigh when the library does not say: two hours at 6 Mbit/s.
const GUESS: u64 = 6_000_000 / 8 * 7200;

#[derive(Default)]
pub struct Saver {
    wake: tokio::sync::Notify,
    /// Saves asked to stop.
    stop: Mutex<HashSet<i64>>,
}

impl Saver {
    pub fn wake(&self) {
        self.wake.notify_one();
    }
}

/// A save as a client is told of it.
fn told(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, i64>(0)?,
        "ref": r.get::<_, Option<i64>>(1)?,
        "title": r.get::<_, String>(2)?,
        "year": r.get::<_, Option<i64>>(3)?,
        "version": r.get::<_, Option<String>>(4)?,
        "state": r.get::<_, String>(5)?,
        "progress": r.get::<_, Option<f64>>(6)?,
        "bytes": r.get::<_, Option<i64>>(7)?,
        "item": r.get::<_, Option<i64>>(8)?,
        "error": r.get::<_, Option<String>>(9)?,
        "created_at": r.get::<_, i64>(10)?,
        "finished_at": r.get::<_, Option<i64>>(11)?,
        "library": r.get::<_, Option<String>>(12)?,
    }))
}

const SELECT: &str = "SELECT s.id, s.ref, s.title, s.year, s.version, s.state, s.progress, s.bytes, s.item_id, s.error, s.created_at,
                             s.finished_at, l.name FROM portal_saves s LEFT JOIN libraries l ON l.id=s.library_id";

/// The saves, newest first: what is being saved, what waits, and what was saved or failed lately.
pub fn list(c: &Connection) -> Result<Value> {
    let mut stmt = c.prepare(&format!("{SELECT} ORDER BY s.state IN ('saving', 'waiting') DESC, s.id DESC LIMIT 50"))?;
    let saves: Vec<Value> = stmt.query_map([], told)?.collect::<rusqlite::Result<_>>()?;
    Ok(json!({ "saves": saves }))
}

/// The latest save of a film of the provider's library, if it was ever saved.
pub fn of_film(c: &Connection, film: i64) -> Result<Option<Value>> {
    Ok(c.query_row(&format!("{SELECT} WHERE s.ref=?1 AND s.state<>'cancelled' ORDER BY s.id DESC LIMIT 1"), [film], told).optional()?)
}

/// The libraries of films a film can be saved into, the first by default: `(id, name, folder)`.
pub fn libraries(c: &Connection) -> Result<Vec<(i64, String, PathBuf)>> {
    let mut stmt = c.prepare("SELECT id, name, paths FROM libraries WHERE kind='movies' ORDER BY id")?;
    let rows: Vec<(i64, String, String)> =
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, name, paths)| {
            let folders: Vec<String> = serde_json::from_str(&paths).unwrap_or_default();
            folders.into_iter().map(PathBuf::from).find(|f| f.is_dir()).map(|folder| (id, name, folder))
        })
        .collect())
}

/// A title of a library of films that is plainly this film: the same name, in either alphabet it was given, and year.
/// A film pinned from the release calendar is not one: it has no film, and saving the film is what it waits for.
fn in_library(c: &Connection, title: &str, year: Option<i64>) -> Result<Option<i64>> {
    let Some(year) = year else { return Ok(None) };
    let name = crate::util::norm_title(title);
    let mut stmt = c.prepare(
        "SELECT i.id, i.title, i.original_title FROM items i JOIN libraries l ON l.id=i.library_id
         WHERE l.kind='movies' AND i.kind='movie' AND i.wanted=0 AND i.year BETWEEN ?1 - 1 AND ?1 + 1",
    )?;
    let rows: Vec<(i64, String, Option<String>)> =
        stmt.query_map([year], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
    Ok(rows
        .into_iter()
        .find(|(_, t, o)| crate::util::norm_title(t) == name || o.as_deref().is_some_and(|o| crate::util::norm_title(o) == name))
        .map(|(id, ..)| id))
}

/// `POST /portal/save`: a film of the provider's library, to be saved into a library of films. Answers the save,
/// waiting its turn; one already waiting or being saved is answered as it is.
pub fn ask(app: &App, film: i64, version: Option<&str>, library: Option<i64>) -> Result<Value> {
    super::check_online(&app.cfg)?;
    link(&app.db).ok_or_else(|| AppError::not_found("no provider's library has been set up"))?;
    let c = app.db.get()?;
    let known = super::known(&c, film)?.ok_or_else(|| AppError::not_found("no such film in the library"))?;
    if known["kind"] != "film" {
        return Err(AppError::bad("only a film is saved: open a series to choose an episode"));
    }
    if let Some(going) = c
        .query_row(
            &format!("{SELECT} WHERE s.ref=?1 AND s.state IN ('waiting', 'saving', 'placed') ORDER BY s.id DESC LIMIT 1"),
            [film],
            told,
        )
        .optional()?
    {
        return Ok(going);
    }
    let title = known["title"].as_str().unwrap_or("Film").to_string();
    let year = known["year"].as_i64();
    if let Some(item) = in_library(&c, &title, year)? {
        return Err(AppError::Conflict(format!("“{title}” is in your library already"), json!({ "item": item })));
    }
    let choices = libraries(&c)?;
    let (library, _, _) = match library {
        Some(wanted) => choices.into_iter().find(|(id, ..)| *id == wanted).ok_or_else(|| AppError::bad("no such library of films"))?,
        None => {
            choices.into_iter().next().ok_or_else(|| AppError::bad("there is no library of films to save it into: add one in Settings"))?
        }
    };
    c.execute(
        "INSERT INTO portal_saves(ref, title, year, version, library_id, state, created_at) VALUES(?1, ?2, ?3, ?4, ?5, 'waiting', ?6)",
        params![film, title, year, version, library, now()],
    )?;
    let id = c.last_insert_rowid();
    // Told as it stands now, waiting, before the saver is woken: woken first, it had now and then taken the save
    // up before the answer was read.
    let waiting = c.query_row(&format!("{SELECT} WHERE s.id=?1"), [id], told)?;
    app.portal.saver.wake();
    Ok(waiting)
}

/// `DELETE /portal/saves/{id}`: one that waits is not saved; one being saved stops, and what there is of it goes;
/// one that is done or failed is forgotten (a film saved stays in its library).
pub fn drop_save(app: &App, id: i64) -> Result<()> {
    let c = app.db.get()?;
    let state: String = c
        .query_row("SELECT state FROM portal_saves WHERE id=?1", [id], |r| r.get(0))
        .optional()?
        .ok_or_else(|| AppError::not_found("no such save"))?;
    match state.as_str() {
        "waiting" => {
            c.execute("UPDATE portal_saves SET state='cancelled', finished_at=?2 WHERE id=?1", params![id, now()])?;
        }
        "saving" => {
            app.portal.saver.stop.lock().unwrap().insert(id);
        }
        _ => {
            c.execute("DELETE FROM portal_saves WHERE id=?1", [id])?;
        }
    }
    Ok(())
}

/// A file's name for a film: `Title (Year).ext`, with what file systems refuse taken out, and a number added where
/// a file of that name is there already.
pub(crate) fn place_for(folder: &Path, title: &str, year: Option<i64>, ext: &str) -> PathBuf {
    let base = match year {
        Some(year) => format!("{} ({year})", crate::live::dvr::file_name(title)),
        None => crate::live::dvr::file_name(title),
    };
    let mut path = folder.join(format!("{base}.{ext}"));
    let mut n = 2;
    while path.exists() {
        path = folder.join(format!("{base} ({n}).{ext}"));
        n += 1;
    }
    path
}

/// What a save comes to: the file it became, or why not.
enum Outcome {
    Saved(PathBuf, u64),
    Stopped,
    Failed(String),
}

/// Saves one film: where it streams from now, its best variant, then ffmpeg copying it into one file beside the
/// library's other films.
async fn save_one(app: &Arc<App>, id: i64) -> Outcome {
    let row = {
        let Ok(c) = app.db.get() else { return Outcome::Failed("the database could not be opened".into()) };
        c.query_row("SELECT ref, title, year, version, library_id FROM portal_saves WHERE id=?1", [id], |r| {
            Ok((
                r.get::<_, Option<i64>>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<i64>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<i64>>(4)?,
            ))
        })
        .optional()
        .ok()
        .flatten()
    };
    let Some((Some(film), title, year, version, Some(library))) = row else {
        return Outcome::Failed("the film or the library it was to go into is gone".into());
    };
    let Some(Link { url: portal, key }) = link(&app.db) else { return Outcome::Failed("no provider's library has been set up".into()) };
    let Some(folder) =
        app.db.get().ok().and_then(|c| libraries(&c).ok()).and_then(|l| l.into_iter().find(|(lid, ..)| *lid == library)).map(|(.., f)| f)
    else {
        return Outcome::Failed("the library's folder cannot be found".into());
    };
    // Where it streams from now, its best variant where it is HLS, and what it is made of.
    let app2 = app.clone();
    let portal2 = portal.clone();
    let found = tokio::task::spawn_blocking(move || -> Result<(String, crate::scan::probe::Probe, String)> {
        let (url, _, _) = stream_of(&app2, film, version.as_deref())?;
        let (probe, format) = relay::probe_blocking(&app2, &portal2, &url)?;
        if relay::is_hls(&format) {
            if let Some(best) = relay::best_of(&portal2, &url) {
                if let Ok((probe, _)) = relay::probe_blocking(&app2, &portal2, &best.url) {
                    return Ok((best.url, probe, format));
                }
            }
        }
        Ok((url, probe, format))
    })
    .await;
    let (url, probe, format) = match found {
        Ok(Ok(found)) => found,
        Ok(Err(e)) => return Outcome::Failed(e.message()),
        Err(_) => return Outcome::Failed("the film could not be looked at".into()),
    };
    if probe.video.is_none() {
        return Outcome::Failed("the film has no picture".into());
    }
    // H.264 and AAC in MP4 stay MP4, which every browser plays as it is; anything else goes into Matroska, which
    // holds whatever it is.
    let plain = probe.video.as_ref().is_some_and(|v| v.codec == "h264") && probe.audio.iter().all(|a| a.codec == "aac");
    let mp4 = plain && (format.contains("mp4") || relay::is_hls(&format));
    let ext = if mp4 { "mp4" } else { "mkv" };
    let place = place_for(&folder, &title, year, ext);
    let name = place.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    // Written under a hidden name, which scans pass over, until it is whole.
    let part = folder.join(format!(".{name}.part"));
    let expected = if probe.bitrate > 0 && probe.duration > 0.0 { (probe.bitrate as f64 / 8.0 * probe.duration) as u64 } else { GUESS };
    if let Some(free) = crate::util::free_space(&folder) {
        if free < expected + KEEP_FREE {
            return Outcome::Failed(format!(
                "there is not room for it on the disk of {}: {} MB free, and it needs about {} MB",
                folder.display(),
                free / 1_048_576,
                (expected + KEEP_FREE) / 1_048_576
            ));
        }
    }
    if let Err(e) = std::fs::File::create(&part) {
        return Outcome::Failed(format!("the folder {} cannot be written to: {e}", folder.display()));
    }
    let mut args: Vec<String> = ["-nostdin", "-hide_banner", "-loglevel", "error", "-y"].iter().map(|s| s.to_string()).collect();
    args.extend(relay::input_args(true));
    args.extend(["-i".into(), url.clone(), "-map".into(), "0:v:0".into(), "-map".into(), "0:a?".into(), "-c".into(), "copy".into()]);
    args.extend(["-sn".into(), "-dn".into(), "-map_metadata".into(), "-1".into()]);
    if mp4 {
        // AAC as HLS carries it is written the way MP4 keeps it.
        args.extend(["-bsf:a".into(), "aac_adtstoasc".into(), "-movflags".into(), "+faststart".into(), "-f".into(), "mp4".into()]);
    } else {
        args.extend(["-f".into(), "matroska".into()]);
    }
    args.extend(["-metadata".into(), format!("title={title}")]);
    args.extend(["-progress".into(), "pipe:1".into(), "-nostats".into(), crate::util::path_str(&part)]);
    let mut cmd = tokio::process::Command::new(&app.cfg.ffmpeg);
    cmd.args(&args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let started = crate::os::start(&mut cmd);
    let mut child = match started {
        Ok(child) => child,
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            return Outcome::Failed(format!("ffmpeg could not be started: {e}"));
        }
    };
    let stderr = child.stderr.take();
    let said = Arc::new(Mutex::new(String::new()));
    let said2 = said.clone();
    let reader = tokio::spawn(async move {
        if let Some(stderr) = stderr {
            let mut lines = tokio::io::BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let mut kept = said2.lock().unwrap();
                if kept.len() < 4000 {
                    kept.push_str(&line);
                    kept.push('\n');
                }
            }
        }
    });
    let duration = probe.duration;
    let mut lines = tokio::io::BufReader::new(child.stdout.take().expect("piped")).lines();
    let mut last_told = 0i64;
    let status = loop {
        tokio::select! {
            line = lines.next_line() => match line {
                Ok(Some(line)) => {
                    if let Some(us) = line.strip_prefix("out_time_us=").and_then(|v| v.trim().parse::<f64>().ok()) {
                        let at = now();
                        if at != last_told && duration > 0.0 {
                            last_told = at;
                            let done = (us / 1_000_000.0 / duration).clamp(0.0, 0.999);
                            let bytes = std::fs::metadata(&part).map(|m| m.len() as i64).unwrap_or(0);
                            if let Ok(c) = app.db.get() {
                                let _ = c.execute("UPDATE portal_saves SET progress=?2, bytes=?3 WHERE id=?1", params![id, done, bytes]);
                            }
                        }
                    }
                }
                _ => break child.wait().await,
            },
            _ = tokio::time::sleep(std::time::Duration::from_millis(500)) => {
                if app.portal.saver.stop.lock().unwrap().remove(&id) {
                    crate::os::stop(&mut child);
                    let _ = child.wait().await;
                    let _ = std::fs::remove_file(&part);
                    return Outcome::Stopped;
                }
            }
        }
    };
    let _ = reader.await;
    let ok = matches!(status, Ok(s) if s.success());
    let size = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if !ok || size < 64 * 1024 {
        let _ = std::fs::remove_file(&part);
        let said = said.lock().unwrap().clone();
        let last = said.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("ffmpeg stopped without saying why").to_string();
        return Outcome::Failed(super::clean(&format!("the film could not be saved: {last}"), &key));
    }
    // The place may have been taken meanwhile: the name is found again.
    let place = if place.exists() { place_for(&folder, &title, year, ext) } else { place };
    if let Err(e) = std::fs::rename(&part, &place) {
        let _ = std::fs::remove_file(&part);
        return Outcome::Failed(format!("the saved film could not be put in its place: {e}"));
    }
    Outcome::Saved(place, size)
}

/// Saves what waits, one film at a time, for as long as the server runs. A save cut short by a restart starts over.
pub async fn keep_saving(app: Arc<App>) {
    if app.cfg.offline {
        return;
    }
    if let Ok(c) = app.db.get() {
        let _ = c.execute("UPDATE portal_saves SET state='waiting', progress=NULL, bytes=NULL WHERE state='saving'", []);
    }
    loop {
        let next: Option<i64> = app.db.get().ok().and_then(|c| {
            c.query_row("SELECT id FROM portal_saves WHERE state='waiting' ORDER BY id LIMIT 1", [], |r| r.get(0)).optional().ok().flatten()
        });
        let Some(id) = next else {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(60), app.portal.saver.wake.notified()).await;
            continue;
        };
        app.portal.saver.stop.lock().unwrap().remove(&id);
        if let Ok(c) = app.db.get() {
            let _ =
                c.execute("UPDATE portal_saves SET state='saving', started_at=?2, progress=0, error=NULL WHERE id=?1", params![id, now()]);
        }
        tracing::info!("portal: saving film {id}");
        let outcome = save_one(&app, id).await;
        let Ok(c) = app.db.get() else { continue };
        match outcome {
            Outcome::Saved(path, size) => {
                let library: Option<i64> =
                    c.query_row("SELECT library_id FROM portal_saves WHERE id=?1", [id], |r| r.get(0)).optional().ok().flatten().flatten();
                let _ = c.execute(
                    "UPDATE portal_saves SET state='placed', progress=1, bytes=?2, path=?3, finished_at=?4 WHERE id=?1",
                    params![id, size as i64, crate::util::path_str(&path), now()],
                );
                tracing::info!("portal: saved film {id} as {}", path.display());
                let title: String = c.query_row("SELECT title FROM portal_saves WHERE id=?1", [id], |r| r.get(0)).unwrap_or_default();
                app.events.emit("portal.saved", json!({ "id": id, "title": title, "path": crate::util::path_str(&path) }));
                if let Some(library) = library {
                    app.scanner.request(library);
                }
            }
            Outcome::Stopped => {
                let _ =
                    c.execute("UPDATE portal_saves SET state='cancelled', progress=NULL, finished_at=?2 WHERE id=?1", params![id, now()]);
            }
            Outcome::Failed(why) => {
                tracing::warn!("portal: film {id} could not be saved: {why}");
                let _ = c.execute(
                    "UPDATE portal_saves SET state='failed', error=?2, progress=NULL, finished_at=?3 WHERE id=?1",
                    params![id, why, now()],
                );
            }
        }
    }
}

/// After a scan: a saved film that became a title of its library is given its details from TMDB, and its trailer
/// and extras, as a film found there is at one press. Gives the titles that were.
pub fn after_scan(app: &Arc<App>, rt: &tokio::runtime::Handle) -> Vec<i64> {
    let Ok(c) = app.db.get() else { return vec![] };
    let found: Vec<(i64, i64)> = c
        .prepare("SELECT s.id, f.item_id FROM portal_saves s JOIN files f ON f.path=s.path WHERE s.state='placed'")
        .and_then(|mut stmt| stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
        .unwrap_or_default();
    for (id, item) in &found {
        let _ = c.execute("UPDATE portal_saves SET state='done', item_id=?2 WHERE id=?1", params![id, item]);
        let (app, item) = (app.clone(), *item);
        rt.spawn_blocking(move || {
            match app.autofetch.fetch_one(&app, item) {
                Ok((None, _)) => {}
                Ok((Some(why), _)) => tracing::info!("portal: the details of saved title {item} were not fetched: {why}"),
                Err(e) => tracing::info!("portal: the details of saved title {item} were not fetched: {}", e.message()),
            }
            // Its trailer and extras, whatever a fetch also gets by itself.
            if !app.cfg.offline && crate::autofetch::downloader_there(&app) {
                let kinds = vec!["trailer".to_string(), "extras".to_string()];
                if let Ok(wanted) = app.pull.wanted_of(item, &kinds) {
                    if let Err(e) = app.pull.enqueue_as(item, wanted, false) {
                        tracing::info!("portal: no extras for saved title {item}: {}", e.message());
                    }
                }
            }
        });
    }
    found.into_iter().map(|(_, item)| item).collect()
}
