//! Browsing and editing items, artwork, play state and collections.

use super::library::library_brief;
use super::{blocking, AppState};
use crate::auth::Who;
use crate::error::{AppError, Result};
use crate::model::{self, ItemQuery};
use crate::smart::Rule;
use crate::util::{now, random_hex, search_key, sort_key};
use axum::extract::{Multipart, Path, Query, State};
use axum::{Extension, Json};
use rusqlite::types::Value as Sql;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

pub async fn list(State(app): State<AppState>, Extension(who): Extension<Who>, Query(mut q): Query<ItemQuery>) -> Result<Json<Value>> {
    q.media_only = who.device.is_some();
    // Only the owner lists what was hidden.
    if !who.is_admin() {
        q.hidden = None;
    }
    let page = blocking(|| -> Result<_> { Ok(model::query_items(&*app.db.get()?, &q)?) })?;
    Ok(Json(json!(page)))
}

/// Summary of an item plus its library, used in event payloads for plugins.
pub fn item_event(conn: &Connection, id: i64) -> Value {
    let Ok(Some(s)) = model::get_summary(conn, id) else { return Value::Null };
    let files: Vec<String> =
        model::files_of(conn, id).unwrap_or_default().into_iter().filter(|f| f.role == "main").map(|f| f.path).collect();
    let path: Option<String> = conn.query_row("SELECT path FROM items WHERE id=?1", [id], |r| r.get(0)).ok();
    json!({
        "item": { "id": s.id, "kind": s.kind, "title": s.title, "year": s.year, "show": s.root_title, "season": s.season,
                  "episode": s.index, "path": path, "files": files },
        "library": library_brief(conn, s.library_id),
    })
}

pub async fn detail(State(app): State<AppState>, Extension(who): Extension<Who>, Path(id): Path<i64>) -> Result<Json<Value>> {
    let plugins = if who.is_admin() { blocking(|| app.plugins.discover()) } else { Vec::new() };
    let mut out = blocking(|| -> Result<Value> {
        let c = app.db.get()?;
        let summary = model::get_summary(&c, id)?.ok_or_else(|| AppError::not_found("item not found"))?;
        let mut v = json!(summary);
        let o = v.as_object_mut().unwrap();
        type Row = (Option<String>, Option<String>, Option<i64>, Option<String>, String, String, bool);
        let (studio, release_date, tmdb_id, imdb_id, path, locks, hidden): Row =
            c.query_row("SELECT studio, release_date, tmdb_id, imdb_id, path, locks, hidden FROM items WHERE id=?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?))
            })?;
        o.insert("hidden".into(), json!(hidden));
        // Marked by hand to ask for the adult PIN, whatever its rating: what the editor's switch shows.
        let marked: bool = c.query_row("SELECT pin FROM items WHERE id=?1", [id], |r| r.get(0))?;
        o.insert("pin".into(), json!(marked));
        o.insert("studio".into(), json!(studio));
        o.insert("release_date".into(), json!(release_date));
        o.insert("tmdb_id".into(), json!(tmdb_id));
        o.insert("imdb_id".into(), json!(imdb_id));
        o.insert("path".into(), json!(path));
        o.insert("locks".into(), serde_json::from_str(&locks).unwrap_or(json!({})));
        o.insert("library".into(), library_brief(&c, summary.library_id));
        o.insert("genres".into(), json!(model::genres_of(&c, id)?));
        o.insert("credits".into(), json!(model::credits_of(&c, id)?));
        o.insert("collections".into(), json!(model::collections_of(&c, id)?));
        o.insert("all_images".into(), json!(model::images_of(&c, id)?));
        let files = model::files_of(&c, id)?;
        let of_role = |role: &str| json!(files.iter().filter(|f| f.role == role).map(model::file_json).collect::<Vec<_>>());
        // The film's own files, then those of its other copies, in this library or another: versions of it to play,
        // each saying which title it belongs to.
        let mut versions: Vec<Value> = files.iter().filter(|f| f.role == "main").map(model::file_json).collect();
        let copies = model::copies_of(&c, id)?;
        for copy in &copies {
            for f in model::files_of(&c, *copy)?.iter().filter(|f| f.role == "main") {
                let mut version = model::file_json(f);
                version["copy_item"] = json!(copy);
                versions.push(version);
            }
        }
        o.insert("files".into(), json!(versions));
        o.insert("copies".into(), json!(copies));
        o.insert("extras".into(), of_role("extra"));
        o.insert("music".into(), of_role("music"));

        // Children: seasons of a show, episodes of a season.
        if matches!(summary.kind.as_str(), "show" | "season") {
            let children = model::select_items(&c, "WHERE i.parent_id=? ORDER BY i.index_number, i.id", &[id.into()])?;
            o.insert("children_items".into(), json!(children));
        }
        if summary.kind == "show" {
            // The episode the Play button starts: first in progress, else first unplayed, else the first.
            let next = model::select_items(
                &c,
                "WHERE i.root_id=? AND i.kind='episode' AND i.hidden=0
                 ORDER BY (COALESCE(p.played,0)=0 AND COALESCE(p.position,0) > 20) DESC, COALESCE(p.played,0), (i.season_number = 0),
                          i.season_number, i.index_number LIMIT 1",
                &[id.into()],
            )?;
            o.insert("play_next".into(), json!(next.into_iter().next()));
            // Airings to come of a series recorded every week that files into this show, from the television guide.
            o.insert("airings".into(), json!(crate::live::series::upcoming_of_show(&c, id).unwrap_or_default()));
        }
        if summary.kind == "episode" {
            let (root, season, index) = (summary.root_id.unwrap_or(0), summary.season.unwrap_or(0), summary.index.unwrap_or(0));
            let next = model::select_items(
                &c,
                "WHERE i.root_id=?1 AND i.kind='episode' AND i.hidden=0 AND (i.season_number > ?2 OR (i.season_number = ?2 AND i.index_number > ?3))
                 ORDER BY i.season_number, i.index_number LIMIT 1",
                &[root.into(), season.into(), index.into()],
            )?;
            o.insert("next".into(), json!(next.into_iter().next()));
        }
        let actions: Vec<Value> = plugins
            .iter()
            .filter(|p| p.enabled && p.action.is_some() && (p.kinds.is_empty() || p.kinds.contains(&summary.kind)))
            .map(|p| json!({ "plugin": p.id, "label": p.action }))
            .collect();
        o.insert("actions".into(), json!(actions));
        Ok(v)
    })?;
    if !who.is_admin() {
        super::redact(&mut out);
    }
    Ok(Json(out))
}

const TEXT_FIELDS: &[&str] = &["title", "original_title", "overview", "tagline", "content_rating", "studio", "release_date", "edition"];

