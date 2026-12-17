//! Applies what the walker found to the database: inserts new items, refreshes
//! changed ones, and removes what disappeared from disk.

use super::nfo::parse_nfo;
use super::walk::{FoundImage, FoundItem};
use crate::util::{now, path_str, search_key, sha256_hex, sort_key};
use anyhow::Result;
use rusqlite::types::Value;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Transaction};
use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize)]
pub struct LibraryRow {
    pub id: i64,
    pub name: String,
    pub kind: String,
    pub paths: Vec<String>,
    pub scanned_at: Option<i64>,
}

pub fn load_library(conn: &Connection, id: i64) -> Result<Option<LibraryRow>> {
    Ok(conn
        .query_row("SELECT id, name, kind, paths, scanned_at FROM libraries WHERE id=?1", [id], |r| {
            Ok(LibraryRow {
                id: r.get(0)?,
                name: r.get(1)?,
                kind: r.get(2)?,
                paths: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(),
                scanned_at: r.get(4)?,
            })
        })
        .optional()?)
}

/// The folders of every library of one kind.
pub fn folders_of_kind(conn: &Connection, kind: &str) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare("SELECT paths FROM libraries WHERE kind=?1")?;
    let rows = stmt.query_map([kind], |r| r.get::<_, String>(0))?;
    let mut out = Vec::new();
    for paths in rows {
        out.extend(serde_json::from_str::<Vec<String>>(&paths?).unwrap_or_default());
    }
    Ok(out)
}

#[derive(Debug, Clone, Serialize)]
pub struct ItemRef {
    pub id: i64,
    pub kind: String,
    pub title: String,
    pub year: Option<i32>,
    pub path: String,
}

#[derive(Debug)]
pub struct ProbeJob {
    pub file_id: i64,
    pub item_id: i64,
    pub path: PathBuf,
    pub item_kind: &'static str,
    pub main: bool,
    pub mtime: i64,
}

#[derive(Default)]
pub struct SyncResult {
    pub added: Vec<ItemRef>,
    pub removed: Vec<ItemRef>,
    pub removed_ids: Vec<i64>,
    pub updated: usize,
    pub seen: usize,
    pub probe: Vec<ProbeJob>,
}

#[derive(Default)]
struct Meta {
    title: String,
    sort_title: Option<String>,
    original_title: Option<String>,
    year: Option<i32>,
    overview: Option<String>,
    tagline: Option<String>,
    rating: Option<f64>,
    content_rating: Option<String>,
    studio: Option<String>,
    release_date: Option<String>,
    edition: Option<String>,
    tmdb_id: Option<i64>,
    imdb_id: Option<String>,
    genres: Vec<String>,
    directors: Vec<String>,
    writers: Vec<String>,
    actors: Vec<(String, Option<String>)>,
    set: Option<String>,
}

fn default_title(f: &FoundItem) -> String {
    match f.kind {
        "season" => match f.index {
            Some(0) => "Specials".to_string(),
            Some(n) => format!("Season {n}"),
            None => "Season".to_string(),
        },
        "episode" if f.name.title.is_empty() => format!("Episode {}", f.index.unwrap_or(0)),
        _ if f.name.title.is_empty() => f.key.rsplit('/').next().unwrap_or("Untitled").to_string(),
        _ => f.name.title.clone(),
    }
}

fn meta_sig(f: &FoundItem) -> String {
    let raw = format!(
        "{}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
        f.name.title,
        f.name.year,
        f.name.edition,
        f.name.tmdb_id,
        f.name.imdb_id,
        f.alt_title,
        f.index,
        f.index_end,
        f.season,
        f.nfo,
        f.series
    );
    sha256_hex(raw.as_bytes())[..20].to_string()
}

fn build_meta(f: &FoundItem) -> Meta {
    let mut m = Meta {
        title: default_title(f),
        original_title: f.alt_title.clone(),
        year: f.name.year,
        edition: f.name.edition.clone(),
        tmdb_id: f.name.tmdb_id,
        imdb_id: f.name.imdb_id.clone(),
        ..Default::default()
    };
    let Some((path, _)) = &f.nfo else { return m };
    let Ok(meta) = std::fs::metadata(path) else { return m };
    if meta.len() > 4 * 1024 * 1024 {
        return m;
    }
    let Ok(bytes) = std::fs::read(path) else { return m };
    let n = parse_nfo(&String::from_utf8_lossy(&bytes));
    if let Some(t) = n.title {
        m.title = t;
    }
    m.sort_title = n.sort_title;
    m.original_title = n.original_title.or(m.original_title);
    m.year = n.year.or(m.year);
    m.overview = n.plot;
    m.tagline = n.tagline;
    m.rating = n.rating;
    m.content_rating = n.mpaa;
    m.studio = n.studio;
    m.release_date = n.premiered;
    m.tmdb_id = n.tmdb_id.or(m.tmdb_id);
    m.imdb_id = n.imdb_id.or(m.imdb_id);
    m.genres = n.genres;
    m.directors = n.directors;
    m.writers = n.writers;
    m.actors = n.actors;
    m.set = n.set;
    m
}

fn under_roots(path: &str, roots: &[String]) -> bool {
    roots.iter().any(|r| {
        let r = r.trim_end_matches('/');
        path == r || path.strip_prefix(r).is_some_and(|rest| rest.starts_with('/') || rest.starts_with('#'))
    })
}

struct ExistingFile {
    id: i64,
    size: i64,
    mtime: i64,
    probed: bool,
}

struct Ctx<'a> {
    tx: &'a Transaction<'a>,
    lib_id: i64,
    gen: i64,
    now: i64,
    existing: HashMap<String, ExistingFile>,
    res: SyncResult,
}

