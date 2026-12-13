//! What TMDB tells about a set of films (TMDB calls them collections): the story of the whole series, its pictures,
//! and every film in it, those the library lacks and those still to come. A set is fetched along with a film of it,
//! once in each language, and kept: its page shows without the internet from then on. Its theme music comes from the
//! theme database, as a title's does, when fetches are told to get theme music.

use crate::api::AppState;
use crate::config::Config;
use crate::error::{AppError, Result};
use crate::tmdb::Tmdb;
use crate::util::{now, path_str};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Mutex;

/// A set fetched this long ago is fetched again with the next film of it: parts get dates, new parts are announced.
const STALE: i64 = 30 * 24 * 3600;

/// Where a set's pictures and theme are kept.
pub fn folder(cfg: &Config, set: i64) -> PathBuf {
    cfg.meta_dir().join("sets").join(set.to_string())
}

/// One film of a set, as TMDB lists it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Part {
    pub tmdb: i64,
    pub title: String,
    #[serde(default)]
    pub original_title: Option<String>,
    /// `YYYY-MM-DD`, if TMDB knows it.
    #[serde(default)]
    pub date: Option<String>,
    #[serde(default)]
    pub overview: Option<String>,
    #[serde(default)]
    pub rating: Option<f64>,
    /// The poster's file in the set's folder, kept for a film the library lacks.
    #[serde(default)]
    pub poster: Option<String>,
}

/// What is kept about a set in one language.
#[derive(Debug, Clone)]
pub struct Stored {
    pub tmdb_id: i64,
    pub lang: String,
    pub name: Option<String>,
    pub overview: Option<String>,
    pub parts: Vec<Part>,
    pub poster: Option<String>,
    pub backdrop: Option<String>,
}

/// The set a series of films stands for: the one TMDB puts most of its films in.
pub fn of_collection(conn: &Connection, collection: i64) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT i.set_tmdb FROM collection_items ci JOIN items i ON i.id=ci.item_id
         WHERE ci.collection_id=?1 AND i.set_tmdb IS NOT NULL GROUP BY i.set_tmdb ORDER BY COUNT(*) DESC, i.set_tmdb LIMIT 1",
        [collection],
        |r| r.get(0),
    )
    .optional()
}

/// What is kept about a set: in the language asked for where it was fetched in it, else as it was fetched last.
pub fn stored(conn: &Connection, set: i64, lang: Option<&str>) -> rusqlite::Result<Option<Stored>> {
    conn.query_row(
        "SELECT tmdb_id, lang, name, overview, parts, poster, backdrop FROM sets WHERE tmdb_id=?1
         ORDER BY (lang IS ?2) DESC, fetched_at DESC LIMIT 1",
        params![set, lang],
        |r| {
            Ok(Stored {
                tmdb_id: r.get(0)?,
                lang: r.get(1)?,
                name: r.get(2)?,
                overview: r.get(3)?,
                parts: serde_json::from_str(&r.get::<_, String>(4)?).unwrap_or_default(),
                poster: r.get(5)?,
                backdrop: r.get(6)?,
            })
        },
    )
    .optional()
}

fn text(v: &Value) -> Option<String> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