/// Edits metadata by hand. Edited fields are locked so that scans and fetches
/// leave them alone; `"unlock": ["title"]` hands a field back to the scanner.
pub async fn update(State(app): State<AppState>, Path(id): Path<i64>, Json(body): Json<Map<String, Value>>) -> Result<Json<Value>> {
    blocking(|| -> Result<()> {
        let mut c = app.db.get()?;
        let tx = c.transaction()?;
        let locks: String = tx
            .query_row("SELECT locks FROM items WHERE id=?1", [id], |r| r.get(0))
            .optional()?
            .ok_or_else(|| AppError::not_found("item not found"))?;
        let mut locks: HashMap<String, String> = serde_json::from_str(&locks).unwrap_or_default();
        // What asks for the adult PIN now: an edit that would let it play without one needs the PIN too.
        let pinned = crate::pin::locked_title(&tx, id)?;
        let mut sets: Vec<(String, Sql)> = Vec::new();
        for (k, v) in &body {
            match k.as_str() {
                f if TEXT_FIELDS.contains(&f) => {
                    let text = v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
                    if f == "title" && text.is_none() {
                        return Err(AppError::bad("title cannot be empty"));
                    }
                    sets.push((f.to_string(), text.into()));
                    locks.insert(f.to_string(), "manual".into());
                }
                "year" => {
                    sets.push(("year".into(), v.as_i64().into()));
                    locks.insert("year".into(), "manual".into());
                }
                "rating" => {
                    sets.push(("rating".into(), v.as_f64().into()));
                    locks.insert("rating".into(), "manual".into());
                }
                "tmdb_id" => sets.push(("tmdb_id".into(), v.as_i64().into())),
                // Asks for the adult PIN whatever its rating (an episode or season: its whole show).
                "pin" => sets.push(("pin".into(), (v.as_bool().unwrap_or(false) as i64).into())),
                "imdb_id" => sets.push(("imdb_id".into(), v.as_str().map(str::to_string).into())),
                "genres" => {
                    let genres: Vec<String> =
                        v.as_array().map(|a| a.iter().filter_map(|g| g.as_str()).map(str::to_string).collect()).unwrap_or_default();
                    crate::scan::sync::set_genres(&tx, id, &genres)?;
                    locks.insert("genres".into(), "manual".into());
                }
                "unlock" => {
                    for f in v.as_array().into_iter().flatten().filter_map(|f| f.as_str()) {
                        locks.remove(f);
                    }
                }
                _ => {}
            }
        }
        if let Some((_, Sql::Text(title))) = sets.iter().find(|(k, _)| k == "title").cloned() {
            let original: Option<String> = match sets.iter().find(|(k, _)| k == "original_title") {
                Some((_, Sql::Text(t))) => Some(t.clone()),
                Some(_) => None,
                None => tx.query_row("SELECT original_title FROM items WHERE id=?1", [id], |r| r.get(0))?,
            };
            sets.push(("sort_title".into(), sort_key(&title).into()));
            sets.push(("search".into(), search_key(&[Some(&title), original.as_deref()]).into()));
        }
        sets.push(("locks".into(), serde_json::to_string(&locks)?.into()));
        sets.push(("updated_at".into(), now().into()));
        // Unlocking must make the next scan re-read names and NFO files.
        if body.contains_key("unlock") {
            sets.push(("meta_sig".into(), Sql::Null));
        }
        let sql = format!("UPDATE items SET {} WHERE id=?", sets.iter().map(|(k, _)| format!("{k}=?")).collect::<Vec<_>>().join(", "));
        let mut values: Vec<Sql> = sets.into_iter().map(|(_, v)| v).collect();
        values.push(id.into());
        tx.execute(&sql, params_from_iter(values))?;
        if pinned.is_some() && crate::pin::locked_title(&tx, id)?.is_none() {
            let code = body
                .get("pin_code")
                .and_then(Value::as_str)
                .ok_or_else(|| AppError::Pin("this title asks for the PIN; it is needed to change that".into(), id))?;
            app.pins.check(&app.db, code, now())?;
        }
        tx.commit()?;
        Ok(())
    })?;
    let (library, payload) = blocking(|| {
        let Ok(c) = app.db.get() else { return (None, Value::Null) };
        (c.query_row("SELECT library_id FROM items WHERE id=?1", [id], |r| r.get::<_, i64>(0)).ok(), item_event(&c, id))
    });
    app.events.emit("item.updated", payload);
    app.smart.touch();
    if body.contains_key("unlock") {
        if let Some(lib) = library {
            app.scanner.request(lib);
        }
    }
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct Progress {
    position: f64,
    #[serde(default)]
    duration: f64,
    /// start | progress | pause | stop | ended
    #[serde(default)]
    event: Option<String>,
    /// When it happened, in seconds since 1970, for what is told afterwards: a film kept on a phone and watched
    /// where the server could not be reached. Left out for what happens now.
    #[serde(default)]
    at: Option<i64>,
}

/// How long ago something may have happened and still be told to plugins as happening now.
const LATE: i64 = 120;

pub async fn progress(State(app): State<AppState>, Path(id): Path<i64>, Json(p): Json<Progress>) -> Result<Json<Value>> {
    let event = p.event.as_deref().unwrap_or("progress");
    let (now_played, payload) = blocking(|| -> Result<(Option<bool>, Value)> {
        let c = app.db.get()?;
        let wanted: Option<bool> = c.query_row("SELECT wanted FROM items WHERE id=?1", [id], |r| r.get(0)).optional()?;
        match wanted {
            None => return Err(AppError::not_found("item not found")),
            // A pinned film has no film to be partway through: what plays is a trailer of it, and nothing is noted.
            Some(true) => return Ok((None, Value::Null)),
            Some(false) => {}
        }
        let saved = model::save_progress_at(&c, id, p.position.max(0.0), p.duration.max(0.0), event == "ended", p.at)?;
        let Some(played) = saved else {
            return Ok((None, Value::Null));
        };
        let payload = if event != "progress" || played { item_event(&c, id) } else { Value::Null };
        Ok((Some(played), payload))
    })?;
    // The title was watched or marked after this happened: what is newer stands.
    let Some(now_played) = now_played else {
        return Ok(Json(json!({ "ok": true, "played": false, "stale": true })));
    };
    // What happened a while ago is written down, but plugins are not told that a film starts or stops now.
    let late = p.at.is_some_and(|at| crate::util::now() - at > LATE);
    let with_position = |mut v: Value| {
        if let Some(o) = v.as_object_mut() {
            o.insert("position".into(), json!(p.position));
            o.insert("duration".into(), json!(p.duration));
        }
        v
    };
    match event {
        _ if late => {}
        "start" => app.events.emit("playback.started", with_position(payload.clone())),
        "pause" => app.events.emit("playback.paused", with_position(payload.clone())),
        "resume" => app.events.emit("playback.resumed", with_position(payload.clone())),
        "stop" | "ended" => app.events.emit("playback.stopped", with_position(payload.clone())),
        _ => {}
    }
    if now_played {
        app.events.emit("item.played", payload);
    }
    Ok(Json(json!({ "ok": true, "played": now_played })))
}

pub async fn mark_played(State(app): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>> {
    blocking(|| -> Result<()> { Ok(model::set_played(&*app.db.get()?, id, true)?) })?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn mark_unplayed(State(app): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>> {
    blocking(|| -> Result<()> { Ok(model::set_played(&*app.db.get()?, id, false)?) })?;
    Ok(Json(json!({ "ok": true })))
}

/// `POST /items/{id}/aside`: the title is taken out of "Continue watching". Its place stays, and watching it again
/// brings it back.
pub async fn set_aside(State(app): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>> {
    aside(&app, id, true)
}

/// `DELETE /items/{id}/aside`: the title is put back into "Continue watching".
pub async fn put_back(State(app): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>> {
    aside(&app, id, false)
}

fn aside(app: &AppState, id: i64, aside: bool) -> Result<Json<Value>> {
    let changed = blocking(|| -> Result<bool> {
        let c = app.db.get()?;
        if !c.query_row("SELECT EXISTS(SELECT 1 FROM items WHERE id=?1)", [id], |r| r.get::<_, bool>(0))? {
            return Err(AppError::not_found("item not found"));
        }
        Ok(model::set_aside(&c, id, aside)?)
    })?;
    Ok(Json(json!({ "ok": true, "aside": aside && changed })))
}

const IMAGE_KINDS: &[&str] = &["poster", "backdrop", "logo", "banner", "thumb"];

/// Stores image bytes as artwork of `item` and makes it the selected one.
pub fn add_image(app: &AppState, conn: &Connection, item: i64, kind: &str, source: &str, bytes: &[u8], select: bool) -> Result<i64> {
    if !IMAGE_KINDS.contains(&kind) {
        return Err(AppError::bad(format!("kind must be one of {}", IMAGE_KINDS.join(", "))));
    }
    let format = image::guess_format(bytes).map_err(|_| AppError::bad("this is not an image the server understands"))?;
    let ext = match format {
        image::ImageFormat::Jpeg => "jpg",
        image::ImageFormat::Png => "png",
        image::ImageFormat::WebP => "webp",
        _ => return Err(AppError::bad("only JPEG, PNG and WebP images are accepted")),
    };
    let dir = app.cfg.meta_dir().join("items").join(item.to_string());
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{kind}-{source}-{}.{ext}", random_hex(5)));
    std::fs::write(&path, bytes)?;
    let prio = match source {
        "upload" => 0,
        "tmdb" => 2,
        _ => 3,
    };
    if select {
        conn.execute("UPDATE images SET selected=0 WHERE item_id=?1 AND kind=?2", params![item, kind])?;
    }
    conn.execute(
        "INSERT INTO images(item_id, kind, source, prio, path, mtime, selected) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![item, kind, source, prio, crate::util::path_str(&path), now(), select as i64],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Custom poster / background upload (multipart field `file`).
pub async fn upload_image(State(app): State<AppState>, Path((id, kind)): Path<(i64, String)>, mut form: Multipart) -> Result<Json<Value>> {
    let mut data: Option<Vec<u8>> = None;
    while let Some(field) = form.next_field().await.map_err(|e| AppError::bad(e.to_string()))? {
        let bytes = field.bytes().await.map_err(|e| AppError::bad(format!("upload failed: {e}")))?;
        if !bytes.is_empty() {
            data = Some(bytes.to_vec());
            break;
        }
    }
    let data = data.ok_or_else(|| AppError::bad("no file was uploaded"))?;
    let image_id = blocking(|| -> Result<i64> {
        let c = app.db.get()?;
        let exists: Option<i64> = c.query_row("SELECT id FROM items WHERE id=?1", [id], |r| r.get(0)).optional()?;
        if exists.is_none() {
            return Err(AppError::not_found("item not found"));
        }
        add_image(&app, &c, id, &kind, "upload", &data, true)
    })?;
    Ok(Json(json!({ "id": image_id, "url": format!("/api/v1/images/{image_id}") })))
}

pub async fn select_image(State(app): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>> {
    blocking(|| -> Result<()> {
        let c = app.db.get()?;
        let (item, kind): (i64, String) = c
            .query_row("SELECT item_id, kind FROM images WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?
            .ok_or_else(|| AppError::not_found("image not found"))?;
        c.execute("UPDATE images SET selected=(id=?1) WHERE item_id=?2 AND kind=?3", params![id, item, kind])?;
        Ok(())
    })?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn delete_image(State(app): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>> {
    blocking(|| -> Result<()> {
        let c = app.db.get()?;
        let (source, path): (String, String) = c
            .query_row("SELECT source, path FROM images WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?
            .ok_or_else(|| AppError::not_found("image not found"))?;
        if source == "local" {
            return Err(AppError::bad("this image lives next to the media file; remove the file itself to drop it"));
        }
        c.execute("DELETE FROM images WHERE id=?1", [id])?;
        // Only files inside the server's own metadata folder are ever deleted.
        if std::path::Path::new(&path).starts_with(app.cfg.meta_dir()) {
            let _ = std::fs::remove_file(&path);
        }
        Ok(())
    })?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct GenreQuery {
    library: Option<i64>,
    /// Only the genres of titles of this kind (`movie`, `show`).
    kind: Option<String>,
}

pub async fn genres(State(app): State<AppState>, Query(q): Query<GenreQuery>) -> Result<Json<Value>> {
    let list = blocking(|| -> Result<Vec<Value>> {
        let c = app.db.get()?;
        // Counted as a list by that genre shows them: a film the library has twice is one film.
        let single = if q.library.is_some() { model::not_a_copy_in_library("i") } else { model::not_a_copy("i") };
        let mut stmt = c.prepare(&format!(
            "SELECT g.name, COUNT(*) FROM genres g JOIN items i ON i.id=g.item_id
             WHERE (?1 IS NULL OR i.library_id=?1) AND (?2 IS NULL OR i.kind=?2) AND i.hidden=0 AND {single}
             GROUP BY g.name ORDER BY g.name"
        ))?;
        let rows = stmt.query_map(params![q.library, q.kind.as_deref().filter(|k| !k.is_empty())], |r| {
            Ok(json!({ "name": r.get::<_, String>(0)?, "count": r.get::<_, i64>(1)? }))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    })?;
    Ok(Json(json!({ "genres": list })))
}

pub async fn person(State(app): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>> {
    let out = blocking(|| -> Result<Value> {
        let c = app.db.get()?;
        let (name, image): (String, Option<String>) = c
            .query_row("SELECT name, image FROM people WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?
            .ok_or_else(|| AppError::not_found("person not found"))?;
        let items = model::select_items(
            &c,
            &format!(
                "WHERE i.id IN (SELECT item_id FROM credits WHERE person_id=?) AND {} AND {} ORDER BY i.year DESC, i.sort_title",
                model::SHOWN,
                model::not_a_copy("i")
            ),
            &[id.into()],
        )?;
        Ok(json!({ "id": id, "name": name, "image": image.map(|_| format!("/api/v1/people/{id}/image")), "items": items }))
    })?;
    Ok(Json(out))
}

// ───────────────────────────── collections ─────────────────────────────

/// A collection's kinds in the order they are listed: series of films, studios, directors, actors, then the ones
/// people made.
const KIND_ORDER: &str = "CASE c.kind WHEN 'series' THEN 0 WHEN 'studio' THEN 1 WHEN 'director' THEN 2 WHEN 'actor' THEN 3 ELSE 4 END";

/// Whether a collection is about a studio or a person, whose page shows who they are and every film of theirs.
fn about_someone(kind: &str) -> bool {
    matches!(kind, "studio" | "director" | "actor")
}

fn rule_json(rule: Option<&str>) -> Value {
    rule.and_then(Rule::parse).map(|r| json!({ "q": r.q, "kind": r.kind })).unwrap_or(Value::Null)
}

/// The language most of a collection's titles were fetched in: its set's story is shown in that one.
pub(crate) fn language_of(conn: &Connection, collection: i64) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        "SELECT i.meta_lang FROM collection_items ci JOIN items i ON i.id=ci.item_id
         WHERE ci.collection_id=?1 AND i.meta_lang IS NOT NULL GROUP BY i.meta_lang ORDER BY COUNT(*) DESC LIMIT 1",
        [collection],
        |r| r.get(0),
    )
    .optional()
}

/// The pictures of a collection's own, where its set was fetched: `(poster, backdrop)` addresses.
fn own_art(conn: &Connection, id: i64, kind: &str) -> rusqlite::Result<(Option<String>, Option<String>, Option<crate::sets::Stored>)> {
    if kind != "series" {
        return Ok((None, None, None));
    }
    let Some(set) = crate::sets::of_collection(conn, id)? else { return Ok((None, None, None)) };
    let kept = crate::sets::stored(conn, set, language_of(conn, id)?.as_deref())?;
    let url = |name: &str| format!("/api/v1/collections/{id}/art/{name}");
    Ok((
        kept.as_ref().and_then(|k| k.poster.as_ref()).map(|_| url("poster")),
        kept.as_ref().and_then(|k| k.backdrop.as_ref()).map(|_| url("backdrop")),
        kept,
    ))
}

/// The collections there are to show. One a scan, a fetch or the server made is only a collection once it holds two
/// titles: TMDB puts most films in some set, and a set of which the library has a single film says nothing.
pub fn collection_list(conn: &Connection) -> rusqlite::Result<Vec<Value>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT c.id, c.name, c.overview, c.auto, c.kind, c.rule,
                (SELECT COUNT(*) FROM collection_items ci JOIN items i ON i.id=ci.item_id
                 WHERE ci.collection_id=c.id AND i.hidden=0 AND {}) AS n
         FROM collections c WHERE (c.auto=0 OR n >= 2) ORDER BY {KIND_ORDER}, c.name",
        model::not_a_copy("i")
    ))?;
    type Row = (i64, String, Option<String>, i64, String, Option<String>, i64);
    let rows: Vec<Row> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))?
        .collect::<rusqlite::Result<_>>()?;
    // TMDB's ids of the library's films: the posters of a studio's or person's films it lacks fill their card's strip.
    let owned: HashSet<i64> = {
        let mut stmt = conn.prepare("SELECT tmdb_id FROM items WHERE kind='movie' AND tmdb_id IS NOT NULL")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut covers = covers_of_all(conn)?;
    let stored = stored_collections(conn)?;
    // Faces by name, and who the people are, read once and only when a person's collection wants them.
    let mut faces: Option<HashMap<String, i64>> = None;
    let mut known: Option<crate::subjects::Known> = None;
    let mut out = Vec::new();
    for (id, name, overview, auto, kind, rule, count) in rows {
        // Up to four titles for the cover mosaic, and the pictures of those that have one.
        let (titles, pictures) = covers.remove(&id).unwrap_or_default();
        let (mut poster, backdrop, _) = own_art(conn, id, &kind)?;
        // A director's or actor's portrait stands for their collection, a studio's logo for its; beneath it their films,
        // those the library lacks after its own.
        let mut logo = None;
        let mut more: Vec<String> = Vec::new();
        if about_someone(&kind) {
            if known.is_none() && kind != "studio" {
                known = Some(crate::subjects::known_people(conn)?);
            }
            let subject = crate::subjects::of_collection_among(conn, id, known.as_ref())?;
            let kept = match &subject {
                Some(s) => crate::subjects::stored(conn, s.kind, s.tmdb, None)?,
                None => None,
            };
            let image = kept
                .as_ref()
                .and_then(|k| k.image.as_deref())
                .filter(|p| std::path::Path::new(p).is_file())
                .map(|_| format!("/api/v1/collections/{id}/art/image"));
            if kind == "studio" {
                logo = image;
            } else {
                poster = poster.or(image);
                if poster.is_none() {
                    let faces = match &mut faces {
                        Some(faces) => faces,
                        None => faces.insert(faces_by_name(conn)?),
                    };
                    let named = crate::subjects::named(rule.as_deref(), &name);
                    poster = faces.get(&search_key(&[Some(&named)])).map(|id| format!("/api/v1/people/{id}/image"));
                }
            }
            if let Some(kept) = &kept {
                more = crate::subjects::missing_posters(kept, id, &owned, 3usize.saturating_sub(titles));
            }
        }
        out.push(json!({
            "id": id, "name": name, "overview": overview, "auto": auto != 0, "kind": kind, "rule": rule_json(rule.as_deref()),
            "count": count, "poster": poster, "backdrop": backdrop, "logo": logo,
            // The storage service all its films are kept with, where none is on the server's own disks.
            "source": stored.get(&id),
            // Those of them that have a picture: a film without artwork has none to put in the mosaic.
            "covers": pictures,
            "more": more,
        }));
    }
    Ok(out)
}

/// The collections whose films are all kept with one storage service, each with that service (`dropbox`): a show
/// among them counts by its episodes. Nothing is looked at while no library has a folder at a service.
fn stored_collections(conn: &rusqlite::Connection) -> rusqlite::Result<HashMap<i64, String>> {
    let any: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM cloud_files)", [], |r| r.get(0))?;
    if !any {
        return Ok(HashMap::new());
    }
    let mut stmt = conn.prepare(
        "SELECT ci.collection_id,
                CASE WHEN COUNT(*)>0 AND COUNT(*)=COUNT(cs.id) AND MIN(cs.service)=MAX(cs.service) THEN MIN(cs.service) END
           FROM collection_items ci
           JOIN files f ON f.role='main' AND (f.item_id=ci.item_id OR f.item_id IN (SELECT e.id FROM items e WHERE e.root_id=ci.item_id))
           LEFT JOIN cloud_files cf ON cf.path=f.path LEFT JOIN cloud_sources cs ON cs.id=cf.source_id
          GROUP BY ci.collection_id",
    )?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?)))?;
    Ok(rows.flatten().filter_map(|(id, service)| service.map(|s| (id, s))).collect())
}

/// Every collection's first four titles (by year, then title) that anyone may see and that are no copy of another
/// film: how many, and the pictures of those that have one, as a card shows them. One query for all of them: one
/// for each collection in turn made the home page take half a second with five hundred series on one core.
fn covers_of_all(conn: &Connection) -> rusqlite::Result<HashMap<i64, (usize, Vec<String>)>> {
    let sql = format!(
        "WITH firsts AS (
           SELECT collection_id, item_id, n FROM (
             SELECT ci.collection_id, ci.item_id,
                    ROW_NUMBER() OVER (PARTITION BY ci.collection_id ORDER BY i.year, i.sort_title, i.id) AS n
             FROM collection_items ci JOIN items i ON i.id=ci.item_id LEFT JOIN items r ON r.id=i.root_id
             WHERE {shown} AND {single})
           WHERE n <= 4)
         SELECT f.collection_id, i.id, i.kind, i.added_at, {poster}, {backdrop}, {thumb}, {root_poster}
         FROM firsts f JOIN items i ON i.id=f.item_id ORDER BY f.collection_id, f.n",
        shown = model::SHOWN,
        single = model::not_a_copy("i"),
        poster = model::best_image("i.id", "poster"),
        backdrop = model::best_image("i.id", "backdrop"),
        thumb = model::best_image("i.id", "thumb"),
        root_poster = model::best_image("i.root_id", "poster"),
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query([])?;
    let mut out: HashMap<i64, (usize, Vec<String>)> = HashMap::new();
    while let Some(r) = rows.next()? {
        let (collection, id, kind): (i64, i64, String) = (r.get(0)?, r.get(1)?, r.get(2)?);
        let art = model::Art {
            poster: model::image_url(r.get(4)?),
            backdrop: model::image_url(r.get(5)?),
            thumb: model::image_url(r.get(6)?),
            logo: None,
            root_poster: model::image_url(r.get(7)?),
            // Not asked for: no card's cover is a backdrop.
            root_backdrop: None,
        };
        let images = model::pictures_of(id, &kind, r.get(3)?, art);
        let entry = out.entry(collection).or_default();
        entry.0 += 1;
        entry.1.extend(images.poster.or(images.thumb));
    }
    Ok(out)
}

/// The face the library's credits came with for a person of this name: their card's picture before TMDB tells who
/// they are.
/// The person with a picture whom each name stands for, by the name folded as searches fold it: the best known of
/// several of one name. One pass over the people: looking each collection's person up in turn folded every name
/// there is again for each of them.
fn faces_by_name(conn: &Connection) -> rusqlite::Result<HashMap<String, i64>> {
    let mut stmt = conn.prepare("SELECT id, name FROM people WHERE image IS NOT NULL ORDER BY popularity DESC, id")?;
    let mut rows = stmt.query([])?;
    let mut faces = HashMap::new();
    while let Some(r) = rows.next()? {
        let (id, name): (i64, String) = (r.get(0)?, r.get(1)?);
        faces.entry(search_key(&[Some(&name)])).or_insert(id);
    }
    Ok(faces)
}

pub async fn collections(State(app): State<AppState>) -> Result<Json<Value>> {
    let list = blocking(|| -> Result<_> { Ok(collection_list(&*app.db.get()?)?) })?;
    Ok(Json(json!({ "collections": list })))
}

#[derive(Deserialize)]
pub struct RuleBody {
    q: String,
    kind: Option<String>,
}

#[derive(Deserialize)]
pub struct CollectionBody {
    name: Option<String>,
    overview: Option<String>,
    /// A search the collection keeps to; an empty `q` makes it a plain collection again.
    rule: Option<RuleBody>,
    /// When making one: `studio`, `director` or `actor` for everything of theirs, `custom` (or nothing) for one's own.
    kind: Option<String>,
    /// When making a studio's or person's: TMDB's id of whom someone chose from what TMDB found.
    tmdb: Option<i64>,
}

fn rule_of(body: &RuleBody) -> Option<Rule> {
    let q = body.q.trim();
    let kind = body.kind.as_deref().map(str::trim).filter(|k| !k.is_empty()).map(str::to_string);
    (!q.is_empty()).then(|| Rule { q: q.to_string(), kind, except: Vec::new() })
}

pub async fn create_collection(State(app): State<AppState>, Json(b): Json<CollectionBody>) -> Result<Json<Value>> {
    let name = b.name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).ok_or_else(|| AppError::bad("name is required"))?;
    match b.kind.as_deref() {
        Some(kind) if about_someone(kind) => {
            let (id, made) = blocking(|| about_collection(&app, kind, &name, b.tmdb))?;
            if made {
                look_up_soon(&app, id);
            }
            return Ok(Json(json!({ "id": id, "existing": !made })));
        }
        None | Some("custom") => {}
        Some(other) => {
            return Err(AppError::bad(format!("\"{other}\" is not a kind of collection one makes: studio, director, actor or custom")))
        }
    }
    let rule = b.rule.as_ref().and_then(rule_of);
    let id = blocking(|| -> Result<i64> {
        let c = app.db.get()?;
        if let Some(existing) = c.query_row("SELECT id FROM collections WHERE name=?1", [&name], |r| r.get::<_, i64>(0)).optional()? {
            if rule.is_some() {
                return Err(AppError::bad(format!("there is already a collection called \"{name}\"")));
            }
            return Ok(existing);
        }
        c.execute(
            "INSERT INTO collections(name, overview, auto, created_at, kind, rule) VALUES(?1, ?2, 0, ?3, 'custom', ?4)",
            params![name, b.overview, now(), rule.as_ref().map(Rule::to_json)],
        )?;
        let id = c.last_insert_rowid();
        if let Some(rule) = &rule {
            crate::smart::undismiss(&c, &rule.q)?;
            crate::smart::refresh_one(&c, id)?;
        }
        Ok(id)
    })?;
    Ok(Json(json!({ "id": id })))
}

/// The studios' and people's collections there are, and every collection's name: who has one already, or could not
/// have one under their name.
struct Taken {
    /// `(id, kind, name, what its search goes by, TMDB's id of whom someone chose)`, the words folded.
    all: Vec<(i64, String, String, String, Option<i64>)>,
}

impl Taken {
    fn load(conn: &Connection) -> rusqlite::Result<Taken> {
        let mut stmt = conn.prepare("SELECT id, kind, name, rule, tmdb_id FROM collections")?;
        let rows = stmt.query_map([], |r| {
            let (name, rule): (String, Option<String>) = (r.get(2)?, r.get(3)?);
            let value = crate::subjects::named(rule.as_deref(), &name);
            Ok((r.get(0)?, r.get(1)?, search_key(&[Some(&name)]), search_key(&[Some(&value)]), r.get(4)?))
        })?;
        Ok(Taken { all: rows.collect::<rusqlite::Result<_>>()? })
    }

    /// The collection of a director or actor of this name or TMDB id, or any of the name.
    fn person(&self, name: &str, tmdb: Option<i64>) -> Option<i64> {
        let folded = search_key(&[Some(name)]);
        self.all
            .iter()
            .find(|(_, kind, own, value, chosen)| {
                *own == folded
                    || (matches!(kind.as_str(), "director" | "actor") && (*value == folded || (tmdb.is_some() && *chosen == tmdb)))
            })
            .map(|c| c.0)
    }

    /// The collection of a studio of this name or TMDB id, one whose search finds it ("ghibli" finds Studio Ghibli),
    /// or any of the name.
    fn studio(&self, name: &str, tmdb: Option<i64>) -> Option<i64> {
        let folded = search_key(&[Some(name)]);
        self.all
            .iter()
            .find(|(_, kind, own, value, chosen)| {
                *own == folded
                    || (kind == "studio"
                        && (*value == folded
                            || (value.chars().count() >= 3 && folded.contains(value.as_str()))
                            || (tmdb.is_some() && *chosen == tmdb)))
            })
            .map(|c| c.0)
    }
}

/// Makes a studio's, director's or actor's collection someone asked for: every film of theirs the library has or gets,
/// whether or not the server would have made it. `(id, made)`: the one there is already, where there is one.
fn about_collection(app: &AppState, kind: &str, name: &str, tmdb: Option<i64>) -> Result<(i64, bool)> {
    use crate::search::{term, Field};
    let c = app.db.get()?;
    let taken = Taken::load(&c)?;
    let existing = if kind == "studio" { taken.studio(name, tmdb) } else { taken.person(name, tmdb) };
    if let Some(id) = existing {
        return Ok((id, false));
    }
    let field = match kind {
        "studio" => Field::Studio,
        "director" => Field::Director,
        _ => Field::Actor,
    };
    let rule = Rule { q: term(field, name), kind: Some("movie".into()), except: Vec::new() };
    c.execute(
        "INSERT INTO collections(name, auto, created_at, kind, rule, tmdb_id) VALUES(?1, 0, ?2, ?3, ?4, ?5)",
        params![name, now(), kind, rule.to_json(), tmdb],
    )?;
    let id = c.last_insert_rowid();
    crate::smart::undismiss(&c, &rule.q)?;
    crate::smart::refresh_one(&c, id)?;
    Ok((id, true))
}

/// Asks TMDB about a studio or person someone just made a collection of, in the background: who they are, their
/// films and pictures, then the videos the settings ask for. Nothing happens offline or without a TMDB key.
fn look_up_soon(app: &AppState, id: i64) {
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        let Ok(lang) = crate::subjects::language_for(&app, id) else { return };
        match crate::subjects::fetch(&app, id, &lang, false) {
            Ok(Some(_)) => {
                // TMDB now says which films are theirs: the library's own of those join, whatever their credits say.
                if let Err(e) = app.db.get().map_err(AppError::from).and_then(|c| Ok(crate::smart::refresh_one(&c, id)?)) {
                    tracing::warn!("could not look for the films of collection {id}: {}", e.message());
                }
                let kinds = crate::pull::media_setting(&app.db);
                if let Err(e) = crate::subjects::extras(&app, id, &kinds, false) {
                    tracing::warn!("could not look for the videos of collection {id}: {}", e.message());
                }
            }
            Ok(None) => {}
            Err(e) => tracing::info!("could not ask TMDB about collection {id}: {}", e.message()),
        }
    });
}

#[derive(Deserialize)]
pub struct CandidateQuery {
    /// `studio`, `director` or `actor`.
    kind: String,
    /// What has been typed of a name so far.
    #[serde(default)]
    q: String,
    /// `library` or `tmdb`: one list alone, the library's coming at once and TMDB's when it answers.
    only: Option<String>,
}

/// TMDB is asked about a name once this much of it is typed.
const TMDB_AFTER: usize = 2;

/// Studios, directors or actors someone could make a collection of: the library's own, those with the most films
/// first, and, for a name typed, whoever TMDB knows by it, before the library has a film of theirs. Each says whether
/// they have a collection already.
pub async fn collection_candidates(State(app): State<AppState>, Query(q): Query<CandidateQuery>) -> Result<Json<Value>> {
    let role = q.kind.trim().to_string();
    if !about_someone(&role) {
        return Err(AppError::bad("kind is studio, director or actor"));
    }
    let typed = q.q.trim().to_string();
    let (library, taken) = blocking(|| -> Result<(Vec<Value>, Taken)> {
        let c = app.db.get()?;
        let taken = Taken::load(&c)?;
        Ok((library_candidates(&c, &role, &typed, &taken)?, taken))
    })?;
    let (mut found, mut note) = (Vec::new(), None);
    if typed.chars().count() >= TMDB_AFTER && q.only.as_deref() != Some("library") {
        let (app2, role2, typed2) = (app.clone(), role.clone(), typed.clone());
        match tokio::task::spawn_blocking(move || tmdb_candidates(&app2, &role2, &typed2)).await? {
            Ok(list) => found = list,
            Err(e) => note = Some(e.message()),
        }
    }
    // Whoever the library has already comes once, from the library.
    let known: Vec<(Option<i64>, String)> = library.iter().map(|v| (v["tmdb"].as_i64(), search_key(&[v["name"].as_str()]))).collect();
    let tmdb: Vec<Value> = found
        .into_iter()
        .filter(|v| {
            let (id, name) = (v["tmdb"].as_i64(), search_key(&[v["name"].as_str()]));
            !known.iter().any(|(k, n)| (id.is_some() && *k == id) || *n == name)
        })
        .map(|mut v| {
            let (name, id) = (v["name"].as_str().unwrap_or_default().to_string(), v["tmdb"].as_i64());
            v["collection"] = json!(if role == "studio" { taken.studio(&name, id) } else { taken.person(&name, id) });
            v
        })
        .collect();
    let library = if q.only.as_deref() == Some("tmdb") { Vec::new() } else { library };
    Ok(Json(json!({ "kind": role, "library": library, "tmdb": tmdb, "tmdb_note": note })))
}

/// How many the library's list gives at most.
const MOST_CANDIDATES: i64 = 40;

/// The library's studios, directors or actors, the most films first, those whose name has what was typed.
fn library_candidates(conn: &Connection, role: &str, typed: &str, taken: &Taken) -> Result<Vec<Value>> {
    let folded = search_key(&[Some(typed)]);
    let like = format!("%{}%", folded.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
    let mut out = Vec::new();
    if role == "studio" {
        let mut stmt = conn.prepare(&format!(
            "SELECT co.name, MAX(co.tmdb_id), COUNT(DISTINCT i.id) AS films FROM companies co JOIN items i ON i.id=co.item_id
             WHERE i.kind='movie' AND i.hidden=0 AND {} AND kt_fold(co.name) LIKE ?1 ESCAPE '\\'
             GROUP BY co.name ORDER BY films DESC, co.name LIMIT ?2",
            model::not_a_copy("i")
        ))?;
        let rows = stmt.query_map(params![like, MOST_CANDIDATES], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?, r.get::<_, i64>(2)?))
        })?;
        for row in rows {
            let (name, tmdb, films) = row?;
            out.push(json!({ "name": name, "films": films, "tmdb": tmdb, "image": null, "collection": taken.studio(&name, tmdb) }));
        }
    } else {
        let mut stmt = conn.prepare(&format!(
            "SELECT pe.id, pe.name, pe.image IS NOT NULL, pe.tmdb_id, COUNT(DISTINCT i.id) AS films
             FROM credits cr JOIN people pe ON pe.id=cr.person_id JOIN items i ON i.id=cr.item_id
             WHERE cr.role=?1 AND i.kind='movie' AND i.hidden=0 AND {}
               AND (kt_fold(pe.name) LIKE ?2 ESCAPE '\\'
                    OR pe.tmdb_id IN (SELECT o.tmdb_id FROM people o WHERE o.tmdb_id IS NOT NULL AND kt_fold(o.name) LIKE ?2 ESCAPE '\\'))
             GROUP BY pe.id ORDER BY films DESC, pe.popularity DESC, pe.name LIMIT ?3",
            model::not_a_copy("i")
        ))?;
        let rows = stmt.query_map(params![role, like, MOST_CANDIDATES], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, bool>(2)?, r.get::<_, Option<i64>>(3)?, r.get::<_, i64>(4)?))
        })?;
        for row in rows {
            let (id, name, face, tmdb, films) = row?;
            out.push(json!({
                "name": name, "films": films, "tmdb": tmdb,
                "image": face.then(|| format!("/api/v1/people/{id}/image")),
                "collection": taken.person(&name, tmdb),
            }));
        }
        let language: String = conn
            .query_row("SELECT value FROM settings WHERE key='tmdb.language'", [], |r| r.get(0))
            .optional()?
            .and_then(|v: String| crate::lang::setting(&v))
            .unwrap_or_else(|| crate::lang::AUTO.to_string());
        out = one_entry_a_person(out, &language);
    }
    Ok(out)
}

