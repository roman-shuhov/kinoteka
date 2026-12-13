//! Browsing and editing items, artwork, play state and collections.

use super::library::library_brief;
use super::{blocking, AppState};
use crate::auth::Who;
use crate::error::{AppError, Result};
use crate::model::{self, ItemQuery};
use crate::util::{now, random_hex, search_key, sort_key};
use axum::extract::{Multipart, Path, Query, State};
use axum::{Extension, Json};
use rusqlite::types::Value as Sql;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::collections::HashMap;

pub async fn list(State(app): State<AppState>, Extension(who): Extension<Who>, Query(mut q): Query<ItemQuery>) -> Result<Json<Value>> {
    q.media_only = who.device.is_some();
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
        let (studio, release_date, tmdb_id, imdb_id, path, locks): (
            Option<String>,
            Option<String>,
            Option<i64>,
            Option<String>,
            String,
            String,
        ) = c.query_row("SELECT studio, release_date, tmdb_id, imdb_id, path, locks FROM items WHERE id=?1", [id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
        })?;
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
        // The film's own files, then those of its other copies in this library: versions of it to play, each
        // saying which title it belongs to.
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
                "WHERE i.root_id=? AND i.kind='episode'
                 ORDER BY (COALESCE(p.played,0)=0 AND COALESCE(p.position,0) > 20) DESC, COALESCE(p.played,0), (i.season_number = 0),
                          i.season_number, i.index_number LIMIT 1",
                &[id.into()],
            )?;
            o.insert("play_next".into(), json!(next.into_iter().next()));
        }
        if summary.kind == "episode" {
            let (root, season, index) = (summary.root_id.unwrap_or(0), summary.season.unwrap_or(0), summary.index.unwrap_or(0));
            let next = model::select_items(
                &c,
                "WHERE i.root_id=?1 AND i.kind='episode' AND (i.season_number > ?2 OR (i.season_number = ?2 AND i.index_number > ?3))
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
        tx.commit()?;
        Ok(())
    })?;
    let (library, payload) = blocking(|| {
        let Ok(c) = app.db.get() else { return (None, Value::Null) };
        (c.query_row("SELECT library_id FROM items WHERE id=?1", [id], |r| r.get::<_, i64>(0)).ok(), item_event(&c, id))
    });
    app.events.emit("item.updated", payload);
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
}

pub async fn progress(State(app): State<AppState>, Path(id): Path<i64>, Json(p): Json<Progress>) -> Result<Json<Value>> {
    let event = p.event.as_deref().unwrap_or("progress");
    let (now_played, payload) = blocking(|| -> Result<(bool, Value)> {
        let c = app.db.get()?;
        let exists: Option<i64> = c.query_row("SELECT id FROM items WHERE id=?1", [id], |r| r.get(0)).optional()?;
        if exists.is_none() {
            return Err(AppError::not_found("item not found"));
        }
        let played = model::save_progress(&c, id, p.position.max(0.0), p.duration.max(0.0), event == "ended")?;
        let payload = if event != "progress" || played { item_event(&c, id) } else { Value::Null };
        Ok((played, payload))
    })?;
    let with_position = |mut v: Value| {
        if let Some(o) = v.as_object_mut() {
            o.insert("position".into(), json!(p.position));
            o.insert("duration".into(), json!(p.duration));
        }
        v
    };
    match event {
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
        params![item, kind, source, prio, path.to_string_lossy(), now(), select as i64],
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
}

pub async fn genres(State(app): State<AppState>, Query(q): Query<GenreQuery>) -> Result<Json<Value>> {
    let list = blocking(|| -> Result<Vec<Value>> {
        let c = app.db.get()?;
        let mut stmt = c.prepare(
            "SELECT g.name, COUNT(*) FROM genres g JOIN items i ON i.id=g.item_id
             WHERE (?1 IS NULL OR i.library_id=?1) GROUP BY g.name ORDER BY g.name",
        )?;
        let rows = stmt.query_map([q.library], |r| Ok(json!({ "name": r.get::<_, String>(0)?, "count": r.get::<_, i64>(1)? })))?;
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
                "WHERE i.id IN (SELECT item_id FROM credits WHERE person_id=?) AND {} ORDER BY i.year DESC, i.sort_title",
                model::not_a_copy("i")
            ),
            &[id.into()],
        )?;
        Ok(json!({ "id": id, "name": name, "image": image.map(|_| format!("/api/v1/people/{id}/image")), "items": items }))
    })?;
    Ok(Json(out))
}

