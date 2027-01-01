//! Deleting a title's files from disk.
//!
//! Off unless the owner switches it on (the setting `files.delete`): as
//! installed, nothing in Kinoteka can remove a file of theirs. Switched on,
//! a title's files can be listed and deleted for good. Only files the
//! scanner found for that title go: the film or episodes themselves, the
//! subtitle files next to them, the NFO files and the pictures in their
//! folder that were read for them. A folder goes only once it is empty, so
//! anything else that lies beside a film is kept, and nothing outside the
//! library's own folders is ever touched.

use super::{blocking, AppState};
use crate::error::{AppError, Result};
use crate::scan::sync::{load_library, prune_collections, ItemRef, LibraryRow};
use axum::extract::{Path, State};
use axum::Json;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::{Path as FsPath, PathBuf};

/// The kinds of title whose files can be deleted. Not an album: that would be every photo in a folder at one press.
const KINDS: [&str; 6] = ["movie", "show", "season", "episode", "video", "photo"];

/// One file that would go.
struct Doomed {
    path: String,
    size: u64,
    /// What it is to the title: "film", "extra", "music", "subtitles", "notes" (an NFO file) or "picture".
    what: &'static str,
}

/// What deleting a title from disk would do.
struct Plan {
    item: ItemRef,
    library: LibraryRow,
    /// The title itself and what is inside it: a show's seasons and episodes.
    items: Vec<i64>,
    files: Vec<Doomed>,
    /// Why it cannot be done as things stand, if it cannot.
    cannot: Option<String>,
}

/// Whether a path climbs out of where it is ("..") anywhere along it. On Windows a "\\" divides a path as a "/" does.
fn climbs(path: &str, windows: bool) -> bool {
    path.split(|c| c == '/' || (windows && c == '\\')).any(|part| part == "..")
}

/// Whether `path` lies inside one of the library's folders (and is not one of them).
fn inside(path: &str, roots: &[String]) -> bool {
    !climbs(path, cfg!(windows))
        && roots.iter().any(|root| {
            let root = root.trim_end_matches('/');
            !root.is_empty() && path.strip_prefix(root).is_some_and(|rest| rest.starts_with('/') && rest.len() > 1)
        })
}

/// Whether the server may take files out of this folder, and if not, why.
fn may_change(dir: &FsPath) -> std::result::Result<(), String> {
    crate::os::may_change(dir)
}