/// One person is offered once, whatever their films call them: films fetched in two languages credit "Amy Poehler"
/// and "Эми Полер", and TMDB's id says they are one. Their films are counted together, under the name the language
/// chosen for titles writes them by, or with each title in its own language, the name most of their films give.
fn one_entry_a_person(list: Vec<Value>, language: &str) -> Vec<Value> {
    let chosen = (language != crate::lang::AUTO).then_some(language);
    let mut out: Vec<Value> = Vec::new();
    for v in list {
        let same = v["tmdb"].as_i64().and_then(|id| out.iter().position(|o| o["tmdb"].as_i64() == Some(id)));
        let Some(at) = same else {
            out.push(v);
            continue;
        };
        // The list comes with the most films first: what is there already is the spelling most films give.
        let o = &mut out[at];
        let written = |x: &Value| chosen.is_some_and(|tag| crate::lang::written_like(tag, x["name"].as_str().unwrap_or("")));
        if written(&v) && !written(o) {
            o["name"] = v["name"].clone();
        }
        o["films"] = json!(o["films"].as_i64().unwrap_or(0) + v["films"].as_i64().unwrap_or(0));
        for field in ["image", "collection"] {
            if o[field].is_null() {
                o[field] = v[field].clone();
            }
        }
    }
    out.sort_by_key(|o| std::cmp::Reverse(o["films"].as_i64().unwrap_or(0)));
    out
}

