//! Libraries, scanning, the folder picker and the home screen.

use super::{blocking, AppState};
use crate::auth::Who;
use crate::error::{AppError, Result};
use crate::model::select_items;
use crate::util::now;
use axum::extract::{Path, Query, State};
use axum::{Extension, Json};
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};

const KINDS: &[&str] = &["movies", "shows", "photos", "homevideos"];

fn library_json(conn: &rusqlite::Connection, statuses: &[crate::scan::ScanStatus]) -> rusqlite::Result<Vec<Value>> {
    let mut stmt = conn.prepare(
        "SELECT l.id, l.name, l.kind, l.paths, l.scanned_at,
                (SELECT COUNT(*) FROM items i WHERE i.library_id=l.id AND i.kind IN ('movie','show','photo','video')) AS items
         FROM libraries l ORDER BY l.id",
    )?;
    let rows = stmt.query_map([], |r| {
        let id: i64 = r.get(0)?;
        let paths: Vec<String> = serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default();
        Ok(json!({
            "id": id,
            "name": r.get::<_, String>(1)?,
            "kind": r.get::<_, String>(2)?,
            "paths": paths,
            "scanned_at": r.get::<_, Option<i64>>(4)?,
            "item_count": r.get::<_, i64>(5)?,
            "scan": statuses.iter().find(|s| s.library_id == id),
        }))
    })?;
    rows.collect()
}

pub async fn list(State(app): State<AppState>, Extension(who): Extension<Who>) -> Result<Json<Value>> {
    let statuses = app.scanner.status();
    let mut libs = blocking(|| -> Result<_> { Ok(library_json(&*app.db.get()?, &statuses)?) })?;
    if who.device.is_some() {
        libs.retain(|l| l["kind"] != "photos"); // photos stay on the web client at home
    }
    let mut out = json!({ "libraries": libs });
    if !who.is_admin() {
        super::redact(&mut out); // folders on the server are the admin's business
    }
    Ok(Json(out))
}

#[derive(Deserialize)]
pub struct LibraryBody {
    name: Option<String>,
    kind: Option<String>,
    paths: Option<Vec<String>>,
}

/// The libraries that share a folder with this one as films and shows do: a library of films and one of shows that
/// were given the same folder each take what is their own in it, so a change to one is a reason to scan the other.
fn sharing(conn: &rusqlite::Connection, id: i64, kind: &str, paths: &[String]) -> rusqlite::Result<Vec<i64>> {
    let other = match kind {
        "movies" => "shows",
        "shows" => "movies",
        _ => return Ok(Vec::new()),
    };
    let mut stmt = conn.prepare("SELECT id, paths FROM libraries WHERE kind=?1 AND id<>?2")?;
    let rows = stmt.query_map(params![other, id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
    let mut out = Vec::new();
    for row in rows {
        let (other_id, theirs) = row?;
        let theirs: Vec<String> = serde_json::from_str(&theirs).unwrap_or_default();
        if theirs.iter().any(|p| paths.contains(p)) {
            out.push(other_id);
        }
    }
    Ok(out)
}

/// A library's folders as they are kept: each by its real path, once; a folder at a storage service
/// (`cloud:<source>/<folder>`) as `cloud` writes it, for a library of films or shows and a source that is connected.
fn clean_paths(conn: &rusqlite::Connection, kind: &str, paths: &[String]) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for p in paths {
        let p = p.trim();
        if p.is_empty() {
            continue;
        }
        if crate::cloud::is_cloud_str(p) {
            let (source, folder) =
                crate::cloud::parse(p).ok_or_else(|| AppError::bad(format!("\"{p}\" is not a folder of a storage account")))?;
            if !matches!(kind, "movies" | "shows") {
                return Err(AppError::bad("a folder at a storage service is for a library of films or of shows"));
            }
            let known: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM cloud_sources WHERE id=?1)", [source], |r| r.get(0))?;
            if !known {
                return Err(AppError::bad(format!("\"{p}\" is of a storage account that is not connected (any more)")));
            }
            let kept = crate::cloud::pseudo(source, &folder);
            if !out.contains(&kept) {
                out.push(kept);
            }
            continue;
        }
        let path = std::path::Path::new(p);
        if !path.is_absolute() {
            return Err(AppError::bad(format!("\"{p}\" is not an absolute path")));
        }
        if let Some(why) = crate::util::folder_problem(path) {
            return Err(AppError::bad(why));
        }
        let canon = crate::util::path_str(&crate::os::real_path(path).unwrap_or_else(|_| path.to_path_buf()));
        if !out.contains(&canon) {
            out.push(canon);
        }
    }
    if out.is_empty() {
        return Err(AppError::bad("at least one folder is required"));
    }
    Ok(out)
}

