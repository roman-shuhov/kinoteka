//! Films pinned from the release calendar before the library has them. A pin is a title in the first library of films,
//! with TMDB's details, artwork and cast, and its trailers, extras and theme music fetched at once, whatever Settings
//! say a fetch gets; it has no film. Lists show it greyed with the day it comes out and its score, and its page says
//! that only trailers and extras are here. A scan never takes it away: it goes when it is unpinned, or when the film
//! itself comes into the library (found by TMDB's id, or before it is fetched by its name and year): what was fetched
//! for the pin then moves to the film.

use crate::api::AppState;
use crate::error::{AppError, Result};
use crate::util::{now, search_key, sort_key};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::path::Path;

/// Where a pinned film is in its library: no file, nowhere on disk.
pub fn path_of(tmdb: i64) -> String {
    format!("wanted:tmdb:{tmdb}")
}

/// Pins a film TMDB knows. A film the library has already, pinned or for real, is answered with its title.
/// `title` and `date` are the calendar's, for a title TMDB does not answer for now. Blocking: it asks TMDB.
pub fn pin(app: &AppState, tmdb: i64, title: &str, date: Option<&str>) -> Result<Value> {
    let c = app.db.get()?;
    let known: Option<i64> = c
        .query_row("SELECT id FROM items WHERE kind='movie' AND tmdb_id=?1 ORDER BY wanted, hidden, id LIMIT 1", [tmdb], |r| r.get(0))
        .optional()?;
    if let Some(item) = known {
        return Ok(json!({ "item": item, "created": false }));
    }
    let library: i64 = c
        .query_row("SELECT id FROM libraries WHERE kind='movies' ORDER BY id LIMIT 1", [], |r| r.get(0))
        .optional()?
        .ok_or_else(|| AppError::bad("there is no library of films to pin a film in"))?;
    let title = match title.trim() {
        "" => "…",
        t => t,
    };
    let date = date.map(str::trim).filter(|d| d.len() >= 4);
    let year = date.and_then(|d| d.get(..4)).and_then(|y| y.parse::<i32>().ok());
    let t = now();
    // SQLite gives the number of the title deleted last to the next one. A pin taken away and another pinned at once
    // would be the same title to every page and cache that knew the first: the new one is numbered past all of them.
    let top: i64 = c.query_row("SELECT COALESCE(MAX(id), 0) FROM items", [], |r| r.get(0))?;
    let item = top.max(floor(app)) + 1;
    c.execute(
        "INSERT INTO items(id, library_id, kind, path, title, sort_title, search, year, release_date, tmdb_id, wanted, added_at, updated_at)
         VALUES(?1, ?2, 'movie', ?3, ?4, ?5, ?6, ?7, ?8, ?9, 1, ?10, ?10)",
        params![item, library, path_of(tmdb), title, sort_key(title), search_key(&[Some(title)]), year, date, tmdb, t],
    )?;
    drop(c);
    // TMDB's details, artwork and cast, as a fetch gets them, in the language the title is named in.
    let fetch_note = crate::api::fetch::fetch_into(app, item, tmdb, None, true).err().map(|e| e.message());
    // A film the library had all along, not fetched yet, is that film: the pin goes into it at once.
    if let Some(film) = fold(app)?.into_iter().find(|(pinned, _)| *pinned == item).map(|(_, film)| film) {
        return Ok(json!({ "item": film, "created": false }));
    }
    // The trailer pulled for a look at the film on the calendar is the pin's own: there at once, or as soon as it is down.
    let trailer_there = app.pull.adopt_look(tmdb, item).unwrap_or_else(|e| {
        tracing::warn!("the trailer pulled for a look at film {tmdb} could not be kept for its pin: {}", e.message());
        false
    });
    let (media_queued, media_note) = fetch_media(app, item, !trailer_there);
    Ok(json!({
        "item": item, "created": true, "fetch_note": fetch_note, "media_queued": media_queued, "media_note": media_note,
        "trailer_there": trailer_there,
    }))
}

/// A pin's trailers, extras and theme music: what a pin is for, whatever Settings say a fetch also gets. Its first
/// trailer is wanted at once (`trailer_at_once`: unless the pin has one from a look at the film, or has it coming): it
/// does not wait for the rest, nor for whatever else is being downloaded.
fn fetch_media(app: &AppState, item: i64, trailer_at_once: bool) -> (usize, Option<String>) {
    if app.cfg.offline {
        return (0, Some("the server runs in offline mode, so nothing is fetched from the internet".into()));
    }
    if !crate::autofetch::downloader_there(app) {
        return (0, Some("yt-dlp is not on the server, so trailers cannot be fetched".into()));
    }
    let kinds: Vec<String> = crate::pull::MEDIA_KINDS.iter().map(|k| k.to_string()).collect();
    match app.pull.wanted_of(item, &kinds).and_then(|wanted| app.pull.enqueue_as(item, wanted, false)) {
        Ok(jobs) => {
            if let Some(trailer) = jobs.iter().find(|j| trailer_at_once && j.extra_type == "trailer") {
                app.pull.at_once(trailer.id);
            }
            (jobs.len(), None)
        }
        Err(e) => (0, Some(e.message())),
    }
}