/// Whoever TMDB knows by a name: those in the line of work asked for first, the best known first among them.
fn tmdb_candidates(app: &AppState, role: &str, typed: &str) -> Result<Vec<Value>> {
    let lang = crate::lang::for_title(&crate::lang::stored(&app.db), "", typed).tag;
    let tmdb = crate::tmdb::Tmdb::from_settings(&app.cfg, &app.db)?.in_language(&lang);
    let text = |v: &Value| v.as_str().map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
    let picture = |v: &Value| {
        v.as_str()
            .filter(|p| !p.to_ascii_lowercase().ends_with(".svg"))
            .map(|p| format!("/api/v1/collections/candidates/picture?path={}", crate::util::url_encode(p)))
    };
    const MOST: usize = 12;
    if role == "studio" {
        return Ok(tmdb
            .search_company(typed)?
            .iter()
            .filter_map(|co| {
                Some(json!({
                    "tmdb": co["id"].as_i64()?, "name": text(&co["name"])?, "image": picture(&co["logo_path"]),
                    "country": text(&co["origin_country"]),
                }))
            })
            .take(MOST)
            .collect());
    }
    let department = if role == "director" { "Directing" } else { "Acting" };
    let mut people = tmdb.search_person(typed)?;
    people.sort_by_key(|p| p["known_for_department"].as_str() != Some(department));
    Ok(people
        .iter()
        .filter_map(|p| {
            let known_for: Vec<String> = p["known_for"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|w| text(&w["title"]).or_else(|| text(&w["name"])))
                .take(3)
                .collect();
            Some(json!({
                "tmdb": p["id"].as_i64()?, "name": text(&p["name"])?, "image": picture(&p["profile_path"]),
                "department": text(&p["known_for_department"]), "known_for": known_for,
            }))
        })
        .take(MOST)
        .collect())
}