pub async fn create(State(app): State<AppState>, Json(body): Json<LibraryBody>) -> Result<Json<Value>> {
    let kind = body.kind.unwrap_or_default();
    if !KINDS.contains(&kind.as_str()) {
        return Err(AppError::bad(format!("kind must be one of {}", KINDS.join(", "))));
    }
    let name = body.name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).ok_or_else(|| AppError::bad("name is required"))?;
    let (id, shared) = blocking(|| -> Result<(i64, Vec<i64>)> {
        let c = app.db.get()?;
        let paths = clean_paths(&c, &kind, &body.paths.unwrap_or_default())?;
        // Made by the owner, these folders are no longer ones the server was told to leave alone.
        crate::autolib::taken_up(&app.db, &paths)?;
        // The server may have come upon these very shows a moment ago and made a library of them: that library is
        // meant, and takes the name and folders asked for, instead of a second one over the same folder.
        let found = if kind == "shows" { crate::autolib::made_of(&app.db, &c, &paths)? } else { None };
        let (id, paths) = match found {
            Some((id, theirs)) => {
                // With the folders asked for first, and whatever else it had found after them.
                let mut all = paths.clone();
                all.extend(theirs.into_iter().filter(|p| !paths.contains(p)));
                c.execute("UPDATE libraries SET name=?1, paths=?2 WHERE id=?3", params![name, serde_json::to_string(&all)?, id])?;
                crate::autolib::forget(&app.db, id)?;
                (id, all)
            }
            None => {
                c.execute(
                    "INSERT INTO libraries(name, kind, paths, created_at) VALUES(?1, ?2, ?3, ?4)",
                    params![name, kind, serde_json::to_string(&paths)?, now()],
                )?;
                (c.last_insert_rowid(), paths)
            }
        };
        Ok((id, sharing(&c, id, &kind, &paths)?))
    })?;
    app.scanner.rewatch();
    app.scanner.request(id);
    // A library of the other kind on the same folder takes only what is its own there from now on.
    for other in shared {
        app.scanner.request(other);
    }
    Ok(Json(json!({ "id": id })))
}

pub async fn update(State(app): State<AppState>, Path(id): Path<i64>, Json(body): Json<LibraryBody>) -> Result<Json<Value>> {
    let shared = blocking(|| -> Result<Vec<i64>> {
        let c = app.db.get()?;
        let lib = crate::scan::sync::load_library(&c, id)?.ok_or_else(|| AppError::not_found("library not found"))?;
        if let Some(name) = body.name.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            c.execute("UPDATE libraries SET name=?1 WHERE id=?2", params![name, id])?;
        }
        // The libraries that shared a folder with it before, and those that do now.
        let mut shared = Vec::new();
        if let Some(paths) = &body.paths {
            let paths = clean_paths(&c, &lib.kind, paths)?;
            c.execute("UPDATE libraries SET paths=?1 WHERE id=?2", params![serde_json::to_string(&paths)?, id])?;
            shared = sharing(&c, id, &lib.kind, &lib.paths)?;
            for other in sharing(&c, id, &lib.kind, &paths)? {
                if !shared.contains(&other) {
                    shared.push(other);
                }
            }
            crate::autolib::taken_up(&app.db, &paths)?;
            if lib.kind == "shows" {
                // A folder taken out of a library of shows is not put back into one by the server.
                let dropped: Vec<String> = lib.paths.iter().filter(|p| !paths.contains(p)).cloned().collect();
                if !dropped.is_empty() {
                    crate::autolib::leave_alone(&app.db, &dropped)?;
                }
            }
        }
        // Named or pointed elsewhere by the owner, it is theirs.
        crate::autolib::forget(&app.db, id)?;
        Ok(shared)
    })?;
    app.scanner.rewatch();
    app.scanner.request(id);
    for other in shared {
        app.scanner.request(other);
    }
    Ok(Json(json!({ "ok": true })))
}