// ───────────────────────────── collections ─────────────────────────────

/// The collections there are to show. One a scan or a fetch made is only a
/// collection once it holds two titles: TMDB puts most films in some set, and
/// a set of which the library has a single film says nothing.
pub fn collection_list(conn: &Connection) -> rusqlite::Result<Vec<Value>> {
    let mut stmt = conn.prepare(
        "SELECT c.id, c.name, c.overview, c.auto, (SELECT COUNT(*) FROM collection_items ci WHERE ci.collection_id=c.id) AS n
         FROM collections c WHERE c.auto=0 OR n >= 2 ORDER BY c.name",
    )?;
    let rows: Vec<(i64, String, Option<String>, i64, i64)> =
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?.collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::new();
    for (id, name, overview, auto, count) in rows {
        // Up to four posters for the cover mosaic.
        let covers = model::select_items(
            conn,
            &format!(
                "WHERE i.id IN (SELECT item_id FROM collection_items WHERE collection_id=?) AND {} ORDER BY i.year, i.sort_title LIMIT 4",
                model::not_a_copy("i")
            ),
            &[id.into()],
        )?;
        out.push(json!({
            "id": id, "name": name, "overview": overview, "auto": auto != 0, "count": count,
            "covers": covers.iter().map(|i| i.images.poster.clone().or(i.images.thumb.clone())).collect::<Vec<_>>(),
        }));
    }
    Ok(out)
}

pub async fn collections(State(app): State<AppState>) -> Result<Json<Value>> {
    let list = blocking(|| -> Result<_> { Ok(collection_list(&*app.db.get()?)?) })?;
    Ok(Json(json!({ "collections": list })))
}

#[derive(Deserialize)]
pub struct CollectionBody {
    name: Option<String>,
    overview: Option<String>,
}

pub async fn create_collection(State(app): State<AppState>, Json(b): Json<CollectionBody>) -> Result<Json<Value>> {
    let name = b.name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).ok_or_else(|| AppError::bad("name is required"))?;
    let id = blocking(|| -> Result<i64> {
        let c = app.db.get()?;
        if let Some(existing) = c.query_row("SELECT id FROM collections WHERE name=?1", [&name], |r| r.get::<_, i64>(0)).optional()? {
            return Ok(existing);
        }
        c.execute("INSERT INTO collections(name, overview, auto, created_at) VALUES(?1, ?2, 0, ?3)", params![name, b.overview, now()])?;
        Ok(c.last_insert_rowid())
    })?;
    Ok(Json(json!({ "id": id })))
}

pub async fn collection(State(app): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>> {
    let out = blocking(|| -> Result<Value> {
        let c = app.db.get()?;
        let (name, overview, auto): (String, Option<String>, i64) = c
            .query_row("SELECT name, overview, auto FROM collections WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()?
            .ok_or_else(|| AppError::not_found("collection not found"))?;
        let items = model::select_items(
            &c,
            &format!(
                "JOIN collection_items ci ON ci.item_id=i.id AND ci.collection_id=? WHERE {} ORDER BY ci.ord, i.year IS NULL, i.year, i.sort_title",
                model::not_a_copy("i")
            ),
            &[id.into()],
        )?;
        Ok(json!({ "id": id, "name": name, "overview": overview, "auto": auto != 0, "items": items }))
    })?;
    Ok(Json(out))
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
        Ok(())
    })?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn delete_collection(State(app): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>> {
    blocking(|| -> Result<()> {
        app.db.get()?.execute("DELETE FROM collections WHERE id=?1", [id])?;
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
        // A collection someone adds to by hand is theirs to keep.
        c.execute("UPDATE collections SET auto=0 WHERE id=?1", [id])?;
        Ok(())
    })?;
    Ok(Json(json!({ "ok": true })))
}

pub async fn collection_remove(State(app): State<AppState>, Path((id, item)): Path<(i64, i64)>) -> Result<Json<Value>> {
    blocking(|| -> Result<()> {
        app.db.get()?.execute("DELETE FROM collection_items WHERE collection_id=?1 AND item_id=?2", params![id, item])?;
        Ok(())
    })?;
    Ok(Json(json!({ "ok": true })))
}