#[derive(Deserialize)]
pub struct CandidatePicture {
    path: String,
}

/// A face or logo TMDB found for a name, while someone chooses whom to make a collection of: through the server, as
/// every picture the web client shows.
pub async fn candidate_picture(State(app): State<AppState>, Query(q): Query<CandidatePicture>) -> Result<axum::response::Response> {
    use axum::response::IntoResponse;
    let mime = if q.path.to_ascii_lowercase().ends_with(".png") { "image/png" } else { "image/jpeg" };
    let bytes = tokio::task::spawn_blocking(move || crate::tmdb::Tmdb::from_settings(&app.cfg, &app.db)?.image(&q.path, "w185")).await??;
    Ok(([(axum::http::header::CONTENT_TYPE, mime), (axum::http::header::CACHE_CONTROL, "private, max-age=604800")], bytes).into_response())
}

/// A collection with everything its page shows: its titles in order, the story and pictures of its set, its theme,
/// every film of the set (those the library lacks and those still to come too), a few facts, what to watch next, and
/// the people who come back from film to film.
pub async fn collection(State(app): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>> {
    let out = blocking(|| -> Result<Value> {
        let c = app.db.get()?;
        let (name, overview, auto, kind, rule): (String, Option<String>, i64, String, Option<String>) = c
            .query_row("SELECT name, overview, auto, kind, rule FROM collections WHERE id=?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .optional()?
            .ok_or_else(|| AppError::not_found("collection not found"))?;
        let items = model::select_items(
            &c,
            &format!(
                "JOIN collection_items ci ON ci.item_id=i.id AND ci.collection_id=? WHERE {} AND {}
                 ORDER BY ci.ord, i.year IS NULL, i.year, i.sort_title",
                model::SHOWN,
                model::not_a_copy("i")
            ),
            &[id.into()],
        )?;
        let (poster, backdrop, kept) = own_art(&c, id, &kind)?;
        let set = kept.as_ref().map(|k| k.tmdb_id);
        let poster = poster.or_else(|| items.iter().find_map(|i| i.images.poster.clone()));
        // A picture fetched for one of its films where the set has none of its own; never a frame of a video.
        let backdrop =
            backdrop.or_else(|| items.iter().find_map(|i| i.images.backdrop.clone().filter(|b| b.starts_with("/api/v1/images/"))));

        // Its own theme, or the first of its films that has one.
        let own_theme: Option<String> = match set {
            Some(set) => {
                c.query_row("SELECT path FROM set_themes WHERE tmdb_id=?1 AND path IS NOT NULL", [set], |r| r.get(0)).optional()?
            }
            None => None,
        };
        // `format` is the file's extension, for players that have to be told (m4a, mp3…).
        let format = |path: &str| crate::scan::names::ext_of(std::path::Path::new(path));
        let mut theme = own_theme
            .as_deref()
            .map(|path| json!({ "url": format!("/api/v1/collections/{id}/theme"), "own": true, "format": format(path) }));
        if theme.is_none() {
            let mut stmt = c.prepare_cached(
                "SELECT id, path FROM files WHERE item_id=?1 AND role='music' ORDER BY (extra_type='soundtrack'), id LIMIT 1",
            )?;
            for item in &items {
                if let Some((file, path)) = stmt.query_row([item.id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))).optional()? {
                    theme = Some(json!({
                        "url": format!("/api/v1/files/{file}/stream"), "own": false, "from": item.title, "format": format(&path),
                    }));
                    break;
                }
            }
        }

        // Every film of the set, the library's own where it has it.
        let today = crate::util::today();
        let mut parts: Vec<Value> = Vec::new();
        // A studio's or person's: who they are, every film of theirs, their pictures and videos, theme and wallpaper.
        let someone = if about_someone(&kind) { crate::subjects::page(&c, id, language_of(&c, id)?.as_deref(), &items)? } else { None };
        if let Some(page) = &someone {
            parts = page.parts.clone();
        }
        if let Some(kept) = &kept {
            let mut owned_by_tmdb = c.prepare_cached(&format!(
                "SELECT i.id FROM items i WHERE i.kind='movie' AND i.tmdb_id=?1 AND i.hidden=0 AND {} ORDER BY i.id LIMIT 1",
                model::not_a_copy("i")
            ))?;
            for p in &kept.parts {
                let owned: Option<i64> = owned_by_tmdb.query_row([p.tmdb], |r| r.get(0)).optional()?;
                let item = match owned {
                    Some(own) => match items.iter().find(|i| i.id == own) {
                        Some(i) => Some(i.clone()),
                        None => model::get_summary(&c, own)?,
                    },
                    None => None,
                };
                let upcoming = item.is_none() && p.date.as_deref().is_none_or(|d| d > today.as_str());
                parts.push(json!({
                    "tmdb": p.tmdb,
                    "title": item.as_ref().map(|i| i.title.clone()).unwrap_or_else(|| p.title.clone()),
                    "year": p.date.as_deref().and_then(|d| d.get(..4)).and_then(|y| y.parse::<i32>().ok()),
                    "date": p.date,
                    "overview": item.as_ref().and_then(|i| i.overview.clone()).or_else(|| p.overview.clone()),
                    "rating": p.rating,
                    "poster": match &item {
                        Some(i) => i.images.poster.clone(),
                        None => p.poster.as_ref().map(|_| format!("/api/v1/collections/{id}/art/part-{}", p.tmdb)),
                    },
                    "upcoming": upcoming,
                    "item": item,
                }));
            }
        }

        // A few facts about the whole collection.
        let years: Vec<i32> = items.iter().filter_map(|i| i.year).collect();
        let ratings: Vec<f64> = items.iter().filter_map(|i| i.rating).collect();
        let played = |i: &model::ItemSummary| i.state.as_ref().is_some_and(|s| s.played);
        let missing = parts.iter().filter(|p| p["item"].is_null() && p["upcoming"] == false).count();
        let upcoming = parts.iter().filter(|p| p["upcoming"] == true).count();
        let facts = json!({
            "count": items.len(),
            "first_year": years.iter().min(),
            "last_year": years.iter().max(),
            "runtime": items.iter().filter_map(|i| i.duration).filter(|d| *d > 0.0).sum::<f64>().round(),
            "rating": (!ratings.is_empty()).then(|| (ratings.iter().sum::<f64>() / ratings.len() as f64 * 10.0).round() / 10.0),
            "watched": items.iter().filter(|i| played(i)).count(),
            "parts": (!parts.is_empty()).then_some(parts.len()),
            "missing": missing,
            "upcoming": upcoming,
        });
        // What to watch next: one already begun, else the first not yet watched, in the collection's order.
        let playable = |i: &&model::ItemSummary| matches!(i.kind.as_str(), "movie" | "episode" | "video");
        let next = items
            .iter()
            .filter(playable)
            .find(|i| i.state.as_ref().is_some_and(|s| !s.played && s.position > 20.0))
            .or_else(|| items.iter().filter(playable).find(|i| !played(i)));

        // People who come back from film to film: in two or more of them.
        let mut people: Vec<Value> = Vec::new();
        if items.len() >= 2 {
            let ids = items.iter().map(|i| i.id.to_string()).collect::<Vec<_>>().join(",");
            let mut stmt = c.prepare(&format!(
                "SELECT pe.id, pe.name, pe.image, cr.role, COUNT(DISTINCT cr.item_id) AS n, MIN(cr.ord) AS o
                 FROM credits cr JOIN people pe ON pe.id=cr.person_id
                 WHERE cr.item_id IN ({ids}) AND cr.role IN ('director', 'writer', 'actor')
                 GROUP BY pe.id, cr.role HAVING n >= 2
                 ORDER BY CASE cr.role WHEN 'director' THEN 0 WHEN 'writer' THEN 1 ELSE 2 END, n DESC, o LIMIT 40"
            ))?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })?;
            for row in rows {
                let (person, who, image, role, films) = row?;
                // A director's or actor's own collection does not list them again.
                if (kind == "director" || kind == "actor") && who == name {
                    continue;
                }
                if let Some(p) = people.iter_mut().find(|p| p["id"] == person) {
                    if let Some(roles) = p["roles"].as_array_mut() {
                        roles.push(json!(role));
                    }
                    if p["films"].as_i64() < Some(films) {
                        p["films"] = json!(films);
                    }
                } else if people.len() < 18 {
                    people.push(json!({
                        "id": person, "name": who, "roles": [role], "films": films,
                        "image": image.map(|_| format!("/api/v1/people/{person}/image")),
                    }));
                }
            }
        }
        let genres: Vec<String> = if items.is_empty() {
            Vec::new()
        } else {
            let ids = items.iter().map(|i| i.id.to_string()).collect::<Vec<_>>().join(",");
            let mut stmt =
                c.prepare(&format!("SELECT name FROM genres WHERE item_id IN ({ids}) GROUP BY name ORDER BY COUNT(*) DESC, name LIMIT 4"))?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        // What a studio's or person's own page has: their theme before any film's, their wallpaper before any film's
        // picture, a person's portrait as the collection's poster.
        let (subject, photos, extras) = match &someone {
            Some(p) => (Some(p.subject.clone()), p.photos.clone(), p.extras.clone()),
            None => (None, Vec::new(), Vec::new()),
        };
        let theme = someone.as_ref().and_then(|p| p.theme.clone()).or(theme);
        let backdrop = someone.as_ref().and_then(|p| p.wallpaper.clone()).or(backdrop);
        let poster = someone.as_ref().filter(|p| p.kind == crate::subjects::PERSON).and_then(|p| p.portrait.clone()).or(poster);
        let jobs = match (&someone, set) {
            (Some(p), _) => app.pull.subject_jobs(p.kind, p.tmdb),
            (None, Some(s)) => app.pull.set_jobs(s),
            (None, None) => Vec::new(),
        };
        let overview = overview
            .or_else(|| kept.as_ref().and_then(|k| k.overview.clone()))
            .or_else(|| subject.as_ref().and_then(|s| s["overview"].as_str().map(str::to_string)));
        Ok(json!({
            "id": id, "name": name, "kind": kind, "auto": auto != 0, "rule": rule_json(rule.as_deref()),
            "overview": overview,
            "items": items, "poster": poster, "backdrop": backdrop, "theme": theme,
            "parts": parts, "facts": facts, "next": next, "people": people, "genres": genres,
            "set": set.or(if kind == "series" { crate::sets::of_collection(&c, id)? } else { None }),
            "subject": subject, "photos": photos, "extras": extras,
            "fetched": kept.is_some() || someone.is_some(),
            "language": kept.as_ref().map(|k| k.lang.clone()).or_else(|| subject.as_ref().and_then(|s| s["language"].as_str().map(str::to_string))),
            "jobs": jobs,
        }))
    })?;
    Ok(Json(out))
}