fn plan(app: &AppState, conn: &Connection, id: i64) -> Result<Plan> {
    let (item, library_id): (ItemRef, i64) = conn
        .query_row("SELECT id, kind, title, year, path, library_id FROM items WHERE id=?1", [id], |r| {
            Ok((ItemRef { id: r.get(0)?, kind: r.get(1)?, title: r.get(2)?, year: r.get(3)?, path: r.get(4)? }, r.get(5)?))
        })
        .optional()?
        .ok_or_else(|| AppError::not_found("item not found"))?;
    if !KINDS.contains(&item.kind.as_str()) {
        return Err(AppError::bad("only films, shows, seasons, episodes, videos and photos can be deleted from disk"));
    }
    let library = load_library(conn, library_id)?.ok_or_else(|| AppError::not_found("library not found"))?;
    let roots = &library.paths;
    let items: Vec<i64> = {
        let mut stmt = conn.prepare("SELECT id FROM items WHERE id=?1 OR parent_id=?1 OR root_id=?1 ORDER BY id")?;
        let rows = stmt.query_map([id], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };

    let mut seen = BTreeSet::new();
    let mut files = Vec::new();
    // Whether anything of the title is kept with a storage service, which the server only reads.
    let mut stored = false;
    let mut add = |path: String, what: &'static str, known_size: Option<u64>| {
        // Nothing kept with a storage service is the server's to delete: not a picture or a subtitle beside a film either.
        if crate::cloud::is_cloud_str(&path) || !inside(&path, roots) || !seen.insert(path.clone()) {
            return;
        }
        // What is no longer there has nothing to delete; what is a folder is not a file of the title's.
        let Ok(meta) = std::fs::symlink_metadata(&path) else { return };
        if meta.is_dir() {
            return;
        }
        files.push(Doomed { size: known_size.unwrap_or(meta.len()), path, what });
    };
    let notes_beside = |path: &str| crate::util::path_str(&FsPath::new(path).with_extension("nfo"));
    for item_id in &items {
        let (kind, path): (String, String) =
            conn.query_row("SELECT kind, path FROM items WHERE id=?1", [item_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let mut stmt = conn.prepare("SELECT path, size, role, sidecars FROM files WHERE item_id=?1 ORDER BY role='main' DESC, path")?;
        let rows: Vec<(String, i64, String, String)> =
            stmt.query_map([item_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<rusqlite::Result<_>>()?;
        for (file, size, role, sidecars) in rows {
            let what = match role.as_str() {
                "extra" => "extra",
                "music" => "music",
                _ => "film",
            };
            if crate::cloud::is_cloud_str(&file) {
                stored = true;
                continue;
            }
            let notes = notes_beside(&file);
            add(file, what, Some(size.max(0) as u64));
            for side in serde_json::from_str::<Vec<crate::scan::walk::Sidecar>>(&sidecars).unwrap_or_default() {
                add(side.path, "subtitles", None);
            }
            add(notes, "notes", None);
        }
        let mut stmt = conn.prepare("SELECT path FROM images WHERE item_id=?1 AND source='local' ORDER BY path")?;
        let pictures: Vec<String> = stmt.query_map([item_id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        for picture in pictures {
            add(picture, "picture", None);
        }
        // A title that is a folder of its own has its notes in that folder, under a name every such folder uses.
        if FsPath::new(&path).is_dir() {
            let name = match kind.as_str() {
                "movie" => Some("movie.nfo"),
                "show" => Some("tvshow.nfo"),
                "season" => Some("season.nfo"),
                _ => None,
            };
            if let Some(name) = name {
                add(crate::util::path_str(&FsPath::new(&path).join(name)), "notes", None);
            }
        }
    }

    let mut cannot = None;
    if !app.db.setting_bool("files.delete", false) {
        cannot = Some("Deleting from disk is switched off in Settings.".to_string());
    } else if files.is_empty() && stored {
        cannot = Some(
            "This title is kept with a storage service, which the server only reads. Delete it there: it leaves the library when that is noticed."
                .to_string(),
        );
    } else if files.is_empty() {
        cannot = Some("None of this title's files are in the library's folders any more.".to_string());
    } else {
        let folders: BTreeSet<PathBuf> = files.iter().filter_map(|f| FsPath::new(&f.path).parent().map(FsPath::to_path_buf)).collect();
        for folder in folders {
            if let Err(why) = may_change(&folder) {
                cannot = Some(format!("The server may not delete from {}: {why}.", folder.display()));
                break;
            }
        }
    }
    Ok(Plan { item, library, items, files, cannot })
}

fn plan_json(p: &Plan) -> Value {
    json!({
        "item": p.item.id,
        "title": p.item.title,
        "files": p.files.iter().map(|f| json!({ "path": f.path, "size": f.size, "what": f.what })).collect::<Vec<_>>(),
        "bytes": p.files.iter().map(|f| f.size).sum::<u64>(),
        "titles": p.items.len(),
        "cannot": p.cannot,
    })
}

/// `GET /items/{id}/disk`: what deleting this title from disk would remove, and whether it can be done.
pub async fn disk_plan(State(app): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>> {
    blocking(|| Ok(Json(plan_json(&plan(&app, &*app.db.get()?, id)?))))
}

/// `DELETE /items/{id}/disk`: deletes the title's files, then the folders that are empty after it, and takes
/// what is gone out of the library.
pub async fn disk_delete(State(app): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>> {
    blocking(|| {
        let mut conn = app.db.get()?;
        let p = plan(&app, &conn, id)?;
        if let Some(why) = &p.cannot {
            return Err(AppError::Forbidden(why.clone()));
        }
        let (mut deleted, mut bytes, mut kept) = (0usize, 0u64, Vec::new());
        let mut folders = BTreeSet::new();
        for f in &p.files {
            match std::fs::remove_file(&f.path) {
                Ok(()) => {
                    deleted += 1;
                    bytes += f.size;
                    // Its folder, and those above it as far as the library's own, may be empty now.
                    let mut up = FsPath::new(&f.path).parent();
                    while let Some(dir) = up.filter(|d| inside(&crate::util::path_str(d), &p.library.paths)) {
                        folders.insert(dir.to_path_buf());
                        up = dir.parent();
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => kept.push(json!({ "path": f.path, "why": e.to_string() })),
            }
        }
        // Deepest first; a folder that still holds something stays, with whatever it holds.
        let mut by_depth: Vec<&PathBuf> = folders.iter().collect();
        by_depth.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
        let mut folders_gone = 0usize;
        for dir in by_depth {
            if std::fs::remove_dir(dir).is_ok() {
                folders_gone += 1;
            }
        }
        tracing::info!(
            "deleted from disk on request: \"{}\" ({} files, {} folders, {} bytes; {} kept)",
            p.item.title,
            deleted,
            folders_gone,
            bytes,
            kept.len()
        );

        // Out of the library goes every title that has no file left, and then what held only such titles.
        let tx = conn.transaction()?;
        let mut removed: Vec<ItemRef> = Vec::new();
        for item_id in p.items.iter().rev() {
            let (kind, title, year, path): (String, String, Option<i32>, String) =
                tx.query_row("SELECT kind, title, year, path FROM items WHERE id=?1", [item_id], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })?;
            let mut stmt = tx.prepare("SELECT id, path FROM files WHERE item_id=?1")?;
            let files: Vec<(i64, String)> = stmt.query_map([item_id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
            drop(stmt);
            for (file_id, file) in &files {
                if inside(file, &p.library.paths) && !FsPath::new(file).exists() {
                    tx.execute("DELETE FROM files WHERE id=?1", [file_id])?;
                }
            }
            let left: i64 = tx.query_row("SELECT COUNT(*) FROM files WHERE item_id=?1 AND role='main'", [item_id], |r| r.get(0))?;
            let inside_it: i64 =
                tx.query_row("SELECT COUNT(*) FROM items WHERE parent_id=?1 OR (root_id=?1 AND id<>?1)", [item_id], |r| r.get(0))?;
            if left == 0 && inside_it == 0 {
                tx.execute("DELETE FROM items WHERE id=?1", [item_id])?;
                removed.push(ItemRef { id: *item_id, kind, title, year, path });
            }
        }
        tx.execute("DELETE FROM people WHERE id NOT IN (SELECT person_id FROM credits)", [])?;
        prune_collections(&tx)?;
        tx.commit()?;
        for item in &removed {
            let _ = std::fs::remove_dir_all(app.cfg.meta_dir().join("items").join(item.id.to_string()));
            if matches!(item.kind.as_str(), "movie" | "show" | "episode" | "photo" | "video") {
                app.events.emit("item.removed", json!({ "item": item, "library": p.library }));
            }
        }
        Ok(Json(json!({
            "deleted": deleted,
            "bytes": bytes,
            "folders": folders_gone,
            "kept": kept,
            "gone": removed.iter().any(|r| r.id == p.item.id),
        })))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_lies_inside_a_library_folder() {
        let roots = ["/media/films".to_string(), "/mnt/nas/video/".to_string()];
        assert!(inside("/media/films/Heat (1995).mkv", &roots));
        assert!(inside("/mnt/nas/video/Сага/01. Начало.mkv", &roots));
        // Not the folders themselves, nothing beside them, nothing reached by climbing out.
        for outside in [
            "/media/films",
            "/media/films/",
            "/media/films2/Heat.mkv",
            "/media/Heat.mkv",
            "/etc/passwd",
            "/media/films/../../etc/passwd",
            "",
        ] {
            assert!(!inside(outside, &roots), "{outside}");
        }
        assert!(!inside("/anything", &[]) && !inside("/anything", &["".to_string(), "/".to_string()]));
        // On Windows, where a library's folder is a drive's or a share's, and "\\" climbs as "/" does.
        let roots = ["C:/Films".to_string(), "//nas/video".to_string(), "D:/".to_string()];
        assert!(inside("C:/Films/Heat (1995)/Heat.mkv", &roots) && inside("//nas/video/Heat.mkv", &roots) && inside("D:/Heat.mkv", &roots));
        assert!(!inside("C:/Films", &roots) && !inside("C:/Windows/win.ini", &roots) && !inside("D:/", &roots));
        assert!(climbs(r"C:/Films/..\..\Windows/win.ini", true) && climbs("C:/Films/../x", true) && !climbs("C:/Films/Heat..mkv", true));
        assert!(!climbs(r"/media/films/odd\..\name.mkv", false));
    }

    #[test]
    fn a_folder_the_server_may_not_change_says_why() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(may_change(tmp.path()), Ok(()));
        assert!(may_change(&tmp.path().join("not there")).is_err());
    }
}
