//! Collections that keep themselves up to date. Three kinds:
//!
//! - **Studios**: the films of a studio whose name stands for a body of work people look for as one (Studio Ghibli,
//!   Pixar, Soyuzmultfilm…), once the library has two of them.
//! - **Directors**: the films of anyone who directed three or more of the library's films.
//! - **Searches someone kept**: any search (`genre:animation year:1980s`), kept as a collection of their own.
//!
//! Each is a search (its `rule`); what it holds is worked out again whenever titles change. A studio's or director's
//! collection someone deleted stays away.

use crate::db::Db;
use crate::model::{self, ItemQuery};
use crate::search::{term, Field};
use crate::util::now;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

/// A search a collection keeps to. `except` are titles someone took out of it by hand.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub q: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub except: Vec<i64>,
}

impl Rule {
    pub fn query(&self) -> ItemQuery {
        ItemQuery { q: Some(self.q.clone()), kind: self.kind.clone(), ..Default::default() }
    }
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
    pub fn parse(json: &str) -> Option<Rule> {
        serde_json::from_str::<Rule>(json).ok().filter(|r| !r.q.trim().is_empty())
    }
}

/// Well-known studios: the name the collection takes (in English, and in Russian where the studio's own is), and the
/// word its films' studios are found by.
const STUDIOS: &[(&str, Option<&str>, &str)] = &[
    ("Studio Ghibli", Some("Студия Гибли"), "ghibli"),
    ("Pixar", None, "pixar"),
    ("Walt Disney Animation Studios", None, "walt disney animation"),
    ("DreamWorks Animation", None, "dreamworks animation"),
    ("Illumination", None, "illumination"),
    ("Laika", None, "laika"),
    ("Aardman", None, "aardman"),
    ("Blue Sky Studios", None, "blue sky studios"),
    ("Sony Pictures Animation", None, "sony pictures animation"),
    ("Cartoon Saloon", None, "cartoon saloon"),
    ("Studio Ponoc", None, "studio ponoc"),
    ("Toei Animation", None, "toei animation"),
    ("Kyoto Animation", None, "kyoto animation"),
    ("Production I.G", None, "production i.g"),
    ("CoMix Wave Films", None, "comix wave"),
    ("Marvel Studios", None, "marvel studios"),
    ("Lucasfilm", None, "lucasfilm"),
    ("A24", None, "a24"),
    ("Blumhouse", None, "blumhouse"),
    ("Amblin Entertainment", None, "amblin"),
    ("Aardman", None, "aardman animations"),
    ("Soyuzmultfilm", Some("Союзмультфильм"), "soyuzmultfilm"),
    ("Mosfilm", Some("Мосфильм"), "mosfilm"),
    ("Lenfilm", Some("Ленфильм"), "lenfilm"),
    ("Gorky Film Studio", Some("Киностудия имени Горького"), "gorky film"),
    ("Melnitsa", Some("Мельница"), "melnitsa"),
    ("Wizart Animation", Some("Wizart"), "wizart"),
    ("CTB Film Company", Some("СТВ"), "ctb film"),
    ("Bazelevs", Some("Базелевс"), "bazelevs"),
];

/// Films a studio needs in the library before it is a collection, and films a director needs.
const STUDIO_FILMS: usize = 2;
const DIRECTOR_FILMS: i64 = 3;

fn dismissed(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    let v: Option<String> = conn.query_row("SELECT value FROM settings WHERE key='collections.dismissed'", [], |r| r.get(0)).optional()?;
    Ok(v.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default())
}

fn set_dismissed(conn: &Connection, list: &[String]) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO settings(key, value) VALUES('collections.dismissed', ?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        [serde_json::to_string(list).unwrap_or_default()],
    )?;
    Ok(())
}

/// Called when a collection is deleted: a studio's or director's one is not made again.
pub fn dismiss(conn: &Connection, kind: &str, rule: Option<&str>) -> rusqlite::Result<()> {
    let Some(rule) = rule.and_then(Rule::parse) else { return Ok(()) };
    if !matches!(kind, "studio" | "director") {
        return Ok(());
    }
    let mut list = dismissed(conn)?;
    if !list.contains(&rule.q) {
        list.push(rule.q);
        set_dismissed(conn, &list)?;
    }
    Ok(())
}

/// Called when someone keeps a search as a collection: a search they dismissed before may come back.
pub fn undismiss(conn: &Connection, q: &str) -> rusqlite::Result<()> {
    let mut list = dismissed(conn)?;
    let before = list.len();
    list.retain(|d| d != q);
    if list.len() != before {
        set_dismissed(conn, &list)?;
    }
    Ok(())
}