pub fn person_id(tx: &Connection, name: &str) -> rusqlite::Result<i64> {
    tx.execute("INSERT INTO people(name) VALUES(?1) ON CONFLICT(name) DO NOTHING", [name])?;
    tx.query_row("SELECT id FROM people WHERE name=?1", [name], |r| r.get(0))
}

/// Replaces the collection memberships of `item` that came from `source`.
pub fn set_collection(tx: &Connection, item: i64, source: &str, name: Option<&str>) -> rusqlite::Result<()> {
    tx.execute("DELETE FROM collection_items WHERE item_id=?1 AND source=?2", params![item, source])?;
    if let Some(name) = name.map(str::trim).filter(|n| !n.is_empty()) {
        tx.execute("INSERT INTO collections(name, auto, created_at) VALUES(?1, 1, ?2) ON CONFLICT(name) DO NOTHING", params![name, now()])?;
        tx.execute(
            "INSERT OR IGNORE INTO collection_items(collection_id, item_id, source) SELECT id, ?2, ?3 FROM collections WHERE name=?1",
            params![name, item, source],
        )?;
    }
    Ok(())
}

/// Puts a film into the series its folder makes, at its place in it, or takes
/// it out again. What the owner arranged on disk goes before the collection
/// TMDB would put the film in, so one series is not shown twice.
///
/// The series is found again by the name the scan gave it (`scan_name`), so
/// it may be called something else by now: renamed by its owner, or named in
/// the language its films were fetched in.
pub fn set_series(tx: &Connection, item: i64, series: Option<&(String, i32)>) -> rusqlite::Result<()> {
    let was: Vec<i64> = {
        let mut stmt = tx.prepare_cached("SELECT collection_id FROM collection_items WHERE item_id=?1 AND source='folder'")?;
        let rows = stmt.query_map([item], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    tx.execute("DELETE FROM collection_items WHERE item_id=?1 AND source='folder'", [item])?;
    let mut now_in = None;
    if let Some((name, place)) = series.map(|(name, place)| (name.trim(), place)).filter(|(name, _)| !name.is_empty()) {
        let known: Option<i64> =
            tx.query_row("SELECT id FROM collections WHERE scan_name=?1 ORDER BY id LIMIT 1", [name], |r| r.get(0)).optional()?;
        let id = match known {
            Some(id) => id,
            None => {
                // A collection that already has this name is the same series: the scan takes it on.
                tx.execute(
                    "INSERT INTO collections(name, scan_name, auto, created_at) VALUES(?1, ?1, 1, ?2)
                     ON CONFLICT(name) DO UPDATE SET scan_name=COALESCE(scan_name, excluded.scan_name)",
                    params![name, now()],
                )?;
                tx.query_row("SELECT id FROM collections WHERE name=?1", [name], |r| r.get(0))?
            }
        };
        tx.execute(
            "INSERT INTO collection_items(collection_id, item_id, source, ord) VALUES(?1, ?2, 'folder', ?3)
             ON CONFLICT(collection_id, item_id) DO UPDATE SET source='folder', ord=excluded.ord",
            params![id, item, place],
        )?;
        tx.execute("DELETE FROM collection_items WHERE item_id=?1 AND source='tmdb'", [item])?;
        now_in = Some(id);
    }
    for id in was.into_iter().chain(now_in) {
        name_series(tx, id)?;
    }
    Ok(())
}

/// Gives a series a scan made the best name known for it:
///
/// 1. what TMDB calls the set its films are, once two or more of them are
///    fetched and TMDB puts them all in one set, in the language of the
///    latest fetch ("The Hunger Games", "Голодные игры"), unless TMDB has
///    no name for the set in that language and answered in English;
/// 2. or what the names of its films share, as they are now;
/// 3. or what the scan called it.
///
/// A series its owner renamed or added to is theirs, and keeps its name.
pub fn name_series(tx: &Connection, collection: i64) -> rusqlite::Result<()> {
    let row: Option<(String, String)> = tx
        .query_row("SELECT name, scan_name FROM collections WHERE id=?1 AND auto=1 AND scan_name IS NOT NULL", [collection], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?;
    let Some((name, scan_name)) = row else { return Ok(()) };
    // A film of the series: its title, the set TMDB keeps it in (id and name), the language it was fetched in, and when.
    type Film = (String, Option<i64>, Option<String>, Option<String>, i64);
    let films: Vec<Film> = {
        let mut stmt = tx.prepare_cached(
            "SELECT i.title, i.set_tmdb, i.set_name, i.meta_lang, COALESCE(i.fetch_tried, 0)
             FROM collection_items ci JOIN items i ON i.id=ci.item_id WHERE ci.collection_id=?1 AND ci.source='folder' ORDER BY ci.ord, i.id",
        )?;
        let rows = stmt.query_map([collection], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let fetched: Vec<&Film> = films.iter().filter(|f| f.3.is_some()).collect();
    let one_set = fetched.len() >= 2 && fetched[0].1.is_some() && fetched.iter().all(|f| f.1 == fetched[0].1);
    let theirs = fetched
        .iter()
        .max_by_key(|f| f.4)
        .filter(|_| one_set)
        .and_then(|f| Some((f.3.as_deref()?, super::names::set_plain(f.2.as_deref()?))))
        .filter(|(language, name)| !name.is_empty() && crate::lang::written_like(language, name))
        .map(|(_, name)| name);
    let titles: Vec<&str> = films.iter().map(|f| f.0.as_str()).collect();
    let shared = super::names::series_name("", &titles, false);
    for candidate in [theirs, shared, Some(scan_name)].into_iter().flatten() {
        // No two collections share a name: where another one has the best name, the next best is taken.
        if candidate == name || tx.execute("UPDATE OR IGNORE collections SET name=?1 WHERE id=?2", params![candidate, collection])? > 0 {
            break;
        }
    }
    Ok(())
}

/// Whether the scanner has already put this title into a collection (its folder's series, or the set its NFO names).
pub fn in_scanned_collection(tx: &Connection, item: i64) -> rusqlite::Result<bool> {
    tx.query_row("SELECT EXISTS(SELECT 1 FROM collection_items WHERE item_id=?1 AND source IN ('folder', 'nfo'))", [item], |r| r.get(0))
}

/// What a fetch does with the set TMDB keeps a film in: the set's id there
/// and its name in the language of the fetch, or neither for a film in no
/// set. Called once the film is marked as fetched.
///
/// A film its folder or its NFO keeps in a series stays in that one alone.
/// Any other joins the collection called what the set is called, plainly
/// ("The Hunger Games"), or the series of the folder that holds the rest of
/// the set. Then the series the film touches are named anew.
pub fn place_in_set(tx: &Connection, item: i64, set: Option<i64>, set_name: Option<&str>) -> rusqlite::Result<()> {
    tx.execute("UPDATE items SET set_tmdb=?2, set_name=?3 WHERE id=?1", params![item, set, set_name])?;
    let scanned = in_scanned_collection(tx, item)?;
    let theirs = set_name.map(super::names::set_plain).filter(|_| !scanned);
    set_collection(tx, item, "tmdb", theirs.as_deref())?;
    if let Some(set) = set {
        gather_set(tx, set)?;
    }
    prune_collections(tx)?;
    let series: Vec<i64> = {
        let mut stmt = tx.prepare_cached("SELECT collection_id FROM collection_items WHERE item_id=?1 AND source='folder'")?;
        let rows = stmt.query_map([item], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for collection in series {
        name_series(tx, collection)?;
    }
    Ok(())
}

/// Keeps the films of one TMDB set together, wherever they lie on disk. A
/// film outside the folder of its series (a later part kept elsewhere, a
/// second copy) joins the series that folder makes, at the place its year
/// gives it. Left in a collection of its own, it would be shown apart from
/// the rest, and that collection would hold the name the series should have.
///
/// A folder's series stands for a set on the terms on which it takes the
/// set's name: two or more of its films are fetched, and TMDB puts every
/// fetched one in that set. Without such a folder nothing changes here: the
/// films of the set are together under the set's name, as their fetches
/// left them.
fn gather_set(tx: &Connection, set: i64) -> rusqlite::Result<()> {
    let home: Option<i64> = tx
        .query_row(
            "SELECT ci.collection_id FROM collection_items ci JOIN items i ON i.id=ci.item_id
             WHERE ci.source='folder' AND i.meta_lang IS NOT NULL
             GROUP BY ci.collection_id HAVING COUNT(*) >= 2 AND COUNT(*) = SUM(COALESCE(i.set_tmdb = ?1, 0))
             ORDER BY COUNT(*) DESC, ci.collection_id LIMIT 1",
            [set],
            |r| r.get(0),
        )
        .optional()?;
    let Some(home) = home else { return Ok(()) };
    // The films of the set that no folder and no NFO keeps in a series, and are not in this one by their owner's hand.
    let outside: Vec<(i64, Option<i64>)> = {
        let mut stmt = tx.prepare_cached(
            "SELECT i.id, i.year FROM items i WHERE i.kind='movie' AND i.set_tmdb=?1
             AND NOT EXISTS (SELECT 1 FROM collection_items ci WHERE ci.item_id=i.id
                             AND (ci.source IN ('folder', 'nfo') OR (ci.collection_id=?2 AND ci.source<>'tmdb')))",
        )?;
        let rows = stmt.query_map(params![set, home], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for (item, year) in outside {
        // Its place is that of the folder's film that came out last before it, which it then follows by its
        // year: the first film's where it is older than them all, the last one's where its year is not known.
        let place: i64 = tx.query_row(
            "SELECT COALESCE(
               (SELECT ci.ord FROM collection_items ci JOIN items i ON i.id=ci.item_id
                WHERE ci.collection_id=?1 AND ci.source='folder' AND (?2 IS NULL OR i.year <= ?2)
                ORDER BY i.year IS NULL, i.year DESC, ci.ord DESC LIMIT 1),
               (SELECT MIN(ci.ord) FROM collection_items ci WHERE ci.collection_id=?1 AND ci.source='folder'),
               0)",
            params![home, year],
            |r| r.get(0),
        )?;
        tx.execute("DELETE FROM collection_items WHERE item_id=?1 AND source='tmdb'", [item])?;
        tx.execute(
            "INSERT INTO collection_items(collection_id, item_id, source, ord) VALUES(?1, ?2, 'tmdb', ?3)",
            params![home, item, place],
        )?;
    }
    // The collection those films were in may be empty now, and its name free for the series.
    prune_collections(tx)?;
    name_series(tx, home)
}

/// Drops automatically created collections that no longer have members.
pub fn prune_collections(tx: &Connection) -> rusqlite::Result<()> {
    tx.execute("DELETE FROM collections WHERE auto=1 AND id NOT IN (SELECT collection_id FROM collection_items)", [])?;
    Ok(())
}

pub fn set_genres(tx: &Connection, item: i64, genres: &[String]) -> rusqlite::Result<()> {
    tx.execute("DELETE FROM genres WHERE item_id=?1", [item])?;
    for g in genres {
        tx.execute("INSERT OR IGNORE INTO genres(item_id, name) VALUES(?1, ?2)", params![item, g.trim()])?;
    }
    Ok(())
}

impl Ctx<'_> {
    fn set_credits(&self, item: i64, m: &Meta) -> rusqlite::Result<()> {
        self.tx.execute("DELETE FROM credits WHERE item_id=?1", [item])?;
        let mut ord = 0;
        let mut add = |role: &str, name: &str, character: Option<&str>| -> rusqlite::Result<()> {
            if name.trim().is_empty() {
                return Ok(());
            }
            let pid = person_id(self.tx, name.trim())?;
            self.tx.execute(
                "INSERT INTO credits(item_id, person_id, role, character, ord) VALUES(?1, ?2, ?3, ?4, ?5)",
                params![item, pid, role, character, ord],
            )?;
            ord += 1;
            Ok(())
        };
        for (name, role) in &m.actors {
            add("actor", name, role.as_deref())?;
        }
        for d in &m.directors {
            add("director", d, None)?;
        }
        for w in &m.writers {
            add("writer", w, None)?;
        }
        Ok(())
    }

    fn upsert(&mut self, f: &FoundItem, parent: Option<i64>, root: Option<i64>) -> Result<i64> {
        self.res.seen += 1;
        let sig = meta_sig(f);
        let row: Option<(i64, Option<String>, String)> = self
            .tx
            .query_row("SELECT id, meta_sig, locks FROM items WHERE library_id=?1 AND path=?2", params![self.lib_id, f.key], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()?;

        let id = match row {
            None => {
                let m = build_meta(f);
                let sort = sort_key(m.sort_title.as_deref().unwrap_or(&m.title));
                let search = search_key(&[Some(&m.title), m.original_title.as_deref()]);
                self.tx.execute(
                    "INSERT INTO items(library_id, parent_id, root_id, kind, path, title, sort_title, search, original_title, year,
                        overview, tagline, rating, content_rating, studio, release_date, edition, index_number, index_end,
                        season_number, tmdb_id, imdb_id, meta_sig, added_at, updated_at, scan_gen)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?24,?25)",
                    params![
                        self.lib_id,
                        parent,
                        root,
                        f.kind,
                        f.key,
                        m.title,
                        sort,
                        search,
                        m.original_title,
                        m.year,
                        m.overview,
                        m.tagline,
                        m.rating,
                        m.content_rating,
                        m.studio,
                        m.release_date,
                        m.edition,
                        f.index,
                        f.index_end,
                        f.season,
                        m.tmdb_id,
                        m.imdb_id,
                        sig,
                        self.now,
                        self.gen
                    ],
                )?;
                let id = self.tx.last_insert_rowid();
                set_genres(self.tx, id, &m.genres)?;
                self.set_credits(id, &m)?;
                set_collection(self.tx, id, "nfo", m.set.as_deref())?;
                set_series(self.tx, id, f.series.as_ref())?;
                if matches!(f.kind, "movie" | "show" | "episode" | "photo" | "video") {
                    self.res.added.push(ItemRef {
                        id,
                        kind: f.kind.to_string(),
                        title: m.title.clone(),
                        year: m.year,
                        path: f.key.clone(),
                    });
                }
                id
            }
            Some((id, old_sig, locks)) => {
                self.tx
                    .execute("UPDATE items SET scan_gen=?1, parent_id=?2, root_id=?3 WHERE id=?4", params![self.gen, parent, root, id])?;
                if old_sig.as_deref() != Some(sig.as_str()) {
                    self.refresh(id, f, &sig, &locks)?;
                    self.res.updated += 1;
                }
                id
            }
        };

        self.sync_images(id, &f.images)?;
        self.sync_files(id, f)?;
        for c in &f.children {
            self.upsert(c, Some(id), Some(root.unwrap_or(id)))?;
        }
        Ok(id)
    }

    /// Re-applies name- and NFO-derived metadata, leaving locked fields alone.
    fn refresh(&self, id: i64, f: &FoundItem, sig: &str, locks: &str) -> Result<()> {
        let locks: HashMap<String, String> = serde_json::from_str(locks).unwrap_or_default();
        let m = build_meta(f);
        let mut sets: Vec<(&str, Value)> = vec![
            ("meta_sig", sig.to_string().into()),
            ("index_number", f.index.into()),
            ("index_end", f.index_end.into()),
            ("season_number", f.season.into()),
            ("updated_at", self.now.into()),
        ];
        let mut put = |field: &'static str, v: Value| {
            if !locks.contains_key(field) {
                sets.push((field, v));
            }
        };
        put("original_title", m.original_title.clone().into());
        put("year", m.year.into());
        put("overview", m.overview.clone().into());
        put("tagline", m.tagline.clone().into());
        put("rating", m.rating.into());
        put("content_rating", m.content_rating.clone().into());
        put("studio", m.studio.clone().into());
        put("release_date", m.release_date.clone().into());
        put("edition", m.edition.clone().into());
        put("tmdb_id", m.tmdb_id.into());
        put("imdb_id", m.imdb_id.clone().into());
        if !locks.contains_key("title") {
            sets.push(("title", m.title.clone().into()));
            sets.push(("sort_title", sort_key(m.sort_title.as_deref().unwrap_or(&m.title)).into()));
            sets.push(("search", search_key(&[Some(&m.title), m.original_title.as_deref()]).into()));
        }
        let sql = format!("UPDATE items SET {} WHERE id=?", sets.iter().map(|(k, _)| format!("{k}=?")).collect::<Vec<_>>().join(", "));
        let mut values: Vec<Value> = sets.into_iter().map(|(_, v)| v).collect();
        values.push(id.into());
        self.tx.execute(&sql, params_from_iter(values))?;
        if !locks.contains_key("genres") {
            set_genres(self.tx, id, &m.genres)?;
        }
        if !locks.contains_key("credits") {
            self.set_credits(id, &m)?;
        }
        set_collection(self.tx, id, "nfo", m.set.as_deref())?;
        set_series(self.tx, id, f.series.as_ref())?;
        Ok(())
    }

    fn sync_images(&self, item: i64, found: &[FoundImage]) -> Result<()> {
        let mut stmt = self.tx.prepare_cached("SELECT id, kind, path, mtime FROM images WHERE item_id=?1 AND source='local'")?;
        let existing: Vec<(i64, String, String, i64)> =
            stmt.query_map([item], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<rusqlite::Result<_>>()?;
        if existing.is_empty() && found.is_empty() {
            return Ok(());
        }
        for (id, kind, path, mtime) in &existing {
            match found.iter().find(|f| f.kind == kind && path_str(&f.path) == *path) {
                None => {
                    self.tx.execute("DELETE FROM images WHERE id=?1", [id])?;
                }
                Some(f) if f.mtime != *mtime => {
                    self.tx.execute("UPDATE images SET mtime=?1 WHERE id=?2", params![f.mtime, id])?;
                }
                _ => {}
            }
        }
        for (ord, f) in found.iter().enumerate() {
            let path = path_str(&f.path);
            if !existing.iter().any(|(_, k, p, _)| k == f.kind && *p == path) {
                self.tx.execute(
                    "INSERT OR IGNORE INTO images(item_id, kind, source, prio, path, mtime, ord) VALUES(?1, ?2, 'local', 1, ?3, ?4, ?5)",
                    params![item, f.kind, path, f.mtime, ord as i64],
                )?;
            }
        }
        Ok(())
    }

    fn sync_files(&mut self, item: i64, f: &FoundItem) -> Result<()> {
        for ff in &f.files {
            let path = path_str(&ff.path);
            let role = match ff.extra_type {
                None => "main",
                Some(kind) if super::names::is_music_type(kind) => "music",
                Some(_) => "extra",
            };
            let sidecars = serde_json::to_string(&ff.sidecars)?;
            let (size, mtime) = (ff.size as i64, ff.mtime);
            let (file_id, needs_probe) = match self.existing.remove(&path) {
                Some(e) if e.size == size && e.mtime == mtime => {
                    self.tx.execute(
                        "UPDATE files SET item_id=?1, role=?2, extra_type=?3, label=?4, sidecars=?5, scan_gen=?6 WHERE id=?7",
                        params![item, role, ff.extra_type, ff.label, sidecars, self.gen, e.id],
                    )?;
                    (e.id, !e.probed)
                }
                _ => {
                    // New or changed on disk (or claimed from another library that overlaps this folder).
                    let id: i64 = self.tx.query_row(
                        "INSERT INTO files(item_id, path, size, mtime, role, extra_type, label, sidecars, scan_gen)
                         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                         ON CONFLICT(path) DO UPDATE SET item_id=excluded.item_id, size=excluded.size, mtime=excluded.mtime,
                           role=excluded.role, extra_type=excluded.extra_type, label=excluded.label, sidecars=excluded.sidecars,
                           scan_gen=excluded.scan_gen, probed=0, probe=NULL
                         RETURNING id",
                        params![item, path, size, mtime, role, ff.extra_type, ff.label, sidecars, self.gen],
                        |r| r.get(0),
                    )?;
                    (id, true)
                }
            };
            if needs_probe {
                self.res.probe.push(ProbeJob {
                    file_id,
                    item_id: item,
                    path: ff.path.clone(),
                    item_kind: f.kind,
                    main: ff.extra_type.is_none(),
                    mtime,
                });
            }
        }
        Ok(())
    }
}

/// Synchronises one library. `roots_ok` lists the folders that were reachable:
/// content under an unreachable folder (unplugged disk) is left untouched.
pub fn apply(conn: &mut Connection, lib: &LibraryRow, roots_ok: &[String], found: &[FoundItem]) -> Result<SyncResult> {
    let tx = conn.transaction()?;
    let gen: i64 = tx.query_row("UPDATE libraries SET scan_gen = scan_gen + 1 WHERE id=?1 RETURNING scan_gen", [lib.id], |r| r.get(0))?;

    let mut existing = HashMap::new();
    {
        let mut stmt =
            // Only what a scan put there: a file with an origin (a pulled trailer, theme music)
            // lives in the server's own folder and is not for a scan to find or to remove.
            tx.prepare("SELECT f.path, f.id, f.size, f.mtime, f.probed FROM files f JOIN items i ON i.id=f.item_id WHERE i.library_id=?1 AND f.origin IS NULL")?;
        let rows = stmt.query_map([lib.id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                ExistingFile { id: r.get(1)?, size: r.get(2)?, mtime: r.get(3)?, probed: r.get::<_, i64>(4)? != 0 },
            ))
        })?;
        for row in rows {
            let (path, file) = row?;
            existing.insert(path, file);
        }
    }

    let mut ctx = Ctx { tx: &tx, lib_id: lib.id, gen, now: now(), existing, res: SyncResult::default() };
    for f in found {
        ctx.upsert(f, None, None)?;
    }
    let Ctx { existing, mut res, .. } = ctx;

    // Not seen again, so gone — but only where this scan could really look.
    // Under a folder that was missing, empty or not fully readable (a disk
    // unplugged, a network share offline) everything is kept. What lies
    // under none of the library's folders any more goes too: that folder was
    // taken out of the library.
    let gone = |path: &str| under_roots(path, roots_ok) || !under_roots(path, &lib.paths);
    for (path, file) in &existing {
        if gone(path) {
            tx.execute("DELETE FROM files WHERE id=?1", [file.id])?;
        }
    }
    // Items that were not seen again.
    let stale: Vec<ItemRef> = {
        // A film pinned from the release calendar has no files a scan could see: it stays until it is unpinned, or
        // until the film itself comes (`wanted::fold`).
        let mut stmt = tx.prepare("SELECT id, kind, title, year, path FROM items WHERE library_id=?1 AND scan_gen<?2 AND wanted=0")?;
        let rows = stmt.query_map(params![lib.id, gen], |r| {
            Ok(ItemRef { id: r.get(0)?, kind: r.get(1)?, title: r.get(2)?, year: r.get(3)?, path: r.get(4)? })
        })?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for item in stale {
        if !gone(&item.path) {
            continue;
        }
        tx.execute("DELETE FROM items WHERE id=?1", [item.id])?;
        res.removed_ids.push(item.id);
        if matches!(item.kind.as_str(), "movie" | "show" | "episode" | "photo" | "video") {
            res.removed.push(item);
        }
    }
    tx.execute("DELETE FROM people WHERE id NOT IN (SELECT person_id FROM credits)", [])?;
    prune_collections(&tx)?;
    tx.commit()?;
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// One scan of library 1, as the scanner does it, where only `readable` folders could be looked at.
    fn scan(db: &crate::db::Db, readable: &[&Path]) -> SyncResult {
        let lib = load_library(&db.get().unwrap(), 1).unwrap().unwrap();
        let mut found = Vec::new();
        let mut roots_ok = Vec::new();
        for p in &lib.paths {
            if readable.iter().any(|r| crate::util::path_str(r) == *p) {
                crate::scan::walk::walk_movies(Path::new(p), &mut found);
                roots_ok.push(p.clone());
            }
        }
        let mut conn = db.get().unwrap();
        apply(&mut conn, &lib, &roots_ok, &found).unwrap()
    }

    fn films(db: &crate::db::Db) -> Vec<String> {
        let conn = db.get().unwrap();
        let mut stmt = conn.prepare("SELECT title FROM items WHERE kind='movie' ORDER BY title").unwrap();
        let rows = stmt.query_map([], |r| r.get(0)).unwrap();
        rows.flatten().collect()
    }

    #[test]
    fn only_what_a_scan_could_look_at_is_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b) = (tmp.path().join("a"), tmp.path().join("b"));
        for (dir, name) in [(&a, "Film One (2001)"), (&b, "Film Two (2002)")] {
            std::fs::create_dir_all(dir.join(name)).unwrap();
            std::fs::write(dir.join(name).join(format!("{name}.mkv")), b"not really a film").unwrap();
        }
        let db = crate::db::Db::open(&tmp.path().join("kinoteka.db")).unwrap();
        let both = serde_json::to_string(&[crate::util::path_str(&a), crate::util::path_str(&b)]).unwrap();
        db.get()
            .unwrap()
            .execute("INSERT INTO libraries(name, kind, paths, created_at) VALUES ('Movies', 'movies', ?1, 0)", [&both])
            .unwrap();

        scan(&db, &[&a, &b]);
        assert_eq!(films(&db), ["Film One", "Film Two"]);

        // The second folder is offline: a disk unplugged, a share not mounted. Its film stays.
        let quiet = scan(&db, &[&a]);
        assert_eq!(films(&db), ["Film One", "Film Two"]);
        assert!(quiet.removed.is_empty());

        // A film really deleted from a folder that could be read goes; the offline one still stays.
        std::fs::remove_dir_all(a.join("Film One (2001)")).unwrap();
        let gone = scan(&db, &[&a]);
        assert_eq!(films(&db), ["Film Two"]);
        assert_eq!(gone.removed.len(), 1);

        // A pulled trailer is the server's own file, outside every library folder: scans leave it alone.
        let item: i64 = db.get().unwrap().query_row("SELECT id FROM items WHERE title='Film Two'", [], |r| r.get(0)).unwrap();
        db.get()
            .unwrap()
            .execute(
                "INSERT INTO files(item_id, path, size, mtime, role, extra_type, probed, origin) VALUES (?1, '/data/metadata/items/2/extras/t.mp4', 1, 0, 'extra', 'trailer', 1, 'youtube:abcdefghijk')",
                [item],
            )
            .unwrap();
        scan(&db, &[&a]);
        let pulled: i64 = db.get().unwrap().query_row("SELECT COUNT(*) FROM files WHERE origin IS NOT NULL", [], |r| r.get(0)).unwrap();
        assert_eq!(pulled, 1);

        // Taking the offline folder out of the library is how its films are dropped.
        let only_a = serde_json::to_string(&[crate::util::path_str(&a)]).unwrap();
        db.get().unwrap().execute("UPDATE libraries SET paths=?1 WHERE id=1", [&only_a]).unwrap();
        scan(&db, &[&a]);
        assert!(films(&db).is_empty());
    }

    #[test]
    fn a_series_keeps_its_films_whatever_it_is_called() {
        let tmp = tempfile::tempdir().unwrap();
        let (lib, saga) = (tmp.path().join("lib"), tmp.path().join("lib").join("Saga"));
        std::fs::create_dir_all(&saga).unwrap();
        for name in ["01. Сага - Начало (2001).mkv", "02. Сага - Конец (2002).mkv"] {
            std::fs::write(saga.join(name), b"not really a film").unwrap();
        }
        let db = crate::db::Db::open(&tmp.path().join("kinoteka.db")).unwrap();
        let paths = serde_json::to_string(&[crate::util::path_str(&lib)]).unwrap();
        db.get()
            .unwrap()
            .execute("INSERT INTO libraries(name, kind, paths, created_at) VALUES ('Movies', 'movies', ?1, 0)", [&paths])
            .unwrap();
        let series = |db: &crate::db::Db| -> Vec<(i64, String, i64)> {
            let conn = db.get().unwrap();
            let mut stmt = conn
                .prepare("SELECT c.id, c.name, (SELECT COUNT(*) FROM collection_items ci WHERE ci.collection_id=c.id) FROM collections c ORDER BY c.id")
                .unwrap();
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
            rows.flatten().collect()
        };
        // What a fetch leaves on a film: its name and language, and the set TMDB puts it in.
        let when = std::cell::Cell::new(0);
        let fetched_in = |db: &crate::db::Db, language: &str, like: &str, title: &str, set: i64, set_name: &str| {
            let conn = db.get().unwrap();
            when.set(when.get() + 1);
            let changed = conn
                .execute(
                    "UPDATE items SET title=?2, meta_lang=?6, set_tmdb=?3, set_name=?4, fetch_tried=?5, locks='{\"title\":\"tmdb\"}' WHERE title LIKE ?1",
                    params![like, title, set, set_name, when.get(), language],
                )
                .unwrap();
            assert_eq!(changed, 1, "{like}");
            let id: i64 = conn.query_row("SELECT id FROM collections WHERE scan_name='Сага'", [], |r| r.get(0)).unwrap();
            name_series(&conn, id).unwrap();
        };
        let fetched =
            |db: &crate::db::Db, like: &str, title: &str, set: i64, set_name: &str| fetched_in(db, "en-US", like, title, set, set_name);

        scan(&db, &[&lib]);
        assert_eq!(films(&db), ["Сага - Конец", "Сага - Начало"]);
        let id = series(&db)[0].0;
        assert_eq!(series(&db), [(id, "Сага".to_string(), 2)]);

        // One film fetched says nothing yet; two that TMDB keeps in one set name the series, in the language of the later fetch.
        fetched(&db, "%Начало", "The Beginning", 77, "Saga Collection");
        assert_eq!(series(&db), [(id, "Сага".to_string(), 2)]);
        fetched(&db, "%Конец", "The End", 77, "Saga Collection");
        assert_eq!(series(&db), [(id, "Saga".to_string(), 2)]);
        fetched_in(&db, "ru-RU", "%Beginning", "Начало", 77, "Сага (Коллекция)");
        assert_eq!(series(&db), [(id, "Сага".to_string(), 2)]);
        // Where TMDB has no name for the set in the language and answers in English, that is no name for it:
        // what the films' names share is, and failing that what the scan called it.
        fetched_in(&db, "ru-RU", "%End", "Сказание: Конец", 77, "Saga Collection");
        fetched_in(&db, "ru-RU", "Начало", "Сказание: Начало", 77, "Saga Collection");
        assert_eq!(series(&db), [(id, "Сказание".to_string(), 2)]);
        fetched(&db, "%Начало", "Saga: The Beginning", 77, "Saga Collection");
        fetched(&db, "%Конец", "Saga: The End", 77, "Saga Collection");
        assert_eq!(series(&db), [(id, "Saga".to_string(), 2)]);

        // A film that joins the folder later joins the series, though the scan knows it by another name than it has now.
        std::fs::write(saga.join("03. Сага - Потом (2003).mkv"), b"not really a film").unwrap();
        scan(&db, &[&lib]);
        assert_eq!(series(&db), [(id, "Saga".to_string(), 3)]);
        let order: Vec<String> = {
            let conn = db.get().unwrap();
            let mut stmt = conn
                .prepare(
                    "SELECT i.title FROM collection_items ci JOIN items i ON i.id=ci.item_id WHERE ci.collection_id=?1 ORDER BY ci.ord",
                )
                .unwrap();
            let rows = stmt.query_map([id], |r| r.get(0)).unwrap();
            rows.flatten().collect()
        };
        assert_eq!(order, ["Saga: The Beginning", "Saga: The End", "Сага - Потом"]);

        // TMDB keeps the third film in another set: the series is the owner's own. It is called
        // what its films' names share, and failing that what the scan called it.
        fetched(&db, "%Потом", "Later", 78, "Later Collection");
        assert_eq!(series(&db), [(id, "Сага".to_string(), 3)]);
        fetched(&db, "Later", "Saga: After", 78, "Later Collection");
        assert_eq!(series(&db), [(id, "Saga".to_string(), 3)]);

        // A name another collection has is not taken from it.
        db.get().unwrap().execute("INSERT INTO collections(name, auto, created_at) VALUES('Saga Forever', 0, 0)", []).unwrap();
        fetched(&db, "%After", "Saga Forever", 78, "Later Collection");
        fetched(&db, "%Beginning", "Saga Forever: The Beginning", 77, "Saga Collection");
        fetched(&db, "%End", "Saga Forever: The End", 77, "Saga Collection");
        assert_eq!(series(&db)[0], (id, "Сага".to_string(), 3));

        // Renamed by its owner, it keeps that name through fetches and scans, and still takes in what the folder gains and loses.
        db.get().unwrap().execute("UPDATE collections SET name='Моя сага', auto=0 WHERE id=?1", [id]).unwrap();
        fetched(&db, "%End", "Saga: The End", 77, "Saga Collection");
        std::fs::write(saga.join("04. Сага - Ещё (2004).mkv"), b"not really a film").unwrap();
        std::fs::remove_file(saga.join("01. Сага - Начало (2001).mkv")).unwrap();
        scan(&db, &[&lib]);
        assert_eq!(series(&db)[0], (id, "Моя сага".to_string(), 3));
    }

    #[test]
    fn a_film_outside_the_folder_of_its_series_joins_it() {
        let tmp = tempfile::tempdir().unwrap();
        let (lib, saga) = (tmp.path().join("lib"), tmp.path().join("lib").join("Сага"));
        std::fs::create_dir_all(&saga).unwrap();
        for name in ["01. Сага - Начало (2001).mkv", "02. Сага - Конец (2002).mkv", "03. Сага - Ещё (2004).mkv"] {
            std::fs::write(saga.join(name), b"not really a film").unwrap();
        }
        // Outside the folder: a second copy of the second film, a part that came out between two others, and one older than them all.
        for name in ["Конец саги 1080p (2002).mkv", "Потом (2003).mkv", "Раньше (1999).mkv", "Другое (1995).mkv"]
        {
            std::fs::write(lib.join(name), b"not really a film").unwrap();
        }
        let db = crate::db::Db::open(&tmp.path().join("kinoteka.db")).unwrap();
        let paths = serde_json::to_string(&[crate::util::path_str(&lib)]).unwrap();
        db.get()
            .unwrap()
            .execute("INSERT INTO libraries(name, kind, paths, created_at) VALUES ('Movies', 'movies', ?1, 0)", [&paths])
            .unwrap();
        // Every collection: its name, and its films in the order they are shown in.
        let series = |db: &crate::db::Db| -> Vec<(String, Vec<String>)> {
            let conn = db.get().unwrap();
            let mut stmt = conn.prepare("SELECT id, name FROM collections ORDER BY id").unwrap();
            let all: Vec<(i64, String)> = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().flatten().collect();
            let mut films = conn
                .prepare(
                    "SELECT i.title FROM collection_items ci JOIN items i ON i.id=ci.item_id WHERE ci.collection_id=?1
                     ORDER BY ci.ord, i.year IS NULL, i.year, i.sort_title",
                )
                .unwrap();
            all.into_iter().map(|(id, name)| (name, films.query_map([id], |r| r.get(0)).unwrap().flatten().collect())).collect()
        };
        let named = |name: &str, films: &[&str]| (name.to_string(), films.iter().map(|f| f.to_string()).collect::<Vec<_>>());
        // What a fetch leaves on a film: its name and language, and the set TMDB puts it in.
        let when = std::cell::Cell::new(0);
        let fetched = |language: &str, like: &str, title: &str, set: i64, set_name: &str| {
            let conn = db.get().unwrap();
            when.set(when.get() + 1);
            let id: i64 = conn.query_row("SELECT id FROM items WHERE title LIKE ?1", [like], |r| r.get(0)).unwrap();
            conn.execute(
                "UPDATE items SET title=?2, sort_title=?2, meta_lang=?4, fetch_tried=?3, locks='{\"title\":\"tmdb\"}' WHERE id=?1",
                params![id, title, when.get(), language],
            )
            .unwrap();
            place_in_set(&conn, id, Some(set), Some(set_name)).unwrap();
        };

        scan(&db, &[&lib]);
        assert_eq!(series(&db), [named("Сага", &["Сага - Начало", "Сага - Конец", "Сага - Ещё"])]);

        // The copy outside the folder is fetched first. Nothing says yet that the folder is that set,
        // so the film is kept under the set's name; one film of the folder fetched still says nothing.
        fetched("en-US", "Конец саги%", "Saga: The End", 77, "Saga Collection");
        fetched("en-US", "%Начало", "Saga: The Beginning", 77, "Saga Collection");
        assert_eq!(series(&db), [named("Сага", &["Saga: The Beginning", "Сага - Конец", "Сага - Ещё"]), named("Saga", &["Saga: The End"])]);
        // The second one does: the folder is the set. The copy joins it, next to the film it is a copy of,
        // and the series has the set's name, which the copy's own collection no longer holds.
        fetched("en-US", "%- Конец", "Saga: The End", 77, "Saga Collection");
        assert_eq!(series(&db), [named("Saga", &["Saga: The Beginning", "Saga: The End", "Saga: The End", "Сага - Ещё"])]);
        // Parts kept outside the folder stand where their years put them.
        fetched("en-US", "Потом", "Saga: Later", 77, "Saga Collection");
        fetched("en-US", "Раньше", "Saga: Before", 77, "Saga Collection");
        fetched("en-US", "%Ещё", "Saga: More", 77, "Saga Collection");
        let all = ["Saga: Before", "Saga: The Beginning", "Saga: The End", "Saga: The End", "Saga: Later", "Saga: More"];
        assert_eq!(series(&db), [named("Saga", &all)]);
        // A film of another set is no part of it.
        fetched("en-US", "Другое", "Other", 78, "Other Collection");
        assert_eq!(series(&db), [named("Saga", &all), named("Other", &["Other"])]);

        // Another language, and again a film outside the folder is the first to be fetched in it:
        // it stays in the series, which is renamed once its own films say so.
        fetched("ru-RU", "Saga: Later", "Сага: Потом", 77, "Сага (Коллекция)");
        assert_eq!(series(&db)[0].0, "Saga");
        assert_eq!(series(&db)[0].1.len(), 6);
        fetched("ru-RU", "Saga: More", "Сага: Ещё", 77, "Сага (Коллекция)");
        assert_eq!(
            series(&db)[0],
            named("Сага", &["Saga: Before", "Saga: The Beginning", "Saga: The End", "Saga: The End", "Сага: Потом", "Сага: Ещё"])
        );
        assert_eq!(series(&db).len(), 2);

        // A scan changes none of it.
        scan(&db, &[&lib]);
        assert_eq!(series(&db)[0].1.len(), 6);

        // Once TMDB keeps a film of the folder in another set, the folder is the owner's own series and stands
        // for no set: a film from outside that is fetched again goes where the set's name says.
        fetched("ru-RU", "Сага: Ещё", "Ещё", 78, "Other Collection");
        fetched("en-US", "Сага: Потом", "Saga: Later", 77, "Saga Collection");
        let now = series(&db);
        assert_eq!(now[0], named("Сага", &["Saga: Before", "Saga: The Beginning", "Saga: The End", "Saga: The End", "Ещё"]));
        assert!(now.contains(&named("Saga", &["Saga: Later"])), "{now:?}");
    }

    #[test]
    fn root_prefixes() {
        let roots = vec!["/media/movies".to_string(), "/mnt/tv/".to_string()];
        assert!(under_roots("/media/movies/Heat (1995)", &roots));
        assert!(under_roots("/mnt/tv/Show#S1E2", &roots));
        assert!(under_roots("/media/movies", &roots));
        assert!(!under_roots("/media/movies2/Heat", &roots));
        assert!(!under_roots("/other", &roots));
    }
}