/// Fetches a series' set from TMDB again, with its pictures and every film of it, and looks for its theme. For a
/// studio or person: who they are and every film of theirs, their pictures, and their theme, trailers of the films
/// the library lacks, and interviews and documentaries about them.
/// How many of the library's titles a collection shows.
fn titles_in(conn: &Connection, id: i64) -> rusqlite::Result<i64> {
    conn.query_row(
        &format!(
            "SELECT COUNT(*) FROM collection_items ci JOIN items i ON i.id=ci.item_id WHERE ci.collection_id=?1 AND i.hidden=0 AND {}",
            model::not_a_copy("i")
        ),
        [id],
        |r| r.get(0),
    )
}

#[derive(Deserialize)]
pub struct FetchCollectionBody {
    /// A studio's or person's: false asks who they are and which films are theirs, without their theme and videos.
    videos: Option<bool>,
}

/// Fetches a collection's set, or its studio or person, from TMDB again. A studio's or person's first looks through
/// the library again, offline too: films added since join it, under whatever name their credits give.
pub async fn collection_fetch(
    State(app): State<AppState>,
    Path(id): Path<i64>,
    body: Option<Json<FetchCollectionBody>>,
) -> Result<Json<Value>> {
    let videos = body.and_then(|b| b.0.videos).unwrap_or(true);
    let kind: String = blocking(|| -> Result<String> {
        app.db
            .get()?
            .query_row("SELECT kind FROM collections WHERE id=?1", [id], |r| r.get(0))
            .optional()?
            .ok_or_else(|| AppError::not_found("collection not found"))
    })?;
    if about_someone(&kind) {
        let before = blocking(|| -> Result<i64> {
            let c = app.db.get()?;
            let before = titles_in(&c, id)?;
            crate::smart::refresh_one(&c, id)?;
            Ok(before)
        })?;
        let app2 = app.clone();
        let asked = tokio::task::spawn_blocking(move || -> Result<(bool, usize, Option<String>)> {
            let lang = crate::subjects::language_for(&app2, id)?;
            if crate::subjects::fetch(&app2, id, &lang, true)?.is_none() {
                return Ok((false, 0, None));
            }
            // What TMDB lists as theirs may have changed.
            crate::smart::refresh_one(&*app2.db.get()?, id)?;
            if !videos {
                return Ok((true, 0, None));
            }
            let all = ["theme".to_string(), "trailer".to_string(), "extras".to_string()];
            match crate::subjects::extras(&app2, id, &all, true) {
                Ok(n) => Ok((true, n, None)),
                Err(e) => Ok((true, 0, Some(e.message()))),
            }
        })
        .await?;
        let (found, queued, note) = match asked {
            Ok(done) => done,
            // Looking through the library is done; TMDB could not be asked (offline, no key, no network).
            Err(e) if !videos => (false, 0, Some(e.message())),
            Err(e) => return Err(e),
        };
        if !found && videos {
            return Err(AppError::bad("TMDB does not know who this is yet: fetch the details of one of the collection's films first"));
        }
        let films = blocking(|| -> Result<i64> { Ok(titles_in(&*app.db.get()?, id)?) })?;
        return Ok(Json(json!({
            "ok": true, "queued": queued, "note": note, "found": found, "films": films, "added": (films - before).max(0),
        })));
    }
    let (set, name, language) = blocking(|| -> Result<(Option<i64>, String, String)> {
        let c = app.db.get()?;
        let name: String = c
            .query_row("SELECT name FROM collections WHERE id=?1", [id], |r| r.get(0))
            .optional()?
            .ok_or_else(|| AppError::not_found("collection not found"))?;
        let language = match language_of(&c, id)? {
            Some(l) => l,
            None => crate::lang::for_title(&crate::lang::stored(&app.db), "", &name).tag,
        };
        Ok((crate::sets::of_collection(&c, id)?, name, language))
    })?;
    let set = set.ok_or_else(|| AppError::bad("TMDB keeps none of its films in a set: fetch the details of its films first"))?;
    let app2 = app.clone();
    let theme = tokio::task::spawn_blocking(move || -> Result<bool> {
        crate::sets::fetch(&app2, set, &language, true)?;
        if !crate::autofetch::downloader_there(&app2) {
            return Ok(false);
        }
        match crate::sets::theme(&app2, set, &name, true) {
            Ok(queued) => Ok(queued),
            Err(e) => {
                tracing::warn!("the theme of the set of films {set}: {}", e.message());
                Ok(false)
            }
        }
    })
    .await??;
    Ok(Json(json!({ "ok": true, "theme": theme })))
}