/// Makes or removes one studio's or director's collection, as `wanted` says. One someone renamed or added to is
/// theirs (`auto` = 0) and stays.
fn keep_auto(conn: &Connection, kind: &str, name: &str, rule: &Rule, wanted: bool, dismissed: &[String]) -> rusqlite::Result<()> {
    let json = rule.to_json();
    let existing: Option<(i64, bool)> = conn
        .query_row(
            "SELECT id, auto FROM collections WHERE kind=?1 AND json_extract(rule, '$.q')=?2 ORDER BY auto, id LIMIT 1",
            params![kind, rule.q],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    match existing {
        None if wanted && !dismissed.contains(&rule.q) => {
            conn.execute(
                "INSERT OR IGNORE INTO collections(name, auto, created_at, kind, rule) VALUES(?1, 1, ?2, ?3, ?4)",
                params![name, now(), kind, json],
            )?;
        }
        Some((id, true)) if !wanted => {
            conn.execute("DELETE FROM collections WHERE id=?1", [id])?;
        }
        _ => {}
    }
    Ok(())
}

/// Puts into a collection that keeps to a search what the search finds now, in order of year.
pub fn refresh_one(conn: &Connection, id: i64) -> rusqlite::Result<()> {
    let rule: Option<String> = conn.query_row("SELECT rule FROM collections WHERE id=?1", [id], |r| r.get(0)).optional()?.flatten();
    conn.execute("DELETE FROM collection_items WHERE collection_id=?1 AND source='rule'", [id])?;
    let Some(rule) = rule.as_deref().and_then(Rule::parse) else { return Ok(()) };
    let ids = model::matching_ids(conn, &rule.query())?;
    let mut add =
        conn.prepare_cached("INSERT OR IGNORE INTO collection_items(collection_id, item_id, source, ord) VALUES(?1, ?2, 'rule', ?3)")?;
    for (n, item) in ids.into_iter().filter(|i| !rule.except.contains(i)).enumerate() {
        add.execute(params![id, item, n as i64])?;
    }
    Ok(())
}

/// Makes the studios' and directors' collections the library calls for, drops those it no longer does, and fills
/// every collection that keeps to a search.
pub fn refresh(conn: &mut Connection, russian: bool) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    let dismissed = dismissed(&tx)?;
    let mut seen: Vec<&str> = Vec::new();
    for (english, ru, word) in STUDIOS {
        if seen.contains(word) {
            continue;
        }
        seen.push(word);
        let rule = Rule { q: term(Field::Studio, word), kind: Some("movie".into()), except: Vec::new() };
        let films = model::matching_ids(&tx, &rule.query())?.len();
        let name = if russian { ru.unwrap_or(english) } else { english };
        keep_auto(&tx, "studio", name, &rule, films >= STUDIO_FILMS, &dismissed)?;
    }

    let directors: Vec<String> = {
        let mut stmt = tx.prepare(&format!(
            "SELECT pe.name FROM credits cr JOIN people pe ON pe.id=cr.person_id JOIN items i ON i.id=cr.item_id
             WHERE cr.role='director' AND i.kind='movie' AND i.hidden=0 AND {}
             GROUP BY pe.id HAVING COUNT(DISTINCT i.id) >= ?1 ORDER BY pe.name",
            model::not_a_copy("i")
        ))?;
        let rows = stmt.query_map([DIRECTOR_FILMS], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let rules: Vec<(Rule, &String)> = directors
        .iter()
        .map(|name| (Rule { q: term(Field::Director, name), kind: Some("movie".into()), except: Vec::new() }, name))
        .collect();
    for (rule, name) in &rules {
        keep_auto(&tx, "director", name, rule, true, &dismissed)?;
    }
    // A director with fewer films now than a collection needs.
    let made: Vec<(i64, Option<String>)> = {
        let mut stmt = tx.prepare("SELECT id, json_extract(rule, '$.q') FROM collections WHERE kind='director' AND auto=1")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for (id, q) in made {
        if !rules.iter().any(|(r, _)| Some(&r.q) == q.as_ref()) {
            tx.execute("DELETE FROM collections WHERE id=?1", [id])?;
        }
    }

    let kept: Vec<i64> = {
        let mut stmt = tx.prepare("SELECT id FROM collections WHERE rule IS NOT NULL")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for id in kept {
        refresh_one(&tx, id)?;
    }
    tx.commit()
}

/// Works the collections out again a moment after titles change: many changes in a row (a scan, a run of fetches)
/// make one refresh.
pub struct Smart {
    wake: Mutex<mpsc::Sender<()>>,
}

impl Smart {
    pub fn start(db: Arc<Db>) -> Arc<Smart> {
        let (tx, rx) = mpsc::channel::<()>();
        std::thread::Builder::new()
            .name("collections".into())
            .spawn(move || {
                while rx.recv().is_ok() {
                    std::thread::sleep(Duration::from_secs(2));
                    while rx.try_recv().is_ok() {}
                    if let Err(e) = run(&db) {
                        tracing::warn!("could not bring the collections up to date: {e}");
                    }
                }
            })
            .expect("collections thread");
        let smart = Arc::new(Smart { wake: Mutex::new(tx) });
        smart.touch();
        smart
    }

    /// Titles changed: the collections are worked out again shortly.
    pub fn touch(&self) {
        let _ = self.wake.lock().unwrap().send(());
    }
}

pub fn run(db: &Db) -> anyhow::Result<()> {
    let russian = crate::lang::stored(db).starts_with("ru");
    let mut c = db.get()?;
    refresh(&mut c, russian)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library() -> (tempfile::TempDir, Arc<Db>) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("k.db")).unwrap();
        db.get().unwrap().execute("INSERT INTO libraries(id, name, kind, created_at) VALUES(1, 'Films', 'movies', 0)", []).unwrap();
        (dir, db)
    }

    fn film(c: &Connection, id: i64, title: &str, year: i64, studio: &str, director: &str) {
        c.execute(
            "INSERT INTO items(id, library_id, kind, path, title, sort_title, search, year, studio, added_at, updated_at)
             VALUES(?1, 1, 'movie', ?2, ?2, ?3, ?3, ?4, ?5, 0, 0)",
            params![id, title, title.to_lowercase(), year, studio],
        )
        .unwrap();
        c.execute("INSERT OR IGNORE INTO companies(item_id, name) VALUES(?1, ?2)", params![id, studio]).unwrap();
        c.execute("INSERT OR IGNORE INTO people(name) VALUES(?1)", [director]).unwrap();
        c.execute(
            "INSERT INTO credits(item_id, person_id, role) SELECT ?1, id, 'director' FROM people WHERE name=?2",
            params![id, director],
        )
        .unwrap();
    }

    fn collections(c: &Connection) -> Vec<(String, String, i64)> {
        let mut stmt = c
            .prepare(
                "SELECT c.name, c.kind, (SELECT COUNT(*) FROM collection_items ci WHERE ci.collection_id=c.id) FROM collections c ORDER BY c.kind, c.name",
            )
            .unwrap();
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(Result::unwrap).collect()
    }

    #[test]
    fn studios_and_directors_make_collections_of_their_own() {
        let (_dir, db) = library();
        let mut c = db.get().unwrap();
        film(&c, 1, "Spirited Away", 2001, "Studio Ghibli", "Hayao Miyazaki");
        film(&c, 2, "Princess Mononoke", 1997, "Studio Ghibli", "Hayao Miyazaki");
        film(&c, 3, "Heat", 1995, "Warner Bros. Pictures", "Michael Mann");
        refresh(&mut c, false).unwrap();
        assert_eq!(collections(&c), vec![("Studio Ghibli".into(), "studio".into(), 2)]);

        // A third film by one director makes theirs; a studio nobody looks for as one makes none.
        film(&c, 4, "My Neighbor Totoro", 1988, "Studio Ghibli", "Hayao Miyazaki");
        film(&c, 5, "The Insider", 1999, "Touchstone Pictures", "Michael Mann");
        refresh(&mut c, false).unwrap();
        assert_eq!(collections(&c), vec![("Hayao Miyazaki".into(), "director".into(), 3), ("Studio Ghibli".into(), "studio".into(), 3)]);
        let order: Vec<i64> = {
            let mut stmt = c
                .prepare(
                    "SELECT item_id FROM collection_items ci JOIN collections co ON co.id=ci.collection_id WHERE co.kind='studio' ORDER BY ci.ord",
                )
                .unwrap();
            stmt.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
        };
        assert_eq!(order, vec![4, 2, 1], "oldest first");

        // Hidden films do not count; one deleted by its owner stays away.
        c.execute("UPDATE items SET hidden=1 WHERE id=4", []).unwrap();
        refresh(&mut c, false).unwrap();
        assert_eq!(collections(&c), vec![("Studio Ghibli".into(), "studio".into(), 2)]);
        let (id, kind, rule): (i64, String, Option<String>) = c
            .query_row("SELECT id, kind, rule FROM collections WHERE kind='studio'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
        dismiss(&c, &kind, rule.as_deref()).unwrap();
        c.execute("DELETE FROM collections WHERE id=?1", [id]).unwrap();
        refresh(&mut c, false).unwrap();
        assert!(collections(&c).is_empty());
    }

    #[test]
    fn a_kept_search_follows_the_library() {
        let (_dir, db) = library();
        let mut c = db.get().unwrap();
        film(&c, 1, "Spirited Away", 2001, "Studio Ghibli", "Hayao Miyazaki");
        film(&c, 2, "Heat", 1995, "Warner Bros. Pictures", "Michael Mann");
        let rule = Rule { q: "year:1990s".into(), kind: None, except: Vec::new() };
        c.execute("INSERT INTO collections(name, auto, created_at, kind, rule) VALUES('Nineties', 0, 0, 'custom', ?1)", [rule.to_json()])
            .unwrap();
        refresh(&mut c, false).unwrap();
        assert!(collections(&c).contains(&("Nineties".into(), "custom".into(), 1)));
        film(&c, 3, "Princess Mononoke", 1997, "Studio Ghibli", "Hayao Miyazaki");
        refresh(&mut c, false).unwrap();
        assert!(collections(&c).contains(&("Nineties".into(), "custom".into(), 2)));
    }
}