/// Unpins a film: it goes, with what was fetched for it. Blocking.
pub fn unpin(app: &AppState, item: i64) -> Result<()> {
    let gone = app.db.get()?.execute("DELETE FROM items WHERE id=?1 AND wanted=1", [item])?;
    if gone == 0 {
        return Err(AppError::not_found("no film is pinned under that number"));
    }
    gone_for_good(app, item);
    let _ = std::fs::remove_dir_all(app.cfg.meta_dir().join("items").join(item.to_string()));
    Ok(())
}

/// The highest number a pin that is gone had: the next pin is numbered past it.
fn floor(app: &AppState) -> i64 {
    app.db.setting(FLOOR).and_then(|v| v.parse().ok()).unwrap_or(0)
}

const FLOOR: &str = "wanted.floor";

/// A pin that is gone: its number is never given to another pin, and the queue forgets what it was pulling for it.
fn gone_for_good(app: &AppState, item: i64) {
    if item > floor(app) {
        if let Err(e) = app.db.set_setting(FLOOR, &item.to_string()) {
            tracing::warn!("could not note the number of a pin that went: {e}");
        }
    }
    app.pull.forget(item);
}

/// Pinned films the library now has for real: what was fetched for the pin (trailers, extras, music) moves to the
/// film, and the pin goes. The film is found by TMDB's id, or, not fetched yet, by its name and year; it is then
/// fetched as the pin was. Gives each pin that went with its film. Blocking.
pub fn fold(app: &AppState) -> Result<Vec<(i64, i64)>> {
    /// A pin: its number, TMDB's id, its year, its sort title and its original title.
    type Pin = (i64, Option<i64>, Option<i32>, String, Option<String>);
    let pins: Vec<Pin> = {
        let c = app.db.get()?;
        let mut stmt = c.prepare("SELECT id, tmdb_id, year, sort_title, original_title FROM items WHERE wanted=1 AND kind='movie'")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut folded = Vec::new();
    for (pinned, tmdb, year, sort_title, original) in pins {
        let other = original.as_deref().map(sort_key).unwrap_or_else(|| sort_title.clone());
        let found: Option<(i64, bool)> = app
            .db
            .get()?
            .query_row(
                "SELECT f.id, f.tmdb_id IS NULL FROM items f
                 WHERE f.kind='movie' AND f.wanted=0 AND f.id<>?1
                   AND EXISTS (SELECT 1 FROM files x WHERE x.item_id=f.id AND x.role='main')
                   AND (f.tmdb_id=?2 OR (f.tmdb_id IS NULL AND ?3 IS NOT NULL AND f.year=?3 AND f.sort_title IN (?4, ?5)))
                 ORDER BY f.tmdb_id IS NULL, f.id LIMIT 1",
                params![pinned, tmdb, year, sort_title, other],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((film, unfetched)) = found else { continue };
        let all_moved = move_media(app, pinned, film)?;
        app.db.get()?.execute("DELETE FROM items WHERE id=?1", [pinned])?;
        gone_for_good(app, pinned);
        if all_moved {
            let _ = std::fs::remove_dir_all(app.cfg.meta_dir().join("items").join(pinned.to_string()));
        }
        if let (true, Some(tmdb)) = (unfetched, tmdb) {
            if let Err(e) = crate::api::fetch::fetch_into(app, film, tmdb, None, false) {
                tracing::info!("the film pinned as {pinned} came, but could not be fetched as the pin was: {}", e.message());
            }
        }
        tracing::info!("the film pinned as {pinned} is in the library now, as {film}: what was fetched for the pin went to it");
        folded.push((pinned, film));
    }
    Ok(folded)
}

/// Moves what was fetched for a pin to the film: into the film's own folder in the data folder, as a fetch for it
/// would have put it. What the film has already is let go of. Says whether every file left the pin's folder.
fn move_media(app: &AppState, pinned: i64, film: i64) -> Result<bool> {
    let c = app.db.get()?;
    let files: Vec<(i64, String, Option<String>)> = {
        let mut stmt = c.prepare("SELECT id, path, origin FROM files WHERE item_id=?1")?;
        let rows = stmt.query_map([pinned], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let meta = app.cfg.meta_dir();
    let mut all_moved = true;
    for (id, path, origin) in files {
        let had = origin.as_deref().is_some_and(|o| {
            c.query_row("SELECT 1 FROM files WHERE item_id=?1 AND origin=?2", params![film, o], |_| Ok(()))
                .optional()
                .ok()
                .flatten()
                .is_some()
        });
        let old = Path::new(&path);
        if had || !old.starts_with(&meta) {
            c.execute("DELETE FROM files WHERE id=?1", [id])?;
            continue;
        }
        let kind = old.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or("extras");
        let dir = meta.join("items").join(film.to_string()).join(kind);
        std::fs::create_dir_all(&dir)?;
        let new = dir.join(old.file_name().unwrap_or_default());
        let moved = std::fs::rename(old, &new).is_ok() || (std::fs::copy(old, &new).is_ok() && std::fs::remove_file(old).is_ok());
        if moved {
            c.execute("UPDATE files SET item_id=?1, path=?2 WHERE id=?3", params![film, crate::util::path_str(&new), id])?;
        } else {
            // Where it is, it stays: the film plays it from there, and the pin's folder is kept for it.
            c.execute("UPDATE files SET item_id=?1 WHERE id=?2", params![film, id])?;
            all_moved = false;
        }
    }
    Ok(all_moved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pin_has_a_place_of_its_own_in_its_library() {
        assert_eq!(path_of(603), "wanted:tmdb:603");
        assert_ne!(path_of(603), path_of(604));
    }
}
