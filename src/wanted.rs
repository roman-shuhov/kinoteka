//! Films pinned from the release calendar before the library has them. A pin is a title in the first library of films,
//! with TMDB's details, artwork and cast, and its trailers, extras and theme music fetched at once, whatever Settings
//! say a fetch gets; it has no film. Lists show it greyed with the day it comes out and its score, and its page says
//! that only trailers and extras are here. A scan never takes it away: it goes when it is unpinned, or when the film
//! itself comes into the library (found by TMDB's id, or before it is fetched by its name and year): what was fetched
//! for the pin then moves to the film.
//!
//! A show is pinned the same way, in the first library of shows: the show alone, with no season and no episode, until
//! the show itself comes into the library with an episode to play.

use crate::api::AppState;
use crate::error::{AppError, Result};
use crate::tmdb::Kind;
use crate::util::{now, search_key, sort_key};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::path::Path;

/// Where a pinned title is in its library: no file, nowhere on disk. TMDB counts its films and its shows apart, so a
/// show's says it is one.
pub fn path_of(of: Kind, tmdb: i64) -> String {
    match of {
        Kind::Movie => format!("wanted:tmdb:{tmdb}"),
        Kind::Tv => format!("wanted:tmdb:tv:{tmdb}"),
    }
}

/// What a kind is called among the library's titles, and the kind of library it is pinned in.
fn words_of(of: Kind) -> (&'static str, &'static str) {
    match of {
        Kind::Movie => ("movie", "movies"),
        Kind::Tv => ("show", "shows"),
    }
}

/// Pins a film TMDB knows, or a show. A title the library has already, pinned or for real, is answered with it.
/// `title` and `date` are the calendar's, for a title TMDB does not answer for now. Blocking: it asks TMDB.
pub fn pin(app: &AppState, of: Kind, tmdb: i64, title: &str, date: Option<&str>) -> Result<Value> {
    let (kind, libraries) = words_of(of);
    let c = app.db.get()?;
    let known: Option<i64> = c
        .query_row("SELECT id FROM items WHERE kind=?2 AND tmdb_id=?1 ORDER BY wanted, hidden, id LIMIT 1", params![tmdb, kind], |r| {
            r.get(0)
        })
        .optional()?;
    if let Some(item) = known {
        return Ok(json!({ "item": item, "created": false }));
    }
    let library: i64 = c
        .query_row("SELECT id FROM libraries WHERE kind=?1 ORDER BY id LIMIT 1", [libraries], |r| r.get(0))
        .optional()?
        .ok_or_else(|| {
            AppError::bad(match of {
                Kind::Movie => "there is no library of films to pin a film in",
                Kind::Tv => "there is no library of shows to pin a show in",
            })
        })?;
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
         VALUES(?1, ?2, ?11, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 1, ?10, ?10)",
        params![item, library, path_of(of, tmdb), title, sort_key(title), search_key(&[Some(title)]), year, date, tmdb, t, kind],
    )?;
    drop(c);
    // TMDB's details, artwork and cast, as a fetch gets them, in the language the title is named in.
    let fetch_note = crate::api::fetch::fetch_into(app, item, tmdb, None, true).err().map(|e| e.message());
    // A title the library had all along, not fetched yet, is that title: the pin goes into it at once.
    if let Some(film) = fold(app)?.into_iter().find(|(pinned, _)| *pinned == item).map(|(_, film)| film) {
        return Ok(json!({ "item": film, "created": false }));
    }
    // The trailer pulled for a look at it on the calendar is the pin's own: there at once, or as soon as it is down.
    // (A look at a show goes by its number below nought: see `api::calendar`.)
    let look = if of == Kind::Tv { -tmdb } else { tmdb };
    let trailer_there = app.pull.adopt_look(look, item).unwrap_or_else(|e| {
        tracing::warn!("the trailer pulled for a look at {kind} {tmdb} could not be kept for its pin: {}", e.message());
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

/// Unpins a film, or a show: it goes, with what was fetched for it. Blocking.
pub fn unpin(app: &AppState, item: i64) -> Result<()> {
    let gone = app.db.get()?.execute("DELETE FROM items WHERE id=?1 AND wanted=1", [item])?;
    if gone == 0 {
        return Err(AppError::not_found("nothing is pinned under that number"));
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
/// fetched as the pin was. A pinned show likewise, once the library has the show with an episode to play (a show's
/// folder is named without a year as often as with one, so one not fetched yet is found by its name where its
/// folder says no year, and by its name and year where it says one). Gives each pin that went with its title. Blocking.
pub fn fold(app: &AppState) -> Result<Vec<(i64, i64)>> {
    /// A pin: its number, its kind, TMDB's id, its year, its sort title and its original title.
    type Pin = (i64, String, Option<i64>, Option<i32>, String, Option<String>);
    let pins: Vec<Pin> = {
        let c = app.db.get()?;
        let mut stmt = c.prepare(
            "SELECT id, kind, tmdb_id, year, sort_title, original_title FROM items WHERE wanted=1 AND kind IN ('movie', 'show')",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut folded = Vec::new();
    for (pinned, kind, tmdb, year, sort_title, original) in pins {
        let other = original.as_deref().map(sort_key).unwrap_or_else(|| sort_title.clone());
        // What makes a title the library's own: a film's file, or an episode of a show.
        let (there, same_year) = match kind.as_str() {
            "show" => ("EXISTS (SELECT 1 FROM items e WHERE e.root_id=f.id AND e.kind='episode')", "(f.year IS NULL OR f.year=?3)"),
            _ => ("EXISTS (SELECT 1 FROM files x WHERE x.item_id=f.id AND x.role='main')", "?3 IS NOT NULL AND f.year=?3"),
        };
        let found: Option<(i64, bool)> = app
            .db
            .get()?
            .query_row(
                &format!(
                    "SELECT f.id, f.tmdb_id IS NULL FROM items f
                     WHERE f.kind=?6 AND f.wanted=0 AND f.id<>?1
                       AND {there}
                       AND (f.tmdb_id=?2 OR (f.tmdb_id IS NULL AND {same_year} AND f.sort_title IN (?4, ?5)))
                     ORDER BY f.tmdb_id IS NULL, f.id LIMIT 1"
                ),
                params![pinned, tmdb, year, sort_title, other, kind],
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
                tracing::info!("the {kind} pinned as {pinned} came, but could not be fetched as the pin was: {}", e.message());
            }
        }
        tracing::info!("the {kind} pinned as {pinned} is in the library now, as {film}: what was fetched for the pin went to it");
        folded.push((pinned, film));
    }
    Ok(folded)
}

/// Moves what was fetched for a pin to the film (or the show): into the title's own folder in the data folder, as a
/// fetch for it would have put it. What the title has already is let go of. Says whether every file left the pin's folder.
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
        assert_eq!(path_of(Kind::Movie, 603), "wanted:tmdb:603");
        assert_ne!(path_of(Kind::Movie, 603), path_of(Kind::Movie, 604));
        assert_eq!(path_of(Kind::Tv, 603), "wanted:tmdb:tv:603", "a show of a film's number is another title");
        assert_eq!((words_of(Kind::Movie), words_of(Kind::Tv)), (("movie", "movies"), ("show", "shows")));
    }
}