pub async fn collection_art(
    State(app): State<AppState>,
    Path((id, name)): Path<(i64, String)>,
    Query(q): Query<super::play::ImageQuery>,
    req: axum::extract::Request,
) -> Result<axum::response::Response> {
    let path = blocking(|| -> Result<std::path::PathBuf> {
        let c = app.db.get()?;
        let kind: String = c.query_row("SELECT kind FROM collections WHERE id=?1", [id], |r| r.get(0)).optional()?.unwrap_or_default();
        if about_someone(&kind) {
            return crate::subjects::picture(&app.cfg, &c, id, &name);
        }
        let set = crate::sets::of_collection(&c, id)?.ok_or_else(|| AppError::not_found("this collection has no pictures of its own"))?;
        crate::sets::picture(&app.cfg, &c, set, &name, language_of(&c, id)?.as_deref())
    })?;
    let r = app.images.resized(&path, q.w.unwrap_or(780)).await?;
    Ok(super::play::send_rendered(r, req).await)
}

#[derive(Deserialize)]
pub struct MediaQuery {
    #[serde(default)]
    w: Option<u32>,
    /// A still from a video, for its card.
    #[serde(default)]
    frame: Option<String>,
}

/// One of the pictures, videos or the theme of a studio's or person's page. Pictures come at the width asked for;
/// `?frame` sends a still from a video instead, cut once and kept.
pub async fn collection_media(
    State(app): State<AppState>,
    Path((id, media)): Path<(i64, i64)>,
    Query(q): Query<MediaQuery>,
    req: axum::extract::Request,
) -> Result<axum::response::Response> {
    let (path, what, duration) = blocking(|| crate::subjects::media_file(&*app.db.get()?, id, media))?;
    if !path.is_file() {
        return Err(AppError::not_found("the file is missing in the data folder"));
    }
    if q.frame.is_some() {
        if !matches!(what.as_str(), "trailer" | "interview" | "documentary") {
            return Err(AppError::not_found("only a video has stills"));
        }
        let r = app.images.frame(&path, duration.unwrap_or(0.0), false, q.w.unwrap_or(480)).await?;
        return Ok(super::play::send_rendered(r, req).await);
    }
    if matches!(what.as_str(), "photo" | "logo" | "wallpaper") {
        let r = app.images.resized(&path, q.w.unwrap_or(if what == "wallpaper" { 1280 } else { 500 })).await?;
        return Ok(super::play::send_rendered(r, req).await);
    }
    let mime = match crate::scan::names::ext_of(&path).as_str() {
        "mp4" | "m4v" => Some("video/mp4"),
        "m4a" => Some("audio/mp4"),
        "mp3" => Some("audio/mpeg"),
        "ogg" | "oga" | "opus" => Some("audio/ogg"),
        "webm" => Some(if what == "theme" { "audio/webm" } else { "video/webm" }),
        _ => None,
    };
    Ok(super::play::serve_path(&path, mime, req, "private, no-cache").await)
}

