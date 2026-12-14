//! Collections that keep themselves up to date. Four kinds:
//!
//! - **Studios**: the films of every studio that made two or more of the library's films (one of the two studios a
//!   film names first), and of the studios whose name stands for a body of work people look for as one (Studio
//!   Ghibli, Pixar, Soyuzmultfilm…), under the name people know them by.
//! - **Directors** and **actors**: the films of the best known of them, with the best rated films, who directed or
//!   starred in two or more of the library's films; twenty of each at most.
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
use std::collections::{HashMap, HashSet};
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

/// Films a studio needs in the library before it is a collection, and films a director or actor needs.
const STUDIO_FILMS: usize = 2;
const PERSON_FILMS: i64 = 2;
/// How many directors, and how many actors, get a collection of their own.
const TOP_PEOPLE: usize = 20;
/// An actor's film counts when they are among the first this many names of its cast.
const STARRING: i64 = 5;
/// What a film with no rating is taken to be rated, and how much the guess weighs against a person's real ratings.
const PRIOR_RATING: f64 = 6.5;
const PRIOR_WEIGHT: f64 = 2.0;

/// How a director or actor ranks: how well known they are, how well their films in the library are rated, and how
/// many of them there are.
pub fn rank(films: i64, rating_sum: f64, rated: i64, popularity: Option<f64>) -> f64 {
    let mean = (rating_sum + PRIOR_RATING * PRIOR_WEIGHT) / (rated as f64 + PRIOR_WEIGHT);
    let fame = (1.0 + popularity.unwrap_or(0.0).max(0.0)).ln().max(0.5);
    (mean - 5.0).max(0.2) * fame * (films as f64).sqrt()
}

/// Someone who gets a collection: the name it goes by, TMDB's id of them where a fetch told it, and the other ways
/// the library's credits spell their name.
struct Top {
    name: String,
    tmdb: Option<i64>,
    others: Vec<String>,
}

/// The directors or actors (`role`) who get a collection: two films or more in the library, the best ranked first, each
/// with TMDB's id where a fetch told it. One person is one collection whatever their credits call them: films fetched
/// in two languages credit "Hayao Miyazaki" and "Хаяо Миядзаки", and TMDB's id says they are one. With one language
/// chosen for titles (`language`, as Settings hold it), the collection goes by a name written the way that language
/// is written; with each title in its own language ("auto"), by the name most of their films give, in a tie the one
/// in Latin letters.
fn top_people(conn: &Connection, role: &str, language: &str) -> rusqlite::Result<Vec<Top>> {
    let billing = if role == "actor" { format!("AND cr.ord < {STARRING}") } else { String::new() };
    let mut stmt = conn.prepare(&format!(
        "SELECT pe.tmdb_id, pe.id, pe.name, i.id, i.rating, pe.popularity
         FROM credits cr JOIN people pe ON pe.id=cr.person_id JOIN items i ON i.id=cr.item_id
         WHERE cr.role=?1 {billing} AND i.kind='movie' AND i.hidden=0 AND {}",
        model::not_a_copy("i")
    ))?;
    #[derive(Default)]
    struct Person {
        /// Each name and the films that give it.
        names: Vec<(String, HashSet<i64>)>,
        films: HashMap<i64, Option<f64>>,
        popularity: Option<f64>,
    }
    // By TMDB's id, or, for someone no fetch named, by the row's own: negative, so the two never meet.
    let mut people: HashMap<i64, Person> = HashMap::new();
    let rows = stmt.query_map([role], |r| {
        Ok((
            r.get::<_, Option<i64>>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, i64>(3)?,
            r.get::<_, Option<f64>>(4)?,
            r.get::<_, Option<f64>>(5)?,
        ))
    })?;
    for row in rows {
        let (tmdb, row_id, name, film, rating, popularity) = row?;
        let person = people.entry(tmdb.unwrap_or(-row_id)).or_default();
        match person.names.iter_mut().find(|(n, _)| *n == name) {
            Some((_, films)) => {
                films.insert(film);
            }
            None => person.names.push((name, HashSet::from([film]))),
        }
        person.films.insert(film, rating);
        person.popularity = match (person.popularity, popularity) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };
    }
    let chosen = (language != crate::lang::AUTO).then_some(language);
    // Written the way the chosen language is written; with none chosen, in Latin letters.
    let in_script = |name: &str| crate::lang::written_like(chosen.unwrap_or(crate::lang::FALLBACK), name);
    let mut ranked: Vec<(f64, Top)> = Vec::new();
    for (key, person) in people {
        let films = person.films.len() as i64;
        if films < PERSON_FILMS {
            continue;
        }
        let rated: Vec<f64> = person.films.values().filter_map(|r| *r).collect();
        let score = rank(films, rated.iter().sum(), rated.len() as i64, person.popularity);
        let by_films = |a: &&(String, HashSet<i64>), b: &&(String, HashSet<i64>)| a.1.len().cmp(&b.1.len());
        let by_script = |a: &&(String, HashSet<i64>), b: &&(String, HashSet<i64>)| in_script(&a.0).cmp(&in_script(&b.0));
        let best = person.names.iter().max_by(|a, b| {
            let first =
                if chosen.is_some() { by_script(a, b).then_with(|| by_films(a, b)) } else { by_films(a, b).then_with(|| by_script(a, b)) };
            first.then_with(|| b.0.cmp(&a.0))
        });
        let Some(name) = best.map(|(name, _)| name.clone()) else { continue };
        let others = person.names.iter().map(|(n, _)| n.clone()).filter(|n| *n != name).collect();
        ranked.push((score, Top { name, tmdb: (key > 0).then_some(key), others }));
    }
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
    Ok(ranked.into_iter().take(TOP_PEOPLE).map(|(_, top)| top).collect())
}