/// The films of a TMDB answer for a set, in the order they came out; those without a date last.
pub fn parts_of(answer: &Value) -> Vec<Part> {
    let mut parts: Vec<Part> = answer["parts"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|p| {
                    Some(Part {
                        tmdb: p["id"].as_i64()?,
                        title: text(&p["title"]).or_else(|| text(&p["original_title"]))?,
                        original_title: text(&p["original_title"]),
                        date: text(&p["release_date"]),
                        overview: text(&p["overview"]),
                        rating: p["vote_average"].as_f64().filter(|r| *r > 0.0),
                        poster: None,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    parts.sort_by(|a, b| (a.date.is_none(), &a.date, &a.title).cmp(&(b.date.is_none(), &b.date, &b.title)));
    parts
}

/// Sets being fetched right now: films of one set fetched one after another start one fetch of it.
static BUSY: Mutex<Option<HashSet<i64>>> = Mutex::new(None);

/// Fetches a set from TMDB in a language, with its pictures, unless that was done in the last month (`force` asks
/// again anyway). `Ok(false)`: nothing needed doing.
pub fn fetch(app: &AppState, set: i64, lang: &str, force: bool) -> Result<bool> {
    let fetched_at: Option<i64> =
        app.db.get()?.query_row("SELECT fetched_at FROM sets WHERE tmdb_id=?1 AND lang=?2", params![set, lang], |r| r.get(0)).optional()?;
    if !force && fetched_at.is_some_and(|at| now() - at < STALE) {
        return Ok(false);
    }
    if !BUSY.lock().unwrap().get_or_insert_with(HashSet::new).insert(set) {
        return Ok(false);
    }
    let result = fetch_now(app, set, lang, force);
    if let Some(busy) = BUSY.lock().unwrap().as_mut() {
        busy.remove(&set);
    }
    result.map(|()| true)
}

fn fetch_now(app: &AppState, set: i64, lang: &str, force: bool) -> Result<()> {
    let tmdb = Tmdb::from_settings(&app.cfg, &app.db)?.in_language(lang);
    let d = tmdb.collection(set)?;
    // TMDB leaves empty what nobody wrote in the language asked for: the story in English is better than none.
    let mut overview = text(&d["overview"]);
    let mut parts = parts_of(&d);
    if !lang.starts_with("en") && (overview.is_none() || parts.iter().any(|p| p.overview.is_none())) {
        if let Ok(en) = tmdb.clone().in_language("en-US").collection(set) {
            overview = overview.or_else(|| text(&en["overview"]));
            let english = parts_of(&en);
            for p in parts.iter_mut().filter(|p| p.overview.is_none()) {
                p.overview = english.iter().find(|e| e.tmdb == p.tmdb).and_then(|e| e.overview.clone());
            }
        }
    }
    let dir = folder(&app.cfg, set);
    std::fs::create_dir_all(&dir)?;
    let save = |from: &Value, size: &str, name: &str, again: bool| -> Option<String> {
        let dest = dir.join(name);
        if dest.exists() && !again {
            return Some(path_str(&dest));
        }
        let bytes = tmdb.image(from.as_str()?, size).ok()?;
        std::fs::write(&dest, bytes).ok()?;
        Some(path_str(&dest))
    };
    let poster = save(&d["poster_path"], "w500", &format!("poster-{lang}.jpg"), true);
    let backdrop = save(&d["backdrop_path"], "w1280", "backdrop.jpg", force);
    // Posters of the films the library lacks, for the page to show what is missing.
    let owned: HashSet<i64> = {
        let c = app.db.get()?;
        let mut stmt = c.prepare("SELECT tmdb_id FROM items WHERE kind='movie' AND tmdb_id IS NOT NULL")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let answers: Vec<Value> = d["parts"].as_array().cloned().unwrap_or_default();
    for part in parts.iter_mut().filter(|p| !owned.contains(&p.tmdb)) {
        let from = answers.iter().find(|a| a["id"].as_i64() == Some(part.tmdb)).map(|a| a["poster_path"].clone()).unwrap_or(Value::Null);
        let name = format!("part-{}.jpg", part.tmdb);
        part.poster = save(&from, "w342", &name, false).map(|_| name);
    }
    app.db.get()?.execute(
        "INSERT INTO sets(tmdb_id, lang, name, overview, parts, poster, backdrop, fetched_at) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(tmdb_id, lang) DO UPDATE SET name=excluded.name, overview=excluded.overview, parts=excluded.parts,
           poster=COALESCE(excluded.poster, sets.poster), backdrop=COALESCE(excluded.backdrop, sets.backdrop), fetched_at=excluded.fetched_at",
        params![set, lang, text(&d["name"]), overview, serde_json::to_string(&parts).unwrap_or_default(), poster, backdrop, now()],
    )?;
    Ok(())
}

/// Looks for the set's theme in the theme database and queues its download. Unless `asked`, only when fetches are
/// told to get theme music, and not again within a month of finding none. Gives whether a download was queued.
pub fn theme(app: &AppState, set: i64, name: &str, asked: bool) -> Result<bool> {
    if !asked && !crate::pull::media_setting(&app.db).iter().any(|k| k == "theme") {
        return Ok(false);
    }
    let known: Option<(Option<String>, i64)> = app
        .db
        .get()?
        .query_row("SELECT path, checked_at FROM set_themes WHERE tmdb_id=?1", [set], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    if !asked {
        match &known {
            Some((Some(_), _)) => return Ok(false),
            Some((None, at)) if now() - at < STALE => return Ok(false),
            _ => {}
        }
    }
    let found = crate::pull::set_theme_lookup(&app.cfg, set)?;
    app.db.get()?.execute(
        "INSERT INTO set_themes(tmdb_id, path, origin, checked_at) VALUES(?1, NULL, NULL, ?2)
         ON CONFLICT(tmdb_id) DO UPDATE SET checked_at=excluded.checked_at",
        params![set, now()],
    )?;
    match found {
        Some(id) => Ok(app.pull.enqueue_set_theme(set, name, format!("youtube:{id}"), !asked)?.is_some()),
        None => Ok(false),
    }
}

/// After a film was fetched: its set, fetched in the film's language if that is not done yet, and its theme, in the
/// background. A set that cannot be fetched is only logged; the film is fetched all the same.
pub fn after_film(app: &AppState, set: i64, lang: &str) {
    let (app, lang) = (app.clone(), lang.to_string());
    std::thread::spawn(move || {
        match fetch(&app, set, &lang, false) {
            Ok(_) => {}
            Err(e) => tracing::warn!("could not fetch the set of films {set}: {}", e.message()),
        }
        let name = app.db.get().ok().and_then(|c| stored(&c, set, Some(&lang)).ok().flatten()).and_then(|s| s.name).unwrap_or_default();
        if crate::autofetch::downloader_there(&app) {
            if let Err(e) = theme(&app, set, &name, false) {
                tracing::warn!("could not look up the theme of the set of films {set}: {}", e.message());
            }
        }
    });
}

/// Sets of which the library has two or more fetched films, not fetched yet in the language those films were fetched
/// in: fetched now, one after another, with their themes where fetches get theme music. For a library fetched before
/// sets were, and for sets a run left behind. Stops at the first set TMDB does not answer for.
pub fn catch_up(app: &AppState) {
    let wanted: Vec<(i64, String)> = match app.db.get().and_then(|c| {
        let mut stmt = c.prepare(
            "SELECT i.set_tmdb, i.meta_lang FROM items i
             WHERE i.kind='movie' AND i.set_tmdb IS NOT NULL AND i.meta_lang IS NOT NULL AND i.hidden=0
               AND NOT EXISTS (SELECT 1 FROM sets s WHERE s.tmdb_id=i.set_tmdb AND s.lang=i.meta_lang)
             GROUP BY i.set_tmdb, i.meta_lang HAVING COUNT(*) >= 2",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
    }) {
        Ok(rows) => rows,
        Err(e) => {
            tracing::warn!("could not list the sets of films to fetch: {e}");
            return;
        }
    };
    let downloader = crate::autofetch::downloader_there(app);
    for (set, lang) in wanted {
        if let Err(e) = fetch(app, set, &lang, false) {
            tracing::warn!("could not fetch the set of films {set}: {}", e.message());
            return;
        }
        if downloader {
            let name = app.db.get().ok().and_then(|c| stored(&c, set, Some(&lang)).ok().flatten()).and_then(|s| s.name).unwrap_or_default();
            if let Err(e) = theme(app, set, &name, false) {
                tracing::warn!("could not look up the theme of the set of films {set}: {}", e.message());
            }
        }
    }
}

/// A picture of a set to send: `poster` or `backdrop` (in the language asked for where there is one), or a film's
/// poster (`part-<TMDB id>`).
pub fn picture(cfg: &Config, conn: &Connection, set: i64, which: &str, lang: Option<&str>) -> Result<PathBuf> {
    let kept = stored(conn, set, lang)?;
    let path = match which {
        "poster" => kept.and_then(|k| k.poster).map(PathBuf::from),
        "backdrop" => kept.and_then(|k| k.backdrop).map(PathBuf::from),
        other => {
            other.strip_prefix("part-").and_then(|id| id.parse::<i64>().ok()).map(|id| folder(cfg, set).join(format!("part-{id}.jpg")))
        }
    };
    path.filter(|p| p.starts_with(cfg.meta_dir()) && p.is_file()).ok_or_else(|| AppError::not_found("no such picture of this collection"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_parts_of_a_set_come_in_the_order_they_came_out() {
        let answer = json!({ "parts": [
            { "id": 3, "title": "Part three", "release_date": "", "vote_average": 0.0 },
            { "id": 2, "title": "", "original_title": "Deuxième", "release_date": "2004-05-01", "vote_average": 7.1 },
            { "id": 1, "title": "Part one", "release_date": "2001-11-16", "overview": "It begins.", "vote_average": 7.9 },
            { "title": "No id" },
        ]});
        let parts = parts_of(&answer);
        assert_eq!(parts.iter().map(|p| p.tmdb).collect::<Vec<_>>(), vec![1, 2, 3]);
        assert_eq!(parts[1].title, "Deuxième");
        assert_eq!(parts[2].date, None);
        assert_eq!(parts[2].rating, None);
        assert_eq!(parts[0].overview.as_deref(), Some("It begins."));
    }
}