pub async fn remove(State(app): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>> {
    let (item_ids, shared) = blocking(|| -> Result<(Vec<i64>, Vec<i64>)> {
        let c = app.db.get()?;
        let ids: Vec<i64> = {
            let mut stmt = c.prepare("SELECT id FROM items WHERE library_id=?1")?;
            let rows = stmt.query_map([id], |r| r.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let lib = crate::scan::sync::load_library(&c, id)?.ok_or_else(|| AppError::not_found("library not found"))?;
        let shared = sharing(&c, id, &lib.kind, &lib.paths)?;
        if c.execute("DELETE FROM libraries WHERE id=?1", [id])? == 0 {
            return Err(AppError::not_found("library not found"));
        }
        c.execute("DELETE FROM people WHERE id NOT IN (SELECT person_id FROM credits)", [])?;
        crate::scan::sync::prune_collections(&c)?;
        if lib.kind == "shows" {
            // Shows found in these folders are not made a library again: the owner has just said no to that.
            crate::autolib::leave_alone(&app.db, &lib.paths)?;
        }
        crate::autolib::forget(&app.db, id)?;
        Ok((ids, shared))
    })?;
    // Uploaded and fetched artwork belongs to the removed items. Media files are never touched.
    let meta = app.cfg.meta_dir().join("items");
    tokio::task::spawn_blocking(move || {
        for item in item_ids {
            let _ = std::fs::remove_dir_all(meta.join(item.to_string()));
        }
    });
    app.scanner.forget(id);
    app.scanner.rewatch();
    // A library that shared a folder with this one has all of that folder to itself again.
    for other in shared {
        app.scanner.request(other);
    }
    Ok(Json(json!({ "ok": true })))
}

pub async fn scan(State(app): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>> {
    app.scanner.request(id);
    Ok(Json(json!({ "ok": true })))
}

pub async fn scan_all(State(app): State<AppState>) -> Result<Json<Value>> {
    blocking(|| app.scanner.request_all());
    Ok(Json(json!({ "ok": true })))
}

pub async fn scan_status(State(app): State<AppState>) -> Json<Value> {
    Json(json!({ "scans": app.scanner.status() }))
}

/// The folder a drive is, however the drive was asked for: "C:/" for "C:", and for "/C:", which is what the page
/// makes of a drive picked from the computer's list ("/", a "/" and the drive's name). "/C:/Films" is "C:/Films".
/// Anything else is given back as it came.
fn drive_folder(asked: &str) -> String {
    let is_drive = |text: &str| text.len() >= 2 && text.as_bytes()[0].is_ascii_alphabetic() && text.as_bytes()[1] == b':';
    let path = match asked.strip_prefix(['/', '\\']) {
        Some(rest) if is_drive(rest) => rest,
        _ => asked,
    };
    if is_drive(path) && path.len() == 2 {
        format!("{path}/")
    } else {
        path.to_string()
    }
}

#[derive(Deserialize)]
pub struct BrowseQuery {
    path: Option<String>,
}

/// Lists sub-folders on the server so a library folder can be picked from a
/// phone. Only directory names are exposed, never file contents.
pub async fn browse(Query(q): Query<BrowseQuery>) -> Result<Json<Value>> {
    let path = q.path.filter(|p| !p.trim().is_empty()).unwrap_or_else(|| "/".to_string());
    // Windows has no one folder that holds everything: there "/" is the computer, and what is in it are its drives.
    let drives = crate::os::drives();
    if !drives.is_empty() && path.trim_matches(['/', '\\']).is_empty() {
        return Ok(Json(json!({ "path": "/", "parent": null, "dirs": drives, "media_files": 0, "kind": null })));
    }
    let path = if drives.is_empty() { path } else { drive_folder(&path) };
    let dir = std::path::PathBuf::from(&path);
    if !dir.is_absolute() {
        return Err(AppError::bad("path must be absolute"));
    }
    let (dirs, media_files) = blocking(|| -> Result<(Vec<String>, usize)> {
        let rd = std::fs::read_dir(&dir)
            .map_err(|e| AppError::bad(crate::util::folder_problem(&dir).unwrap_or_else(|| format!("cannot open {path}: {e}"))))?;
        let (mut dirs, mut media) = (Vec::new(), 0usize);
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            match std::fs::metadata(e.path()) {
                Ok(m) if m.is_dir() => dirs.push(name),
                Ok(_) => {
                    let ext = crate::scan::names::ext_of(&e.path());
                    if crate::scan::names::is_video_ext(&ext) || crate::scan::names::is_image_ext(&ext) {
                        media += 1;
                    }
                }
                Err(_) => {}
            }
        }
        dirs.sort_by_key(|d| d.to_lowercase());
        Ok((dirs, media))
    })?;
    // The folder by its real path, which is how a library keeps it, however it was asked for: through a link, with
    // ".." in it, or on Windows in other letters than it is written in.
    let dir = crate::os::real_path(&dir).unwrap_or(dir);
    Ok(Json(json!({
        "path": crate::util::path_str(&dir),
        // Above a drive or a share is the computer.
        "parent": dir.parent().map(crate::util::path_str).or_else(|| (!drives.is_empty()).then(|| "/".to_string())),
        "dirs": dirs,
        "media_files": media_files,
        // What this folder probably holds, should it be picked as a library folder.
        "kind": crate::setup::kind_guess(&dir),
    })))
}

/// Everything the home screen shows, in one request.
pub async fn home(State(app): State<AppState>, Extension(who): Extension<Who>) -> Result<Json<Value>> {
    let statuses = app.scanner.status();
    let mut out = blocking(|| -> Result<Value> {
        let c = app.db.get()?;
        let mut libraries = library_json(&c, &statuses)?;
        let mut resume = select_items(
            &c,
            &format!(
                "WHERE p.played=0 AND p.position > 20 AND p.aside=0 AND i.kind IN ('movie','episode','video') AND {} ORDER BY p.updated_at DESC LIMIT 20",
                crate::model::SHOWN
            ),
            &[],
        )?;
        if who.device.is_some() {
            // Photos stay on the web client at home: an app is not shown a library of them, nor a video in one.
            let photos: Vec<i64> = libraries.iter().filter(|l| l["kind"] == "photos").filter_map(|l| l["id"].as_i64()).collect();
            libraries.retain(|l| l["kind"] != "photos");
            resume.retain(|i| !photos.contains(&i.library_id));
        }
        let mut rows = Vec::new();
        let movies_tail = format!(
            "WHERE i.library_id=? AND i.kind='movie' AND i.wanted=0 AND {} AND {} AND {} ORDER BY {} DESC, i.id DESC LIMIT 24",
            crate::model::SHOWN,
            crate::model::not_a_copy_in_library("i"),
            crate::model::one_per_series(),
            crate::model::newest_in_series()
        );
        for lib in &libraries {
            let id = lib["id"].as_i64().unwrap_or(0);
            let (title, tail) = match lib["kind"].as_str().unwrap_or("") {
                // A series of films takes one place in the row, not one for each film.
                "movies" => ("Recently added", movies_tail.as_str()),
                "shows" => (
                    "Recently updated",
                    "WHERE i.library_id=? AND i.kind='show' AND i.hidden=0
                     ORDER BY (SELECT MAX(e.added_at) FROM items e WHERE e.root_id=i.id) DESC, i.id DESC LIMIT 24",
                ),
                _ => (
                    "Latest albums",
                    "WHERE i.library_id=? AND i.kind='album' AND i.hidden=0
                     ORDER BY (SELECT MAX(c.taken_at) FROM items c WHERE c.parent_id=i.id) DESC, i.id DESC LIMIT 24",
                ),
            };
            let items = select_items(&c, tail, &[id.into()])?;
            if !items.is_empty() {
                // In a row of films, an item that carries `series` stands for the whole series.
                rows.push(json!({ "library": lib, "title": title, "items": items, "grouped": lib["kind"] == "movies" }));
            }
        }
        // Next episode after the most recently finished one, per show.
        let next_up = select_items(
            &c,
            "WHERE i.kind='episode' AND COALESCE(p.played,0)=0 AND COALESCE(p.position,0) <= 20 AND i.hidden=0 AND COALESCE(r.hidden,0)=0 AND i.id IN (
               SELECT (SELECT n.id FROM items n LEFT JOIN playstate np ON np.item_id=n.id
                       WHERE n.root_id=w.root_id AND n.kind='episode' AND COALESCE(np.played,0)=0
                         AND (n.season_number > w.season_number OR (n.season_number = w.season_number AND n.index_number > w.index_number))
                       ORDER BY n.season_number, n.index_number LIMIT 1)
               FROM (SELECT e.root_id, e.season_number, e.index_number, MAX(wp.updated_at)
                     FROM items e JOIN playstate wp ON wp.item_id=e.id
                     WHERE e.kind='episode' AND wp.played=1 AND e.season_number > 0 GROUP BY e.root_id) w)
             ORDER BY i.root_id LIMIT 20",
            &[],
        )?;
        let collections = super::items::collection_list(&c)?;
        Ok(json!({ "libraries": libraries, "resume": resume, "next_up": next_up, "rows": rows, "collections": collections }))
    })?;
    if !who.is_admin() {
        super::redact(&mut out);
    }
    Ok(Json(out))
}

/// Used by other modules that need a library's name and kind for event payloads.
pub fn library_brief(conn: &rusqlite::Connection, id: i64) -> Value {
    conn.query_row("SELECT id, name, kind FROM libraries WHERE id=?1", [id], |r| {
        Ok(json!({ "id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "kind": r.get::<_, String>(2)? }))
    })
    .unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drive_is_its_own_top_folder_however_it_is_asked_for() {
        for (asked, folder) in [
            ("C:", "C:/"),
            ("/C:", "C:/"),
            ("/d:", "d:/"),
            ("/C:/Films", "C:/Films"),
            ("C:/Films", "C:/Films"),
            (r"C:\Films", r"C:\Films"),
            (r"\C:", "C:/"),
            // Not drives: a share, a Unix path, and a name with a colon further in.
            ("//nas/video", "//nas/video"),
            ("/mnt/films", "/mnt/films"),
            ("/Films: the best", "/Films: the best"),
        ] {
            assert_eq!(drive_folder(asked), folder, "{asked}");
        }
    }
}