/// The studios that made two or more of the library's films, as one of the two studios a film names first.
fn many_film_studios(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT co.name FROM companies co JOIN items i ON i.id=co.item_id
         WHERE co.ord < 2 AND i.kind='movie' AND i.hidden=0 AND {}
         GROUP BY co.name HAVING COUNT(DISTINCT i.id) >= ?1 ORDER BY co.name",
        model::not_a_copy("i")
    ))?;
    let rows = stmt.query_map([STUDIO_FILMS as i64], |r| r.get(0))?;
    rows.collect()
}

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

/// Called when a collection is deleted: a studio's, director's or actor's one is not made again.
pub fn dismiss(conn: &Connection, kind: &str, rule: Option<&str>) -> rusqlite::Result<()> {
    let Some(rule) = rule.and_then(Rule::parse) else { return Ok(()) };
    if !matches!(kind, "studio" | "director" | "actor") {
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
        // Still the server's own: it goes by the name wanted now (a studio's in the language chosen since).
        Some((id, true)) => {
            conn.execute("UPDATE OR IGNORE collections SET name=?1 WHERE id=?2 AND name<>?1", params![name, id])?;
        }
        _ => {}
    }
    Ok(())
}

/// A person's collection the server made under another spelling of their name takes the spelling wanted now, and
/// stays the collection it was: its place, what was left out of it, and what was fetched about them. Says whether
/// someone removed their collection under any spelling, which keeps it from being made again.
fn respell(conn: &Connection, kind: &str, field: Field, top: &Top, dismissed: &[String]) -> rusqlite::Result<bool> {
    let q = term(field, &top.name);
    let gone = dismissed.contains(&q) || top.others.iter().any(|other| dismissed.contains(&term(field, other)));
    let has = |q: &str| -> rusqlite::Result<Option<(i64, bool, Option<String>)>> {
        conn.query_row(
            "SELECT id, auto, rule FROM collections WHERE kind=?1 AND json_extract(rule, '$.q')=?2 ORDER BY auto, id LIMIT 1",
            params![kind, q],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
    };
    if has(&q)?.is_some() {
        return Ok(gone);
    }
    for other in &top.others {
        let Some((id, true, rule)) = has(&term(field, other))? else { continue };
        let mut rule =
            rule.as_deref().and_then(Rule::parse).unwrap_or(Rule { q: String::new(), kind: Some("movie".into()), except: Vec::new() });
        rule.q = q.clone();
        conn.execute("UPDATE OR IGNORE collections SET name=?1, rule=?2 WHERE id=?3", params![top.name, rule.to_json(), id])?;
        break;
    }
    Ok(gone)
}

/// Puts into a collection that keeps to a search what the search finds now, in order of year. A studio's, director's
/// or actor's also gets the library's films TMDB lists as theirs, whatever name their credits give.
pub fn refresh_one(conn: &Connection, id: i64) -> rusqlite::Result<()> {
    let rule: Option<String> = conn.query_row("SELECT rule FROM collections WHERE id=?1", [id], |r| r.get(0)).optional()?.flatten();
    conn.execute("DELETE FROM collection_items WHERE collection_id=?1 AND source='rule'", [id])?;
    let Some(rule) = rule.as_deref().and_then(Rule::parse) else { return Ok(()) };
    let mut ids = model::matching_ids(conn, &rule.query())?;
    let theirs: Vec<i64> = crate::subjects::owned_works(conn, id)?.into_iter().filter(|i| !ids.contains(i)).collect();
    if !theirs.is_empty() {
        ids.extend(theirs);
        ids = in_year_order(conn, &ids)?;
    }
    let mut add =
        conn.prepare_cached("INSERT OR IGNORE INTO collection_items(collection_id, item_id, source, ord) VALUES(?1, ?2, 'rule', ?3)")?;
    for (n, item) in ids.into_iter().filter(|i| !rule.except.contains(i)).enumerate() {
        add.execute(params![id, item, n as i64])?;
    }
    Ok(())
}

/// Titles in the order a collection that keeps to a search lists them: by year, those without one last.
fn in_year_order(conn: &Connection, ids: &[i64]) -> rusqlite::Result<Vec<i64>> {
    let list = serde_json::to_string(ids).unwrap_or_default();
    let mut stmt = conn.prepare(
        "SELECT i.id FROM items i WHERE i.id IN (SELECT value FROM json_each(?1))
         ORDER BY i.year IS NULL, i.year, i.sort_title, i.id",
    )?;
    let rows = stmt.query_map([list], |r| r.get(0))?;
    rows.collect()
}

/// Makes the studios', directors' and actors' collections the library calls for, drops those it no longer does, and
/// fills every collection that keeps to a search.
pub fn refresh(conn: &mut Connection, language: &str) -> rusqlite::Result<()> {
    let russian = language.starts_with("ru");
    let tx = conn.transaction()?;
    let dismissed = dismissed(&tx)?;
    // The searches of the collections made by themselves that are still wanted, of each kind.
    let mut wanted: Vec<(&str, String)> = Vec::new();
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
        if films >= STUDIO_FILMS {
            wanted.push(("studio", rule.q));
        }
    }
    // Every other studio with two films or more, under its own name: one of those above already has its films.
    let known = |name: &str| {
        let folded = crate::util::search_key(&[Some(name)]);
        STUDIOS.iter().any(|(_, _, word)| folded.contains(word))
    };
    for name in many_film_studios(&tx)?.into_iter().filter(|n| !known(n)) {
        let rule = Rule { q: term(Field::Studio, &name), kind: Some("movie".into()), except: Vec::new() };
        keep_auto(&tx, "studio", &name, &rule, true, &dismissed)?;
        wanted.push(("studio", rule.q));
    }

    let directors = top_people(&tx, "director", language)?;
    for top in &directors {
        let rule = Rule { q: term(Field::Director, &top.name), kind: Some("movie".into()), except: Vec::new() };
        if !respell(&tx, "director", Field::Director, top, &dismissed)? {
            keep_auto(&tx, "director", &top.name, &rule, true, &dismissed)?;
        }
        wanted.push(("director", rule.q));
    }
    // Someone who directs and stars keeps the collection of a director.
    let directs = |top: &Top| directors.iter().any(|d| d.name == top.name || (top.tmdb.is_some() && d.tmdb == top.tmdb));
    for top in top_people(&tx, "actor", language)?.iter().filter(|top| !directs(top)) {
        let rule = Rule { q: term(Field::Actor, &top.name), kind: Some("movie".into()), except: Vec::new() };
        if !respell(&tx, "actor", Field::Actor, top, &dismissed)? {
            keep_auto(&tx, "actor", &top.name, &rule, true, &dismissed)?;
        }
        wanted.push(("actor", rule.q));
    }
    // Those the library no longer calls for: a studio with one film left, a person who fell out of the twenty.
    let made: Vec<(i64, String, Option<String>)> = {
        let mut stmt = tx.prepare(
            "SELECT id, kind, json_extract(rule, '$.q') FROM collections WHERE kind IN ('studio', 'director', 'actor') AND auto=1",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for (id, kind, q) in made {
        if !wanted.iter().any(|(k, w)| *k == kind && Some(w) == q.as_ref()) {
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
    let language = crate::lang::stored(db);
    let mut c = db.get()?;
    refresh(&mut c, &language)?;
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
    fn one_person_under_two_spellings_is_one_collection_with_all_their_films() {
        let (_dir, db) = library();
        let mut c = db.get().unwrap();
        // Films fetched in two languages credit one director two ways; TMDB's id says it is one person.
        film(&c, 1, "Spirited Away", 2001, "Studio Ghibli", "Hayao Miyazaki");
        film(&c, 2, "Tonari no Totoro", 1988, "Tokuma Shoten", "Хаяо Миядзаки");
        c.execute("UPDATE people SET tmdb_id=608", []).unwrap();
        refresh(&mut c, "auto").unwrap();
        assert_eq!(
            collections(&c),
            vec![("Hayao Miyazaki".into(), "director".into(), 2)],
            "one collection, both films; each title in its own language and a tie: the name in Latin letters"
        );
        let id: i64 = c.query_row("SELECT id FROM collections", [], |r| r.get(0)).unwrap();
        c.execute("UPDATE collections SET rule=json_set(rule, '$.except', json_array(99)) WHERE id=?1", [id]).unwrap();
        // Russian is chosen for titles: the collection goes by his name as Russian writes it, and stays the one it was.
        refresh(&mut c, "ru-RU").unwrap();
        assert_eq!(collections(&c), vec![("Хаяо Миядзаки".into(), "director".into(), 2)]);
        let (same, rule): (i64, String) = c.query_row("SELECT id, rule FROM collections", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(same, id, "renamed, not made anew");
        assert!(rule.contains("Хаяо Миядзаки") && rule.contains("99"), "{rule}");
        // The language chosen decides, however many films give the other spelling…
        film(&c, 3, "Porco Rosso", 1992, "Nibariki", "Hayao Miyazaki");
        c.execute("UPDATE people SET tmdb_id=608", []).unwrap();
        refresh(&mut c, "ru-RU").unwrap();
        assert_eq!(collections(&c), vec![("Хаяо Миядзаки".into(), "director".into(), 3)]);
        refresh(&mut c, "en-US").unwrap();
        assert_eq!(collections(&c), vec![("Hayao Miyazaki".into(), "director".into(), 3)]);
        film(&c, 4, "Ponyo", 2008, "Toho", "Хаяо Миядзаки");
        film(&c, 5, "The Wind Rises", 2013, "Nippon Television", "Хаяо Миядзаки");
        c.execute("UPDATE people SET tmdb_id=608", []).unwrap();
        refresh(&mut c, "en-US").unwrap();
        assert_eq!(
            collections(&c),
            vec![("Hayao Miyazaki".into(), "director".into(), 5)],
            "English chosen: his name in English, though most films give the Russian one"
        );
        // …and with each title in its own language, the name most of the films give.
        refresh(&mut c, "auto").unwrap();
        assert_eq!(collections(&c), vec![("Хаяо Миядзаки".into(), "director".into(), 5)]);
        c.execute("DELETE FROM credits WHERE item_id IN (4, 5)", []).unwrap();
        refresh(&mut c, "auto").unwrap();
        assert_eq!(collections(&c), vec![("Hayao Miyazaki".into(), "director".into(), 3)]);
        assert_eq!(c.query_row("SELECT id FROM collections", [], |r| r.get::<_, i64>(0)).unwrap(), id);
        // Removed by its owner under one spelling, it is not made again under the other.
        dismiss(&c, "director", c.query_row("SELECT rule FROM collections", [], |r| r.get::<_, Option<String>>(0)).unwrap().as_deref())
            .unwrap();
        c.execute("DELETE FROM collections", []).unwrap();
        refresh(&mut c, "ru-RU").unwrap();
        assert_eq!(collections(&c), vec![]);
        set_dismissed(&c, &[]).unwrap();
        refresh(&mut c, "auto").unwrap();
        assert_eq!(collections(&c), vec![("Hayao Miyazaki".into(), "director".into(), 3)]);
        // Two people of one name without TMDB's word stay apart, as before.
        c.execute("UPDATE people SET tmdb_id=NULL", []).unwrap();
        refresh(&mut c, "auto").unwrap();
        assert_eq!(collections(&c), vec![("Hayao Miyazaki".into(), "director".into(), 2)]);
    }

    #[test]
    fn studios_and_directors_make_collections_of_their_own() {
        let (_dir, db) = library();
        let mut c = db.get().unwrap();
        film(&c, 1, "Spirited Away", 2001, "Studio Ghibli", "Hayao Miyazaki");
        film(&c, 2, "Princess Mononoke", 1997, "Studio Ghibli", "Hayao Miyazaki");
        film(&c, 3, "Heat", 1995, "Warner Bros. Pictures", "Michael Mann");
        refresh(&mut c, "auto").unwrap();
        assert_eq!(collections(&c), vec![("Hayao Miyazaki".into(), "director".into(), 2), ("Studio Ghibli".into(), "studio".into(), 2)]);

        // A second film by one director makes theirs; a studio with one film makes none.
        film(&c, 4, "My Neighbor Totoro", 1988, "Studio Ghibli", "Hayao Miyazaki");
        film(&c, 5, "The Insider", 1999, "Touchstone Pictures", "Michael Mann");
        refresh(&mut c, "auto").unwrap();
        assert_eq!(
            collections(&c),
            vec![
                ("Hayao Miyazaki".into(), "director".into(), 3),
                ("Michael Mann".into(), "director".into(), 2),
                ("Studio Ghibli".into(), "studio".into(), 3)
            ]
        );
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
        c.execute("UPDATE items SET hidden=1 WHERE id IN (4, 5)", []).unwrap();
        refresh(&mut c, "auto").unwrap();
        assert_eq!(collections(&c), vec![("Hayao Miyazaki".into(), "director".into(), 2), ("Studio Ghibli".into(), "studio".into(), 2)]);
        let (id, kind, rule): (i64, String, Option<String>) = c
            .query_row("SELECT id, kind, rule FROM collections WHERE kind='studio'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
        dismiss(&c, &kind, rule.as_deref()).unwrap();
        c.execute("DELETE FROM collections WHERE id=?1", [id]).unwrap();
        refresh(&mut c, "auto").unwrap();
        assert_eq!(collections(&c), vec![("Hayao Miyazaki".into(), "director".into(), 2)]);
    }

    #[test]
    fn a_collection_someone_made_stays_and_finds_their_films_by_tmdb_too() {
        let (_dir, db) = library();
        let mut c = db.get().unwrap();
        film(&c, 1, "Heat", 1995, "Forward Pass", "Michael Mann");
        // One for a director with one film in the library, one for an actor with none yet.
        let rule = |q: &str| Rule { q: q.into(), kind: Some("movie".into()), except: Vec::new() }.to_json();
        c.execute(
            "INSERT INTO collections(name, auto, created_at, kind, rule) VALUES('Michael Mann', 0, 0, 'director', ?1)",
            [rule(r#"director:"Michael Mann""#)],
        )
        .unwrap();
        c.execute(
            "INSERT INTO collections(name, auto, created_at, kind, rule, tmdb_id) VALUES('Keanu Reeves', 0, 0, 'actor', ?1, 6384)",
            [rule(r#"actor:"Keanu Reeves""#)],
        )
        .unwrap();
        refresh(&mut c, "auto").unwrap();
        assert_eq!(collections(&c), vec![("Keanu Reeves".into(), "actor".into(), 0), ("Michael Mann".into(), "director".into(), 1)]);

        // A film of his comes, its credits spelling his name in Russian: the name alone does not find it…
        film(&c, 2, "Матрица", 1999, "Village Roadshow Pictures", "Лана Вачовски");
        c.execute("UPDATE items SET tmdb_id=603 WHERE id=2", []).unwrap();
        c.execute("INSERT INTO people(name) VALUES('Киану Ривз')", []).unwrap();
        c.execute("INSERT INTO credits(item_id, person_id, role) SELECT 2, id, 'actor' FROM people WHERE name='Киану Ривз'", []).unwrap();
        refresh(&mut c, "auto").unwrap();
        assert_eq!(collections(&c)[0], ("Keanu Reeves".into(), "actor".into(), 0));
        // …TMDB's list of his films does, once it is fetched.
        c.execute(
            "INSERT INTO subjects(kind, tmdb_id, lang, name, works, fetched_at) VALUES('person', 6384, 'en-US', 'Keanu Reeves', ?1, 0)",
            [r#"[{"tmdb": 603, "title": "The Matrix", "votes": 9000}, {"tmdb": 245891, "title": "John Wick", "votes": 8000}]"#],
        )
        .unwrap();
        refresh(&mut c, "auto").unwrap();
        assert_eq!(collections(&c)[0], ("Keanu Reeves".into(), "actor".into(), 1));
        film(&c, 3, "John Wick", 2014, "Thunder Road", "Chad Stahelski");
        c.execute("UPDATE items SET tmdb_id=245891 WHERE id=3", []).unwrap();
        refresh(&mut c, "auto").unwrap();
        let order: Vec<i64> = {
            let mut stmt = c
                .prepare(
                    "SELECT item_id FROM collection_items ci JOIN collections co ON co.id=ci.collection_id WHERE co.name='Keanu Reeves' ORDER BY ci.ord",
                )
                .unwrap();
            stmt.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
        };
        assert_eq!(order, vec![2, 3], "in the order they came out");
    }

    #[test]
    fn any_studio_with_two_films_and_the_best_known_actors_make_collections() {
        let (_dir, db) = library();
        let mut c = db.get().unwrap();
        let star = |c: &Connection, film: i64, name: &str, ord: i64| {
            c.execute("INSERT OR IGNORE INTO people(name) VALUES(?1)", [name]).unwrap();
            c.execute(
                "INSERT INTO credits(item_id, person_id, role, ord) SELECT ?1, id, 'actor', ?3 FROM people WHERE name=?2",
                params![film, name, ord],
            )
            .unwrap();
        };
        film(&c, 1, "Heat", 1995, "Warner Bros. Pictures", "Michael Mann");
        film(&c, 2, "The Departed", 2006, "Warner Bros. Pictures", "Martin Scorsese");
        film(&c, 3, "Taxi Driver", 1976, "Columbia Pictures", "Martin Scorsese");
        c.execute("UPDATE items SET rating=8.3", []).unwrap();
        star(&c, 1, "Robert De Niro", 0);
        star(&c, 2, "Robert De Niro", 9);
        star(&c, 1, "Al Pacino", 0);
        star(&c, 2, "Leonardo DiCaprio", 0);
        // Martin Scorsese plays in one of his own films, which counts for an actor's collection too.
        star(&c, 3, "Martin Scorsese", 1);
        star(&c, 2, "Martin Scorsese", 2);
        refresh(&mut c, "auto").unwrap();
        assert_eq!(
            collections(&c),
            vec![("Martin Scorsese".into(), "director".into(), 2), ("Warner Bros. Pictures".into(), "studio".into(), 2),],
            "De Niro was ninth on the cast of one of his two, which does not count; Scorsese keeps the collection of a director"
        );
        star(&c, 3, "Robert De Niro", 0);
        star(&c, 3, "Al Pacino", 1);
        c.execute("UPDATE people SET popularity=40 WHERE name='Al Pacino'", []).unwrap();
        refresh(&mut c, "auto").unwrap();
        let now = collections(&c);
        assert!(now.contains(&("Al Pacino".into(), "actor".into(), 2)), "{now:?}");
        assert!(now.contains(&("Robert De Niro".into(), "actor".into(), 3)), "starring in two now, and in the third besides: {now:?}");
    }

    #[test]
    fn the_best_known_with_the_best_rated_films_come_first() {
        let known = rank(3, 24.0, 3, Some(50.0));
        assert!(known > rank(3, 24.0, 3, Some(1.0)), "fame counts");
        assert!(known > rank(3, 15.0, 3, Some(50.0)), "ratings count");
        assert!(known > rank(2, 16.0, 2, Some(50.0)), "more films count");
        assert!(rank(2, 0.0, 0, None) > 0.0, "a person nobody rated still ranks");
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
        refresh(&mut c, "auto").unwrap();
        assert!(collections(&c).contains(&("Nineties".into(), "custom".into(), 1)));
        film(&c, 3, "Princess Mononoke", 1997, "Studio Ghibli", "Hayao Miyazaki");
        refresh(&mut c, "auto").unwrap();
        assert!(collections(&c).contains(&("Nineties".into(), "custom".into(), 2)));
    }
}