/// Removes a video, a picture or the theme from a studio's or person's page; a video taken from YouTube is not taken
/// again.
pub async fn collection_media_remove(State(app): State<AppState>, Path((id, media)): Path<(i64, i64)>) -> Result<Json<Value>> {
    blocking(|| crate::subjects::remove_media(&app.cfg, &*app.db.get()?, id, media))?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn collection_theme(
    State(app): State<AppState>,
    Path(id): Path<i64>,
    req: axum::extract::Request,
) -> Result<axum::response::Response> {
    let path: String = blocking(|| -> Result<String> {
        let c = app.db.get()?;
        let set = crate::sets::of_collection(&c, id)?.ok_or_else(|| AppError::not_found("this collection has no theme of its own"))?;
        c.query_row("SELECT path FROM set_themes WHERE tmdb_id=?1 AND path IS NOT NULL", [set], |r| r.get(0))
            .optional()?
            .ok_or_else(|| AppError::not_found("this collection has no theme of its own"))
    })?;
    let path = std::path::PathBuf::from(path);
    let mime = match crate::scan::names::ext_of(&path).as_str() {
        "m4a" | "mp4" => Some("audio/mp4"),
        "mp3" => Some("audio/mpeg"),
        "ogg" | "oga" | "opus" => Some("audio/ogg"),
        "webm" => Some("audio/webm"),
        _ => None,
    };
    Ok(super::play::serve_path(&path, mime, req, "private, no-cache").await)
}

pub async fn update_collection(State(app): State<AppState>, Path(id): Path<i64>, Json(b): Json<CollectionBody>) -> Result<Json<Value>> {
    blocking(|| -> Result<()> {
        let c = app.db.get()?;
        if let Some(name) = b.name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            c.execute("UPDATE collections SET name=?1, auto=0 WHERE id=?2", params![name, id])?;
        }
        if b.overview.is_some() {
            c.execute(
                "UPDATE collections SET overview=?1, auto=0 WHERE id=?2",
                params![b.overview.as_deref().filter(|o| !o.trim().is_empty()), id],
            )?;
        }
        if let Some(body) = &b.rule {
            let rule = rule_of(body);
            c.execute("UPDATE collections SET rule=?1, auto=0 WHERE id=?2", params![rule.as_ref().map(Rule::to_json), id])?;
            if let Some(rule) = &rule {
                crate::smart::undismiss(&c, &rule.q)?;
            }
            crate::smart::refresh_one(&c, id)?;
        }
        Ok(())
    })?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn delete_collection(State(app): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>> {
    blocking(|| -> Result<()> {
        let c = app.db.get()?;
        let row: Option<(String, Option<String>)> =
            c.query_row("SELECT kind, rule FROM collections WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
        if let Some((kind, rule)) = row {
            // A studio's or director's collection someone deleted is not made again.
            crate::smart::dismiss(&c, &kind, rule.as_deref())?;
        }
        c.execute("DELETE FROM collections WHERE id=?1", [id])?;
        Ok(())
    })?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct CollectionItem {
    item_id: i64,
}

pub async fn collection_add(State(app): State<AppState>, Path(id): Path<i64>, Json(b): Json<CollectionItem>) -> Result<Json<Value>> {
    blocking(|| -> Result<()> {
        let c = app.db.get()?;
        let n = c.execute(
            "INSERT OR IGNORE INTO collection_items(collection_id, item_id, source, ord)
             SELECT c.id, i.id, 'manual', (SELECT COALESCE(MAX(ord), 0) + 1 FROM collection_items WHERE collection_id=c.id)
             FROM collections c, items i WHERE c.id=?1 AND i.id=?2",
            params![id, b.item_id],
        )?;
        if n == 0 {
            let known: bool = c.query_row(
                "SELECT EXISTS(SELECT 1 FROM collection_items WHERE collection_id=?1 AND item_id=?2)",
                params![id, b.item_id],
                |r| r.get(0),
            )?;
            if !known {
                return Err(AppError::not_found("collection or item not found"));
            }
        }
        // A collection someone adds to by hand is theirs to keep, and a title taken out of its search is back.
        c.execute("UPDATE collections SET auto=0 WHERE id=?1", [id])?;
        let rule: Option<String> = c.query_row("SELECT rule FROM collections WHERE id=?1", [id], |r| r.get(0))?;
        if let Some(mut rule) = rule.as_deref().and_then(Rule::parse).filter(|r| r.except.contains(&b.item_id)) {
            rule.except.retain(|i| *i != b.item_id);
            c.execute("UPDATE collections SET rule=?1 WHERE id=?2", params![rule.to_json(), id])?;
        }
        Ok(())
    })?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn collection_remove(State(app): State<AppState>, Path((id, item)): Path<(i64, i64)>) -> Result<Json<Value>> {
    blocking(|| -> Result<()> {
        let c = app.db.get()?;
        // A title its search put in stays out once taken out.
        let rule: Option<String> = c.query_row("SELECT rule FROM collections WHERE id=?1", [id], |r| r.get(0)).optional()?.flatten();
        if let Some(mut rule) = rule.as_deref().and_then(Rule::parse) {
            if !rule.except.contains(&item) {
                rule.except.push(item);
                c.execute("UPDATE collections SET rule=?1 WHERE id=?2", params![rule.to_json(), id])?;
            }
        }
        c.execute("DELETE FROM collection_items WHERE collection_id=?1 AND item_id=?2", params![id, item])?;
        Ok(())
    })?;
    Ok(Json(json!({ "ok": true })))
}

// ───────────────────────────── hiding ─────────────────────────────

/// Hides a title from every list, row and search, for everyone; its page still opens. For a title that cannot be
/// deleted, or should not be seen.
pub async fn hide(State(app): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>> {
    set_hidden(&app, id, true)
}

pub async fn unhide(State(app): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>> {
    set_hidden(&app, id, false)
}

fn set_hidden(app: &AppState, id: i64, hidden: bool) -> Result<Json<Value>> {
    let changed =
        blocking(|| -> Result<usize> { Ok(app.db.get()?.execute("UPDATE items SET hidden=?2 WHERE id=?1", params![id, hidden])?) })?;
    if changed == 0 {
        return Err(AppError::not_found("item not found"));
    }
    app.smart.touch();
    let payload = blocking(|| app.db.get().map(|c| item_event(&c, id)).unwrap_or(Value::Null));
    app.events.emit("item.updated", payload);
    Ok(Json(json!({ "ok": true, "hidden": hidden })))
}

// ───────────────────────────── search suggestions ─────────────────────────────

#[derive(Deserialize)]
pub struct SuggestQuery {
    /// A field (`director`, `режиссёр`…); without one, the fields there are.
    field: Option<String>,
    /// What has been typed of the value so far.
    q: Option<String>,
    /// Comma-separated kinds of title the search is over, e.g. `movie`.
    kind: Option<String>,
}

/// What the search box offers: the fields there are, or the values of one field that the library's titles have,
/// most titles first, each with the search term that picks it (`director:"Hayao Miyazaki"`).
pub async fn suggest(State(app): State<AppState>, Extension(who): Extension<Who>, Query(sq): Query<SuggestQuery>) -> Result<Json<Value>> {
    use crate::search::{term, Field};
    let Some(field) = sq.field.as_deref().filter(|f| !f.trim().is_empty()) else {
        return Ok(Json(json!({ "fields": Field::OFFERED.iter().map(|f| f.key()).collect::<Vec<_>>() })));
    };
    let field = Field::named(field).ok_or_else(|| AppError::bad(format!("\"{field}\" is not a field to search by")))?;
    let typed = search_key(&[sq.q.as_deref()]).trim().to_string();
    let like = format!("%{}%", typed.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
    let starts = format!("{}%", typed.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
    let scope = ItemQuery { kind: sq.kind.clone(), media_only: who.device.is_some(), ..Default::default() };
    let values = blocking(|| -> Result<Vec<Value>> {
        let c = app.db.get()?;
        let (titles, mut args) = model::id_subquery(&scope);
        let named = |sql: &str, extra: Vec<Sql>, args: &mut Vec<Sql>| -> Result<Vec<(String, i64, Option<i64>)>> {
            args.extend(extra);
            let mut stmt = c.prepare(sql)?;
            let rows = stmt.query_map(params_from_iter(args.iter()), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        };
        let rows: Vec<(String, i64, Option<i64>)> = match field {
            Field::Director | Field::Actor | Field::Writer | Field::Person => {
                let role = match field {
                    Field::Director => "AND cr.role='director'",
                    Field::Actor => "AND cr.role='actor'",
                    Field::Writer => "AND cr.role='writer'",
                    _ => "",
                };
                named(
                    &format!(
                        "SELECT pe.name, COUNT(DISTINCT cr.item_id) AS n, CASE WHEN pe.image IS NULL THEN NULL ELSE pe.id END
                         FROM credits cr JOIN people pe ON pe.id=cr.person_id JOIN ({titles}) v ON v.id=cr.item_id
                         WHERE kt_fold(pe.name) LIKE ? ESCAPE '\\' {role}
                         GROUP BY pe.id ORDER BY (kt_fold(pe.name) LIKE ? ESCAPE '\\') DESC, n DESC, pe.name LIMIT 12"
                    ),
                    vec![like.clone().into(), starts.clone().into()],
                    &mut args,
                )?
            }
            Field::Genre => named(
                &format!(
                    "SELECT g.name, COUNT(*) AS n, NULL FROM genres g JOIN ({titles}) v ON v.id=g.item_id
                     WHERE kt_fold(g.name) LIKE ? ESCAPE '\\' GROUP BY g.name ORDER BY n DESC, g.name LIMIT 20"
                ),
                vec![like.clone().into()],
                &mut args,
            )?,
            Field::Studio => named(
                &format!(
                    "SELECT co.name, COUNT(DISTINCT co.item_id) AS n, NULL FROM companies co JOIN ({titles}) v ON v.id=co.item_id
                     WHERE kt_fold(co.name) LIKE ? ESCAPE '\\'
                     GROUP BY co.name ORDER BY (kt_fold(co.name) LIKE ? ESCAPE '\\') DESC, n DESC, co.name LIMIT 12"
                ),
                vec![like.clone().into(), starts.clone().into()],
                &mut args,
            )?,
            Field::Collection => named(
                &format!(
                    "SELECT co.name, COUNT(DISTINCT ci.item_id) AS n, NULL FROM collections co
                     JOIN collection_items ci ON ci.collection_id=co.id JOIN ({titles}) v ON v.id=ci.item_id
                     WHERE kt_fold(co.name) LIKE ? ESCAPE '\\' GROUP BY co.id HAVING n >= 2 ORDER BY n DESC, co.name LIMIT 12"
                ),
                vec![like.clone().into()],
                &mut args,
            )?,
            Field::Year => {
                // Decades, newest first; a whole year typed is offered on its own as well.
                let mut out = named(
                    &format!(
                        "SELECT (i.year / 10 * 10) || 's', COUNT(*) AS n, NULL FROM items i JOIN ({titles}) v ON v.id=i.id
                         WHERE i.year IS NOT NULL AND CAST(i.year / 10 * 10 AS TEXT) LIKE ? GROUP BY i.year / 10 ORDER BY i.year / 10 DESC"
                    ),
                    vec![format!("{}%", typed.chars().take(3).collect::<String>()).into()],
                    &mut args,
                )?;
                if let Some((Some(year), _)) = crate::search::years(&typed).filter(|_| typed.len() == 4) {
                    let (titles, mut args) = model::id_subquery(&scope);
                    args.push(year.into());
                    let n: i64 = c.query_row(
                        &format!("SELECT COUNT(*) FROM items i JOIN ({titles}) v ON v.id=i.id WHERE i.year=?"),
                        params_from_iter(args.iter()),
                        |r| r.get(0),
                    )?;
                    if n > 0 {
                        out.insert(0, (year.to_string(), n, None));
                    }
                }
                out
            }
            Field::Rating => {
                let mut out = Vec::new();
                for least in [9, 8, 7, 6, 5] {
                    let (titles, mut args) = model::id_subquery(&scope);
                    args.push(f64::from(least).into());
                    let n: i64 = c.query_row(
                        &format!("SELECT COUNT(*) FROM items i JOIN ({titles}) v ON v.id=i.id WHERE i.rating >= ?"),
                        params_from_iter(args.iter()),
                        |r| r.get(0),
                    )?;
                    if n > 0 {
                        out.push((format!("{least}+"), n, None));
                    }
                }
                out
            }
            Field::Is => {
                let mut out = Vec::new();
                for (value, condition) in [
                    ("unwatched", "COALESCE(p.played,0)=0"),
                    ("started", "COALESCE(p.played,0)=0 AND COALESCE(p.position,0) > 20"),
                    ("watched", "p.played=1"),
                ] {
                    let (titles, args) = model::id_subquery(&scope);
                    let n: i64 = c.query_row(
                        &format!("SELECT COUNT(*) FROM ({titles}) v LEFT JOIN playstate p ON p.item_id=v.id WHERE {condition}"),
                        params_from_iter(args.iter()),
                        |r| r.get(0),
                    )?;
                    if n > 0 {
                        out.push((value.to_string(), n, None));
                    }
                }
                out
            }
            Field::Title => Vec::new(),
        };
        Ok(rows
            .into_iter()
            .map(|(value, count, person)| {
                json!({
                    "value": value, "count": count, "term": term(field, &value),
                    "image": person.map(|p| format!("/api/v1/people/{p}/image")),
                })
            })
            .collect())
    })?;
    Ok(Json(json!({ "field": field.key(), "values": values })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_has_a_collection_already_is_told_by_name_search_or_tmdb() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::Db::open(&dir.path().join("k.db")).unwrap();
        let c = db.get().unwrap();
        let add = |name: &str, kind: &str, q: &str, tmdb: Option<i64>| {
            let rule = Rule { q: q.into(), kind: Some("movie".into()), except: Vec::new() }.to_json();
            c.execute(
                "INSERT INTO collections(name, auto, created_at, kind, rule, tmdb_id) VALUES(?1, 1, 0, ?2, ?3, ?4)",
                params![name, kind, rule, tmdb],
            )
            .unwrap();
            c.last_insert_rowid()
        };
        let ghibli = add("Studio Ghibli", "studio", "studio:ghibli", None);
        let mann = add("Майкл Манн", "director", r#"director:"Michael Mann""#, None);
        let keanu = add("Keanu Reeves", "actor", r#"actor:"Keanu Reeves""#, Some(6384));
        c.execute("INSERT INTO collections(name, auto, created_at, kind) VALUES('Matrix', 0, 0, 'series')", []).unwrap();
        let taken = Taken::load(&c).unwrap();

        assert_eq!(taken.studio("Studio Ghibli, Inc.", None), Some(ghibli), "its search finds the name");
        assert_eq!(taken.studio("Pixar", None), None);
        assert_eq!(taken.person("michael mann", None), Some(mann), "by what its search goes by, whatever it is called");
        assert_eq!(taken.person("Киану Ривз", Some(6384)), Some(keanu), "by whom someone chose on TMDB");
        assert_eq!(taken.person("Keanu Reeves", None), Some(keanu));
        assert_eq!(taken.person("Matrix", None), c.query_row("SELECT id FROM collections WHERE name='Matrix'", [], |r| r.get(0)).ok());
        assert_eq!(taken.person("Al Pacino", Some(1158)), None);
    }
}

#[cfg(test)]
mod people_tests {
    use super::*;

    #[test]
    fn a_person_spelled_two_ways_is_offered_once() {
        let list = || {
            vec![
                json!({ "name": "Эми Полер", "films": 10, "tmdb": 1, "image": null, "collection": 12 }),
                json!({ "name": "Keanu Reeves", "films": 2, "tmdb": null, "image": null, "collection": null }),
                json!({ "name": "Amy Poehler", "films": 1, "tmdb": 1, "image": "/api/v1/people/7/image", "collection": null }),
                json!({ "name": "Keanu Reeves", "films": 1, "tmdb": null, "image": null, "collection": null }),
            ]
        };
        // Each title in its own language: the name most of her films give, all her films, the face either row has.
        let auto = one_entry_a_person(list(), "auto");
        assert_eq!(auto.len(), 3, "two namesakes nobody told apart stay two");
        assert_eq!(auto[0], json!({ "name": "Эми Полер", "films": 11, "tmdb": 1, "image": "/api/v1/people/7/image", "collection": 12 }));
        // English is chosen for titles: her name as English writes it, whatever most films call her.
        assert_eq!(one_entry_a_person(list(), "en-US")[0]["name"], "Amy Poehler");
        assert_eq!(one_entry_a_person(list(), "ru-RU")[0]["name"], "Эми Полер");
    }
}
