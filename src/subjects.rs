//! Studios, directors and actors as the subjects of collections of their own. TMDB tells who they are (a studio's
//! story, a person's life), every film of theirs with how well it is rated, and gives their portraits and logos; the
//! page shows the library's films among the rest, the missing ones dimmed. What else a page gets comes from YouTube
//! through `yt-dlp`, as a title's extras do: a theme (the main theme of their best-known film), trailers of the films
//! the library lacks, and interviews and documentaries about them. All of it is fetched only when someone asks, or
//! when fetches are switched on for the whole library, and kept in the data folder: the pages work offline after.

use crate::api::AppState;
use crate::config::Config;
use crate::error::{AppError, Result};
use crate::model::ItemSummary;
use crate::smart::Rule;
use crate::tmdb::{Kind, Tmdb};
use crate::util::{now, path_str};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const COMPANY: &str = "company";
pub const PERSON: &str = "person";

/// What is fetched this long ago is fetched again when asked by a run; a page's videos are looked for again as rarely.
const STALE: i64 = 30 * 24 * 3600;
/// The most films of theirs a page lists: the most voted on, and every one the library has.
const MOST_WORKS: usize = 60;
/// Portraits and logos a page keeps.
const MOST_PHOTOS: usize = 8;
/// Films the library lacks that get their trailer.
const MOST_TRAILERS: usize = 6;

/// Where a studio's or person's pictures, theme and videos are kept.
pub fn folder(cfg: &Config, kind: &str, tmdb: i64) -> PathBuf {
    cfg.meta_dir().join("subjects").join(kind).join(tmdb.to_string())
}

/// The studio or person a collection is about.
#[derive(Debug, Clone, PartialEq)]
pub struct Subject {
    /// `company` or `person`.
    pub kind: &'static str,
    pub tmdb: i64,
    /// What the collection gathers: `studio`, `director` or `actor`.
    pub role: &'static str,
    pub name: String,
}

/// A film of theirs, as TMDB lists it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct Work {
    pub tmdb: i64,
    pub title: String,
    #[serde(default)]
    pub original_title: Option<String>,
    /// `YYYY-MM-DD`, when TMDB knows it.
    #[serde(default)]
    pub date: Option<String>,
    #[serde(default)]
    pub overview: Option<String>,
    #[serde(default)]
    pub rating: Option<f64>,
    #[serde(default)]
    pub votes: i64,
    /// The part an actor played.
    #[serde(default)]
    pub role: Option<String>,
    /// The poster's file in the subject's folder, kept for a film the library lacks.
    #[serde(default)]
    pub poster: Option<String>,
    /// TMDB's pictures of it, while it is being fetched.
    #[serde(skip)]
    pub poster_path: Option<String>,
    #[serde(skip)]
    pub backdrop_path: Option<String>,
}

/// What is kept about a subject in one language.
#[derive(Debug, Clone)]
pub struct Stored {
    pub lang: String,
    pub name: Option<String>,
    pub overview: Option<String>,
    pub facts: Value,
    pub works: Vec<Work>,
    pub image: Option<String>,
}

/// Text as searches compare it: lower case, "ё" as "е", no accents.
fn fold(text: &str) -> String {
    crate::util::search_key(&[Some(text)])
}

fn text(v: &Value) -> Option<String> {
    v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

/// The value of a collection's search, `director:"Hayao Miyazaki"` → `Hayao Miyazaki`.
pub(crate) fn field_value(q: &str) -> Option<String> {
    let (_, value) = q.split_once(':')?;
    let value = value.trim().trim_matches('"').trim();
    (!value.is_empty()).then(|| value.to_string())
}

fn like_escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}

/// The name or word a collection's search goes by: a studio's or person's name.
pub fn named(rule: Option<&str>, name: &str) -> String {
    rule.and_then(Rule::parse).and_then(|r| field_value(&r.q)).unwrap_or_else(|| name.to_string())
}

/// What a collection is, the name or word its search goes by, and TMDB's id of whom someone chose it for.
fn collection_of(conn: &Connection, collection: i64) -> rusqlite::Result<Option<(String, String, Option<i64>)>> {
    let row: Option<(String, String, Option<String>, Option<i64>)> = conn
        .query_row("SELECT kind, name, rule, tmdb_id FROM collections WHERE id=?1", [collection], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .optional()?;
    Ok(row.map(|(kind, name, rule, tmdb)| (kind, named(rule.as_deref(), &name), tmdb)))
}

/// The studio or person a collection is about, where TMDB's id for them is known: the one someone chose, else the
/// one the fetches of its films name.
pub fn of_collection(conn: &Connection, collection: i64) -> rusqlite::Result<Option<Subject>> {
    of_collection_among(conn, collection, None)
}

/// The people TMDB knows, by their names folded as searches fold them: the best known of several of one name, with
/// TMDB's id and the name as written. Read once for a list of collections, which otherwise folded every name there
/// is again for each person's collection.
pub type Known = HashMap<String, (i64, String)>;

pub fn known_people(conn: &Connection) -> rusqlite::Result<Known> {
    let mut stmt = conn.prepare("SELECT tmdb_id, name FROM people WHERE tmdb_id IS NOT NULL ORDER BY popularity DESC, id")?;
    let mut rows = stmt.query([])?;
    let mut known = Known::new();
    while let Some(r) = rows.next()? {
        let (tmdb, name): (i64, String) = (r.get(0)?, r.get(1)?);
        known.entry(fold(&name)).or_insert((tmdb, name));
    }
    Ok(known)
}

/// [`of_collection`], with the people looked up in `known` where it is given.
pub fn of_collection_among(conn: &Connection, collection: i64, known: Option<&Known>) -> rusqlite::Result<Option<Subject>> {
    let Some((kind, value, chosen)) = collection_of(conn, collection)? else { return Ok(None) };
    if let Some(tmdb) = chosen {
        let (what, role) = match kind.as_str() {
            "studio" => (COMPANY, "studio"),
            "director" => (PERSON, "director"),
            "actor" => (PERSON, "actor"),
            _ => return Ok(None),
        };
        let name = stored(conn, what, tmdb, None)?.and_then(|k| k.name).unwrap_or(value);
        return Ok(Some(Subject { kind: what, tmdb, role, name }));
    }
    match kind.as_str() {
        "studio" => conn
            .query_row(
                "SELECT co.tmdb_id, co.name FROM companies co JOIN collection_items ci ON ci.item_id=co.item_id
                 WHERE ci.collection_id=?1 AND co.tmdb_id IS NOT NULL AND kt_fold(co.name) LIKE ?2 ESCAPE '\\'
                 GROUP BY co.tmdb_id ORDER BY COUNT(*) DESC, MIN(co.ord), co.name LIMIT 1",
                params![collection, format!("%{}%", like_escape(&fold(&value)))],
                |r| Ok(Subject { kind: COMPANY, tmdb: r.get(0)?, role: "studio", name: r.get(1)? }),
            )
            .optional(),
        "director" | "actor" => {
            let role = if kind == "director" { "director" } else { "actor" };
            if let Some(known) = known {
                return Ok(known.get(&fold(&value)).map(|(tmdb, name)| Subject { kind: PERSON, tmdb: *tmdb, role, name: name.clone() }));
            }
            conn.query_row(
                "SELECT tmdb_id, name FROM people WHERE kt_fold(name)=kt_fold(?1) AND tmdb_id IS NOT NULL
                 ORDER BY popularity DESC, id LIMIT 1",
                [&value],
                |r| Ok(Subject { kind: PERSON, tmdb: r.get(0)?, role, name: r.get(1)? }),
            )
            .optional()
        }
        _ => Ok(None),
    }
}

/// Finds TMDB's id for the studio or person of a collection that no fetch named yet: a studio from the films of it
/// the library has, a person by name, the one in the right line of work.
fn resolve(app: &AppState, tmdb: &Tmdb, collection: i64) -> Result<Option<Subject>> {
    if let Some(found) = of_collection(&*app.db.get()?, collection)? {
        return Ok(Some(found));
    }
    let Some((kind, value, _)) = collection_of(&*app.db.get()?, collection)? else { return Ok(None) };
    match kind.as_str() {
        "studio" => {
            let films: Vec<(i64, i64)> = {
                let c = app.db.get()?;
                let mut stmt = c.prepare(
                    "SELECT i.id, i.tmdb_id FROM collection_items ci JOIN items i ON i.id=ci.item_id
                     WHERE ci.collection_id=?1 AND i.kind='movie' AND i.tmdb_id IS NOT NULL ORDER BY i.id LIMIT 3",
                )?;
                let rows = stmt.query_map([collection], |r| Ok((r.get(0)?, r.get(1)?)))?;
                rows.collect::<rusqlite::Result<_>>()?
            };
            for (item, film) in films {
                let d = tmdb.movie(film)?;
                let c = app.db.get()?;
                for co in d["production_companies"].as_array().into_iter().flatten() {
                    if let (Some(id), Some(name)) = (co["id"].as_i64(), text(&co["name"])) {
                        c.execute("UPDATE companies SET tmdb_id=?1 WHERE item_id=?2 AND name=?3", params![id, item, name])?;
                    }
                }
            }
        }
        "director" | "actor" => {
            let department = if kind == "director" { "Directing" } else { "Acting" };
            let wanted = fold(&value);
            let found = tmdb.search_person(&value)?;
            let same: Vec<&Value> = found.iter().filter(|p| p["name"].as_str().map(fold).as_deref() == Some(&wanted)).collect();
            let best = same
                .iter()
                .find(|p| p["known_for_department"].as_str() == Some(department))
                .or_else(|| same.first())
                .and_then(|p| Some((p["id"].as_i64()?, p["popularity"].as_f64())));
            if let Some((id, popularity)) = best {
                app.db.get()?.execute(
                    "UPDATE people SET tmdb_id=?1, popularity=COALESCE(?2, popularity) WHERE kt_fold(name)=kt_fold(?3)",
                    params![id, popularity, value],
                )?;
            }
        }
        _ => {}
    }
    Ok(of_collection(&*app.db.get()?, collection)?)
}

/// What is kept about a subject: in the language asked for where it was fetched in it, else as it was fetched last.
pub fn stored(conn: &Connection, kind: &str, tmdb: i64, lang: Option<&str>) -> rusqlite::Result<Option<Stored>> {
    conn.query_row(
        "SELECT lang, name, overview, facts, works, image FROM subjects WHERE kind=?1 AND tmdb_id=?2
         ORDER BY (lang IS ?3) DESC, fetched_at DESC LIMIT 1",
        params![kind, tmdb, lang],
        |r| {
            Ok(Stored {
                lang: r.get(0)?,
                name: r.get(1)?,
                overview: r.get(2)?,
                facts: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or(Value::Null),
                works: serde_json::from_str(&r.get::<_, String>(4)?).unwrap_or_default(),
                image: r.get(5)?,
            })
        },
    )
    .optional()
}

/// The films of a TMDB list (a person's credits, a studio's films), each once.
pub fn works_of(list: &[Value], role_key: Option<&str>) -> Vec<Work> {
    let mut out: Vec<Work> = Vec::new();
    for w in list {
        let Some(tmdb) = w["id"].as_i64() else { continue };
        let Some(title) = text(&w["title"]).or_else(|| text(&w["original_title"])) else { continue };
        if out.iter().any(|o| o.tmdb == tmdb) {
            continue;
        }
        out.push(Work {
            tmdb,
            title,
            original_title: text(&w["original_title"]),
            date: text(&w["release_date"]),
            overview: text(&w["overview"]),
            rating: w["vote_average"].as_f64().filter(|r| *r > 0.0),
            votes: w["vote_count"].as_i64().unwrap_or(0),
            role: role_key.and_then(|k| text(&w[k])),
            poster: None,
            poster_path: text(&w["poster_path"]),
            backdrop_path: text(&w["backdrop_path"]),
        });
    }
    out
}

/// The films a page lists: the most voted on and every one the library has, in the order they came out (those
/// without a date last).
pub fn keep_works(mut works: Vec<Work>, owned: &HashSet<i64>) -> Vec<Work> {
    works.sort_by(|a, b| b.votes.cmp(&a.votes).then(a.tmdb.cmp(&b.tmdb)));
    let mut kept: Vec<Work> = Vec::new();
    for (n, w) in works.into_iter().enumerate() {
        if n < MOST_WORKS || owned.contains(&w.tmdb) {
            kept.push(w);
        }
    }
    kept.sort_by(|a, b| (a.date.is_none(), &a.date, &a.title).cmp(&(b.date.is_none(), &b.date, &b.title)));
    kept
}

/// The library's films that are a collection's studio's or person's whatever name their credits give: a person's
/// credited to them under TMDB's id for them (films fetched in two languages spell a name two ways), and, where they
/// were fetched, those TMDB lists as theirs (made, directed, played in).
pub fn owned_works(conn: &Connection, collection: i64) -> rusqlite::Result<Vec<i64>> {
    let Some(subject) = of_collection(conn, collection)? else { return Ok(Vec::new()) };
    let mut out: Vec<i64> = Vec::new();
    if subject.kind == PERSON {
        let role = if subject.role == "director" { "director" } else { "actor" };
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT DISTINCT i.id FROM credits cr JOIN people pe ON pe.id=cr.person_id JOIN items i ON i.id=cr.item_id
             WHERE pe.tmdb_id=?1 AND cr.role=?2 AND i.kind='movie' AND {}",
            crate::model::not_a_copy("i")
        ))?;
        for id in stmt.query_map(params![subject.tmdb, role], |r| r.get::<_, i64>(0))? {
            out.push(id?);
        }
    }
    if let Some(kept) = stored(conn, subject.kind, subject.tmdb, None)? {
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT i.id FROM items i WHERE i.kind='movie' AND i.tmdb_id=?1 AND {}",
            crate::model::not_a_copy("i")
        ))?;
        for w in &kept.works {
            for id in stmt.query_map([w.tmdb], |r| r.get::<_, i64>(0))? {
                out.push(id?);
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    Ok(out)
}

/// The posters of a collection's studio's or person's best-known films the library lacks, `room` of them at most: they
/// fill the strip of its card where the library has fewer of its own. `owned`: TMDB's ids of the library's films.
pub fn missing_posters(kept: &Stored, collection: i64, owned: &HashSet<i64>, room: usize) -> Vec<String> {
    let mut works: Vec<&Work> = kept.works.iter().filter(|w| w.poster.is_some() && !owned.contains(&w.tmdb)).collect();
    works.sort_by(|a, b| b.votes.cmp(&a.votes).then(a.tmdb.cmp(&b.tmdb)));
    works.into_iter().take(room).map(|w| format!("/api/v1/collections/{collection}/art/part-{}", w.tmdb)).collect()
}

/// Subjects being fetched right now: two runs at once fetch one only once.
static BUSY: Mutex<Option<HashSet<(String, i64)>>> = Mutex::new(None);

/// Fetches what TMDB tells about a collection's studio or person in a language, with their pictures and the posters
/// of the films the library lacks; unless `force`, not again within a month. `Ok(None)`: TMDB does not know who it
/// is (no film of theirs fetched yet, or no such person).
pub fn fetch(app: &AppState, collection: i64, lang: &str, force: bool) -> Result<Option<Subject>> {
    let tmdb = Tmdb::from_settings(&app.cfg, &app.db)?.in_language(lang);
    let Some(subject) = resolve(app, &tmdb, collection)? else { return Ok(None) };
    let fetched_at: Option<i64> = app
        .db
        .get()?
        .query_row(
            "SELECT fetched_at FROM subjects WHERE kind=?1 AND tmdb_id=?2 AND lang=?3",
            params![subject.kind, subject.tmdb, lang],
            |r| r.get(0),
        )
        .optional()?;
    if !force && fetched_at.is_some_and(|at| now() - at < STALE) {
        return Ok(Some(subject));
    }
    let key = (subject.kind.to_string(), subject.tmdb);
    if !BUSY.lock().unwrap().get_or_insert_with(HashSet::new).insert(key.clone()) {
        return Ok(Some(subject));
    }
    let result = fetch_now(app, &tmdb, &subject, lang);
    if let Some(busy) = BUSY.lock().unwrap().as_mut() {
        busy.remove(&key);
    }
    result.map(|()| Some(subject))
}

/// What a fetch learnt, before it is stored.
struct Learnt {
    name: Option<String>,
    overview: Option<String>,
    facts: Value,
    works: Vec<Work>,
    image: Option<String>,
    photos: Vec<String>,
    popularity: Option<f64>,
}

fn learn_person(tmdb: &Tmdb, subject: &Subject, lang: &str) -> Result<Learnt> {
    let d = tmdb.person(subject.tmdb)?;
    let mut overview = text(&d["biography"]);
    if overview.is_none() && !lang.starts_with("en") {
        // TMDB leaves empty what nobody wrote in the language asked for: the life in English is better than none.
        overview = tmdb.clone().in_language("en-US").person(subject.tmdb).ok().and_then(|en| text(&en["biography"]));
    }
    let works = if subject.role == "director" {
        let crew: Vec<Value> = d["movie_credits"]["crew"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|c| c["job"].as_str() == Some("Director"))
            .cloned()
            .collect();
        works_of(&crew, None)
    } else {
        works_of(d["movie_credits"]["cast"].as_array().map(Vec::as_slice).unwrap_or(&[]), Some("character"))
    };
    let every: Vec<String> = d["also_known_as"].as_array().into_iter().flatten().filter_map(text).collect();
    // Videos in Russian name them in Russian letters: the name TMDB knows them by in those, where it has one.
    let local = if cyrillic_language(lang) { every.iter().find(|n| cyrillic(n)).cloned() } else { None };
    let also: Vec<String> = every.into_iter().take(3).collect();
    let mut photos: Vec<(f64, String)> = d["images"]["profiles"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| Some((p["vote_average"].as_f64().unwrap_or(0.0), text(&p["file_path"])?)))
        .collect();
    photos.sort_by(|a, b| b.0.total_cmp(&a.0));
    let image = text(&d["profile_path"]);
    Ok(Learnt {
        name: text(&d["name"]),
        overview,
        facts: json!({
            "born": text(&d["birthday"]),
            "died": text(&d["deathday"]),
            "birthplace": text(&d["place_of_birth"]),
            "known_for": text(&d["known_for_department"]),
            "also_known_as": also,
            "local_name": local,
            "homepage": text(&d["homepage"]),
        }),
        works,
        photos: photos.into_iter().map(|(_, p)| p).filter(|p| Some(p) != image.as_ref()).take(MOST_PHOTOS).collect(),
        image,
        popularity: d["popularity"].as_f64(),
    })
}

fn learn_company(tmdb: &Tmdb, subject: &Subject) -> Result<Learnt> {
    let d = tmdb.company(subject.tmdb)?;
    let mut films: Vec<Value> = Vec::new();
    for page in 1..=3 {
        let answer = tmdb.company_films(subject.tmdb, page)?;
        let list = answer["results"].as_array().cloned().unwrap_or_default();
        let last = answer["total_pages"].as_u64().unwrap_or(1) <= u64::from(page) || list.is_empty();
        films.extend(list);
        if last {
            break;
        }
    }
    let image = text(&d["logo_path"]).filter(|p| !p.ends_with(".svg"));
    let logos: Vec<String> = tmdb
        .company_images(subject.tmdb)
        .ok()
        .and_then(|i| i["logos"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|l| text(&l["file_path"]))
        .filter(|p| !p.ends_with(".svg") && Some(p) != image.as_ref())
        .take(4)
        .collect();
    Ok(Learnt {
        name: text(&d["name"]),
        overview: text(&d["description"]),
        facts: json!({
            "headquarters": text(&d["headquarters"]),
            "country": text(&d["origin_country"]),
            "homepage": text(&d["homepage"]),
            "parent": text(&d["parent_company"]["name"]),
        }),
        works: works_of(&films, None),
        image,
        photos: logos,
        popularity: None,
    })
}

fn fetch_now(app: &AppState, tmdb: &Tmdb, subject: &Subject, lang: &str) -> Result<()> {
    let mut learnt = if subject.kind == PERSON { learn_person(tmdb, subject, lang)? } else { learn_company(tmdb, subject)? };
    let owned: HashSet<i64> = {
        let c = app.db.get()?;
        let mut stmt = c.prepare("SELECT tmdb_id FROM items WHERE kind='movie' AND tmdb_id IS NOT NULL")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let works = keep_works(std::mem::take(&mut learnt.works), &owned);
    let dir = folder(&app.cfg, subject.kind, subject.tmdb);
    std::fs::create_dir_all(&dir)?;
    // Pictures first: the network is slow, and nothing is kept until all of it is here.
    let save = |from: &str, size: &str, name: &str, again: bool| -> Option<PathBuf> {
        let dest = dir.join(name);
        if dest.exists() && !again {
            return Some(dest);
        }
        let bytes = tmdb.image(from, size).ok()?;
        std::fs::write(&dest, bytes).ok()?;
        Some(dest)
    };
    let ext = |p: &str| if p.to_ascii_lowercase().ends_with(".png") { "png" } else { "jpg" };
    let main = if subject.kind == PERSON { "portrait" } else { "logo" };
    let image = learnt.image.as_deref().and_then(|p| save(p, "w500", &format!("{main}.{}", ext(p)), true)).map(|p| path_str(&p));
    let photo_kind = if subject.kind == PERSON { "photo" } else { "logo" };
    let photos: Vec<(String, PathBuf)> = learnt
        .photos
        .iter()
        .enumerate()
        .filter_map(|(n, p)| save(p, "w500", &format!("{photo_kind}-{n}.{}", ext(p)), true).map(|f| (p.clone(), f)))
        .collect();
    // The wallpaper: a still of their best-known film, the library's own where it has one.
    let wallpaper = works
        .iter()
        .filter(|w| w.backdrop_path.is_some())
        .max_by_key(|w| (owned.contains(&w.tmdb), w.votes))
        .and_then(|w| Some((w.backdrop_path.clone()?, w.tmdb)))
        .and_then(|(p, film)| save(&p, "w1280", "wallpaper.jpg", true).map(|f| (p, f, film)));
    let mut works = works;
    for w in works.iter_mut().filter(|w| !owned.contains(&w.tmdb)) {
        let name = format!("part-{}.jpg", w.tmdb);
        w.poster = w.poster_path.as_deref().and_then(|p| save(p, "w342", &name, false)).map(|_| name);
    }

    let mut c = app.db.get()?;
    let tx = c.transaction()?;
    tx.execute(
        "INSERT INTO subjects(kind, tmdb_id, lang, name, overview, facts, works, image, popularity, fetched_at)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT(kind, tmdb_id, lang) DO UPDATE SET name=excluded.name, overview=excluded.overview, facts=excluded.facts,
           works=excluded.works, image=COALESCE(excluded.image, subjects.image), popularity=excluded.popularity,
           fetched_at=excluded.fetched_at",
        params![
            subject.kind,
            subject.tmdb,
            lang,
            learnt.name,
            learnt.overview,
            learnt.facts.to_string(),
            serde_json::to_string(&works).unwrap_or_default(),
            image,
            learnt.popularity,
            now()
        ],
    )?;
    if let Some(p) = learnt.popularity {
        tx.execute("UPDATE people SET popularity=?1 WHERE tmdb_id=?2", params![p, subject.tmdb])?;
    }
    // Pictures from TMDB are replaced by those of this fetch; videos and the theme stay.
    tx.execute(
        "DELETE FROM subject_media WHERE kind=?1 AND tmdb_id=?2 AND what IN ('photo', 'logo', 'wallpaper')",
        params![subject.kind, subject.tmdb],
    )?;
    let mut add = tx.prepare(
        "INSERT OR REPLACE INTO subject_media(kind, tmdb_id, what, label, path, origin, film, ord, added_at)
         VALUES(?1, ?2, ?3, NULL, ?4, ?5, ?6, ?7, ?8)",
    )?;
    for (n, (from, file)) in photos.iter().enumerate() {
        add.execute(params![subject.kind, subject.tmdb, photo_kind, path_str(file), from, None::<i64>, n as i64, now()])?;
    }
    if let Some((from, file, film)) = &wallpaper {
        add.execute(params![subject.kind, subject.tmdb, "wallpaper", path_str(file), from, film, 0, now()])?;
    }
    drop(add);
    tx.commit()?;
    Ok(())
}

/// What a studio's or person's collection page shows besides its titles.
pub struct Page {
    pub subject: Value,
    pub parts: Vec<Value>,
    pub photos: Vec<Value>,
    pub extras: Vec<Value>,
    pub theme: Option<Value>,
    pub wallpaper: Option<String>,
    pub portrait: Option<String>,
    pub kind: &'static str,
    pub tmdb: i64,
}

/// The page of a collection's studio or person, once they are fetched: who they are, every film of theirs (the
/// library's own where it has them), their pictures and videos, theme and wallpaper.
pub fn page(conn: &Connection, collection: i64, lang: Option<&str>, items: &[ItemSummary]) -> Result<Option<Page>> {
    let Some(subject) = of_collection(conn, collection)? else { return Ok(None) };
    let Some(kept) = stored(conn, subject.kind, subject.tmdb, lang)? else { return Ok(None) };
    let url = |name: &str| format!("/api/v1/collections/{collection}/art/{name}");
    let media_url = |id: i64| format!("/api/v1/collections/{collection}/media/{id}");
    let today = crate::util::today();
    let mut owned_by_tmdb = conn.prepare_cached(&format!(
        "SELECT i.id FROM items i WHERE i.kind='movie' AND i.tmdb_id=?1 AND i.hidden=0 AND {} ORDER BY i.id LIMIT 1",
        crate::model::not_a_copy("i")
    ))?;
    let mut parts = Vec::new();
    for w in &kept.works {
        let owned: Option<i64> = owned_by_tmdb.query_row([w.tmdb], |r| r.get(0)).optional()?;
        let item = match owned {
            Some(own) => match items.iter().find(|i| i.id == own) {
                Some(i) => Some(i.clone()),
                None => crate::model::get_summary(conn, own)?,
            },
            None => None,
        };
        let upcoming = item.is_none() && w.date.as_deref().is_none_or(|d| d > today.as_str());
        parts.push(json!({
            "tmdb": w.tmdb,
            "title": item.as_ref().map(|i| i.title.clone()).unwrap_or_else(|| w.title.clone()),
            "year": w.date.as_deref().and_then(|d| d.get(..4)).and_then(|y| y.parse::<i32>().ok()),
            "date": w.date,
            "overview": item.as_ref().and_then(|i| i.overview.clone()).or_else(|| w.overview.clone()),
            "rating": w.rating,
            "votes": w.votes,
            "role": w.role,
            "poster": match &item {
                Some(i) => i.images.poster.clone(),
                None => w.poster.as_ref().map(|_| url(&format!("part-{}", w.tmdb))),
            },
            "upcoming": upcoming,
            "item": item,
        }));
    }
    struct Media {
        id: i64,
        what: String,
        label: Option<String>,
        film: Option<i64>,
        duration: Option<f64>,
        path: String,
    }
    let media: Vec<Media> = {
        let mut stmt = conn.prepare(
            "SELECT id, what, label, film, duration, path FROM subject_media WHERE kind=?1 AND tmdb_id=?2
             ORDER BY CASE what WHEN 'trailer' THEN 0 WHEN 'interview' THEN 1 WHEN 'documentary' THEN 2 ELSE 3 END, ord, id",
        )?;
        let rows = stmt.query_map(params![subject.kind, subject.tmdb], |r| {
            Ok(Media { id: r.get(0)?, what: r.get(1)?, label: r.get(2)?, film: r.get(3)?, duration: r.get(4)?, path: r.get(5)? })
        })?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let present = |m: &&Media| Path::new(&m.path).is_file();
    let photos: Vec<Value> = media
        .iter()
        .filter(|m| matches!(m.what.as_str(), "photo" | "logo"))
        .filter(present)
        .map(|m| json!({ "id": m.id, "kind": m.what, "url": media_url(m.id) }))
        .collect();
    // A trailer of a film the library has since got is the film's own business now.
    let mut have_film = conn.prepare_cached(&format!(
        "SELECT 1 FROM items i WHERE i.kind='movie' AND i.tmdb_id=?1 AND i.hidden=0 AND {} LIMIT 1",
        crate::model::not_a_copy("i")
    ))?;
    let mut owned_films: HashSet<i64> = HashSet::new();
    for film in media.iter().filter(|m| m.what == "trailer").filter_map(|m| m.film) {
        if have_film.exists([film])? {
            owned_films.insert(film);
        }
    }
    let extras: Vec<Value> = media
        .iter()
        .filter(|m| matches!(m.what.as_str(), "trailer" | "interview" | "documentary"))
        .filter(|m| !(m.what == "trailer" && m.film.is_some_and(|f| owned_films.contains(&f))))
        .filter(present)
        .map(|m| {
            let film = m.film.and_then(|f| kept.works.iter().find(|w| w.tmdb == f));
            json!({
                "id": m.id,
                "what": m.what,
                "label": m.label,
                "film": film.map(|w| json!({ "tmdb": w.tmdb, "title": w.title, "year": w.date.as_deref().and_then(|d| d.get(..4)) })),
                "duration": m.duration,
                "url": media_url(m.id),
                // A still of the video for its card, cut once and kept.
                "frame": format!("{}?frame", media_url(m.id)),
                "poster": film.and_then(|w| w.poster.as_ref().map(|_| url(&format!("part-{}", w.tmdb)))),
            })
        })
        .collect();
    let theme = media
        .iter()
        .filter(|m| m.what == "theme")
        .find(present)
        .map(|m| json!({ "url": media_url(m.id), "own": true, "format": crate::scan::names::ext_of(Path::new(&m.path)), "id": m.id }));
    let wallpaper = media.iter().filter(|m| m.what == "wallpaper").find(present).map(|m| media_url(m.id));
    let portrait = kept.image.as_ref().filter(|p| Path::new(p).is_file()).map(|_| url("image"));
    let subject_json = json!({
        "kind": subject.kind,
        "role": subject.role,
        "tmdb": subject.tmdb,
        "name": kept.name.clone().unwrap_or_else(|| subject.name.clone()),
        "overview": kept.overview,
        "facts": kept.facts,
        "image": portrait,
        "language": kept.lang,
    });
    Ok(Some(Page { subject: subject_json, parts, photos, extras, theme, wallpaper, portrait, kind: subject.kind, tmdb: subject.tmdb }))
}

/// A picture of a studio's or person's page: `image` (the portrait or logo), or a film's poster (`part-<TMDB id>`).
pub fn picture(cfg: &Config, conn: &Connection, collection: i64, which: &str) -> Result<PathBuf> {
    let subject = of_collection(conn, collection)?.ok_or_else(|| AppError::not_found("this collection has no pictures of its own"))?;
    let path = match which {
        "image" => stored(conn, subject.kind, subject.tmdb, None)?.and_then(|k| k.image).map(PathBuf::from),
        other => other
            .strip_prefix("part-")
            .and_then(|id| id.parse::<i64>().ok())
            .map(|id| folder(cfg, subject.kind, subject.tmdb).join(format!("part-{id}.jpg"))),
    };
    path.filter(|p| p.starts_with(cfg.meta_dir()) && p.is_file()).ok_or_else(|| AppError::not_found("no such picture of this collection"))
}

/// One of a page's pictures, videos or its theme, with what it is and how long it plays: only one of the
/// collection's own studio or person.
pub fn media_file(conn: &Connection, collection: i64, id: i64) -> Result<(PathBuf, String, Option<f64>)> {
    let subject = of_collection(conn, collection)?.ok_or_else(|| AppError::not_found("this collection has nothing of its own"))?;
    let (path, what, duration): (String, String, Option<f64>) = conn
        .query_row(
            "SELECT path, what, duration FROM subject_media WHERE id=?1 AND kind=?2 AND tmdb_id=?3",
            params![id, subject.kind, subject.tmdb],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .ok_or_else(|| AppError::not_found("no such picture or video of this collection"))?;
    Ok((PathBuf::from(path), what, duration))
}

/// Removes a video or the theme of a page someone does not want (an interview of somebody else, say). What it came
/// from is remembered, and not taken again.
pub fn remove_media(cfg: &Config, conn: &Connection, collection: i64, id: i64) -> Result<()> {
    let subject = of_collection(conn, collection)?.ok_or_else(|| AppError::not_found("this collection has nothing of its own"))?;
    let (path, what, origin): (String, String, Option<String>) = conn
        .query_row(
            "SELECT path, what, origin FROM subject_media WHERE id=?1 AND kind=?2 AND tmdb_id=?3",
            params![id, subject.kind, subject.tmdb],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .ok_or_else(|| AppError::not_found("no such picture or video of this collection"))?;
    conn.execute("DELETE FROM subject_media WHERE id=?1", [id])?;
    if Path::new(&path).starts_with(cfg.meta_dir()) {
        let _ = std::fs::remove_file(&path);
    }
    // A trailer is remembered by its YouTube key, anything found by a search as "youtube:<key>".
    if let Some(origin) = origin.filter(|o| !o.is_empty()) {
        let refused: Option<String> = conn
            .query_row(
                "SELECT refused FROM subject_looks WHERE kind=?1 AND tmdb_id=?2 AND what=?3",
                params![subject.kind, subject.tmdb, what],
                |r| r.get(0),
            )
            .optional()?;
        let mut list: Vec<String> = refused.and_then(|r| serde_json::from_str(&r).ok()).unwrap_or_default();
        if !list.contains(&origin) {
            list.push(origin);
        }
        conn.execute(
            "INSERT INTO subject_looks(kind, tmdb_id, what, checked_at, refused) VALUES(?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(kind, tmdb_id, what) DO UPDATE SET refused=excluded.refused",
            params![subject.kind, subject.tmdb, what, now(), serde_json::to_string(&list).unwrap_or_default()],
        )?;
    }
    Ok(())
}

/// When a page's theme, trailers or videos were last looked for, and the videos someone removed.
fn looked(conn: &Connection, subject: &Subject, what: &str) -> rusqlite::Result<(Option<i64>, Vec<String>)> {
    let row: Option<(i64, String)> = conn
        .query_row(
            "SELECT checked_at, refused FROM subject_looks WHERE kind=?1 AND tmdb_id=?2 AND what=?3",
            params![subject.kind, subject.tmdb, what],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(match row {
        Some((at, refused)) => (Some(at), serde_json::from_str(&refused).unwrap_or_default()),
        None => (None, Vec::new()),
    })
}

fn mark_looked(conn: &Connection, subject: &Subject, what: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO subject_looks(kind, tmdb_id, what, checked_at) VALUES(?1, ?2, ?3, ?4)
         ON CONFLICT(kind, tmdb_id, what) DO UPDATE SET checked_at=excluded.checked_at",
        params![subject.kind, subject.tmdb, what, now()],
    )?;
    Ok(())
}

/// Languages written in Cyrillic letters, whose videos name people in them.
fn cyrillic_language(lang: &str) -> bool {
    matches!(lang.split('-').next().unwrap_or(""), "ru" | "uk" | "be" | "bg" | "sr" | "mk" | "kk")
}

fn cyrillic(text: &str) -> bool {
    text.chars().any(|c| ('\u{400}'..='\u{4FF}').contains(&c))
}

/// Whether a name is written in Latin letters, the ones most of YouTube's titles are in.
fn latin(text: &str) -> bool {
    text.chars().filter(|c| c.is_alphabetic()).all(|c| c.is_ascii_alphabetic() || ('\u{C0}'..='\u{24F}').contains(&c))
}

/// The words of a text as searches compare them, without the punctuation.
fn words(text: &str) -> Vec<String> {
    fold(text).split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_string).collect()
}

/// Whether a title has a word, or a form of it: Russian names change their endings ("Тарковского").
fn has_word(title: &[String], word: &str) -> bool {
    let n = word.chars().count();
    if n >= 6 && cyrillic(word) {
        let stem: String = word.chars().take(n - 2).collect();
        return title.iter().any(|w| w.starts_with(&stem) && w.chars().count() <= n + 2);
    }
    title.iter().any(|w| w == word)
}

/// What a video's title has to say for it to be one of a kind: any one of these words, or a word they begin.
fn kind_words(what: &str) -> &'static [&'static str] {
    match what {
        "theme" => &["theme", "soundtrack", "ost", "score", "suite", "music", "тема", "саундтрек", "музык", "саундтрэк"],
        "interview" => &["interview", "conversation", "talks", "masterclass", "интервью", "беседа", "разговор"],
        "documentary" => &["documentar", "history", "story", "biography", "документальн", "истори", "биограф"],
        _ => &[],
    }
}

/// Words a title of a video worth keeping does not have: a trailer, a review, a reaction to one.
const NOT_WORDS: &[&str] = &["trailer", "teaser", "reaction", "review", "parody", "shorts", "трейлер", "тизер", "реакц", "обзор", "пароди"];

/// The names videos about a studio or person go by: TMDB's, and for a page in Russian their name in Russian letters
/// (TMDB's, or the collection's own name for a studio).
pub fn names_for(subject: &Subject, name: &str, kept: &Stored, collection_name: &str) -> (String, Option<String>) {
    let local = kept.facts["local_name"].as_str().map(str::to_string).or_else(|| {
        (subject.kind == COMPANY && cyrillic(collection_name) && fold(collection_name) != fold(name)).then(|| collection_name.to_string())
    });
    (name.to_string(), local)
}

/// What a search for videos about a studio or person asks YouTube, the kind of video, how many to take, and how long
/// one may be (seconds). A page in Russian asks in Russian first, by the Russian name where there is one.
pub fn video_searches(
    subject: &Subject,
    name: &str,
    local: Option<&str>,
    lang: &str,
) -> Vec<(&'static str, String, usize, std::ops::RangeInclusive<f64>)> {
    let russian = lang.starts_with("ru");
    let named = local.filter(|_| russian).unwrap_or(name);
    let mut out = Vec::new();
    if subject.kind == PERSON {
        if russian {
            out.push(("interview", format!("{named} интервью"), 1, 180.0..=2700.0));
        }
        out.push(("interview", format!("{name} interview"), 2, 180.0..=2700.0));
        if russian {
            out.push(("documentary", format!("{named} документальный фильм"), 1, 900.0..=9000.0));
        }
        out.push(("documentary", format!("{name} documentary"), 1, 900.0..=9000.0));
    } else {
        if russian {
            out.push(("documentary", format!("{named} история студии"), 1, 300.0..=7200.0));
        }
        out.push(("documentary", format!("{name} documentary"), 1, 300.0..=7200.0));
        out.push(("documentary", format!("history of {name}"), 1, 300.0..=7200.0));
    }
    out
}

/// The words a video's title has to have one of to be about them: a person's last name, a studio's first word that
/// is not common to studios; in each of the names they go by.
pub fn telling_words(subject: &Subject, names: &[&str]) -> Vec<String> {
    let common = [
        "the",
        "studio",
        "studios",
        "pictures",
        "films",
        "film",
        "entertainment",
        "productions",
        "animation",
        "company",
        "студия",
        "киностудия",
        "имени",
        "фильм",
        "кинокомпания",
    ];
    let mut out: Vec<String> = Vec::new();
    for name in names {
        let ws = words(name);
        let word = if subject.kind == PERSON {
            ws.last().cloned()
        } else {
            ws.iter().find(|w| !common.contains(&w.as_str()) && w.chars().count() > 1).cloned().or_else(|| ws.first().cloned())
        };
        if let Some(w) = word.filter(|w| !out.contains(w)) {
            out.push(w);
        }
    }
    out
}

/// The videos of a search worth taking: about them (`about`: one of these words; none to check), of the kind and
/// length asked for, not taken or refused before; the most watched first.
pub fn choose(
    found: &[crate::pull::Found],
    about: &[String],
    what: &str,
    lengths: &std::ops::RangeInclusive<f64>,
    skip: &[String],
    take: usize,
) -> Vec<crate::pull::Found> {
    let kind = kind_words(what);
    let mut fit: Vec<crate::pull::Found> = found
        .iter()
        .filter(|f| lengths.contains(&f.duration))
        .filter(|f| {
            let title = words(&f.title);
            (about.is_empty() || about.iter().any(|w| has_word(&title, w)))
                && (kind.is_empty() || kind.iter().any(|k| title.iter().any(|w| w.starts_with(k))))
                && !NOT_WORDS.iter().any(|k| title.iter().any(|w| w.starts_with(k)))
        })
        .filter(|f| !skip.contains(&format!("youtube:{}", f.id)))
        .cloned()
        .collect();
    fit.sort_by_key(|f| std::cmp::Reverse(f.views));
    fit.truncate(take);
    fit
}

/// The titles a film's theme is looked for by: its original one where that is in Latin letters (YouTube names most
/// soundtracks in English), then the one the page has.
fn theme_titles(w: &Work) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(original) = w.original_title.as_ref().filter(|o| latin(o)) {
        out.push(original.clone());
    }
    if !out.iter().any(|o| fold(o) == fold(&w.title)) {
        out.push(w.title.clone());
    }
    out
}

/// Looks for a page's theme (the main theme of their best-known film), trailers of their films the library lacks,
/// and interviews and documentaries about them, and queues what it finds. `kinds` as `fetch.media` names them:
/// `theme`, `trailer`, `extras`. Unless `asked`, nothing is looked for again within a month, and nothing while the
/// disk has less room than a fetch is to leave. Gives how many downloads were queued.
pub fn extras(app: &AppState, collection: i64, kinds: &[String], asked: bool) -> Result<usize> {
    if kinds.is_empty() {
        return Ok(0);
    }
    if !crate::autofetch::downloader_there(app) {
        return if asked { Err(AppError::unavailable("yt-dlp is not installed on the server, so no videos can be pulled")) } else { Ok(0) };
    }
    if !asked && crate::autofetch::disk_low(app, crate::pull::keep_free_gb(&app.db)).is_some() {
        return Ok(0);
    }
    let lang = language_for(app, collection)?;
    let (subject, kept, collection_name) = {
        let c = app.db.get()?;
        let Some(subject) = of_collection(&c, collection)? else { return Ok(0) };
        let Some(kept) = stored(&c, subject.kind, subject.tmdb, Some(&lang))? else { return Ok(0) };
        let collection_name: String =
            c.query_row("SELECT name FROM collections WHERE id=?1", [collection], |r| r.get(0)).unwrap_or_default();
        (subject, kept, collection_name)
    };
    let name = kept.name.clone().unwrap_or_else(|| subject.name.clone());
    let (name, local) = names_for(&subject, &name, &kept, &collection_name);
    let owned: HashSet<i64> = {
        let c = app.db.get()?;
        let mut stmt = c.prepare("SELECT tmdb_id FROM items WHERE kind='movie' AND tmdb_id IS NOT NULL AND hidden=0")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let due = |what: &str| -> Result<(bool, Vec<String>)> {
        let (at, refused) = looked(&*app.db.get()?, &subject, what)?;
        Ok((asked || at.is_none_or(|at| now() - at >= STALE), refused))
    };
    let have = |what: &str| -> Result<Vec<(Option<i64>, Option<String>)>> {
        let c = app.db.get()?;
        let mut stmt = c.prepare("SELECT film, origin FROM subject_media WHERE kind=?1 AND tmdb_id=?2 AND what=?3")?;
        let rows = stmt.query_map(params![subject.kind, subject.tmdb, what], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    };
    let auto = !asked;
    let mut queued = 0;
    let wants = |k: &str| kinds.iter().any(|x| x == k);

    if wants("theme") {
        let (go, refused) = due("theme")?;
        if go && have("theme")?.is_empty() {
            // The main theme of their best-known film: the library's own where it has one.
            let best = kept.works.iter().filter(|w| w.date.is_some()).max_by_key(|w| (owned.contains(&w.tmdb), w.votes));
            if let Some(best) = best {
                let year = best.date.as_deref().and_then(|d| d.get(..4)).unwrap_or("");
                for title in theme_titles(best) {
                    let found = crate::pull::search(&app.cfg, &format!("{title} {year} main theme"), 8)?;
                    // A search for a film's theme brings up other films' too: the title's longest word tells them apart.
                    let word = words(&title).into_iter().max_by_key(|w| w.chars().count()).unwrap_or_default();
                    let about: Vec<String> = if word.is_empty() { Vec::new() } else { vec![word] };
                    if let Some(f) = choose(&found, &about, "theme", &(45.0..=480.0), &refused, 1).into_iter().next() {
                        let label = format!("{} — {}", best.title, f.title);
                        let key = format!("youtube:{}", f.id);
                        if app
                            .pull
                            .enqueue_subject((subject.kind, subject.tmdb), &name, "theme", key, &label, Some(best.tmdb), auto)?
                            .is_some()
                        {
                            queued += 1;
                        }
                        break;
                    }
                }
            }
            mark_looked(&*app.db.get()?, &subject, "theme")?;
        }
    }

    if wants("trailer") {
        let (go, refused) = due("trailer")?;
        if go {
            let have: Vec<Option<i64>> = have("trailer")?.into_iter().map(|(f, _)| f).collect();
            let today = crate::util::today();
            let mut missing: Vec<&Work> = kept
                .works
                .iter()
                .filter(|w| !owned.contains(&w.tmdb) && !have.contains(&Some(w.tmdb)))
                .filter(|w| w.date.as_deref().is_some_and(|d| d <= today.as_str()))
                .collect();
            missing.sort_by_key(|w| std::cmp::Reverse(w.votes));
            if let Ok(tmdb) = Tmdb::from_settings(&app.cfg, &app.db) {
                let tmdb = tmdb.in_language(&lang);
                for w in missing.into_iter().take(MOST_TRAILERS) {
                    let Ok(answer) = tmdb.videos(Kind::Movie, w.tmdb) else { continue };
                    let refs = crate::pull::video_refs(&answer, &lang);
                    let fresh = |kind: &str| refs.iter().find(|r| r.kind == kind && !refused.contains(&r.key));
                    let trailer = fresh("Trailer").or_else(|| fresh("Teaser"));
                    if let Some(t) = trailer {
                        let year = w.date.as_deref().and_then(|d| d.get(..4)).map(|y| format!(" ({y})")).unwrap_or_default();
                        let label = format!("{}{year}", w.title);
                        if app
                            .pull
                            .enqueue_subject((subject.kind, subject.tmdb), &name, "trailer", t.key.clone(), &label, Some(w.tmdb), auto)?
                            .is_some()
                        {
                            queued += 1;
                        }
                    }
                }
            }
            mark_looked(&*app.db.get()?, &subject, "trailer")?;
        }
    }

    if wants("extras") {
        let mut named: Vec<&str> = vec![name.as_str()];
        named.extend(local.as_deref());
        let about = telling_words(&subject, &named);
        for what in ["interview", "documentary"] {
            let target = video_target(&subject, what);
            if target == 0 {
                continue;
            }
            let (go, refused) = due(what)?;
            if !go {
                continue;
            }
            let had: Vec<String> = have(what)?.into_iter().filter_map(|(_, o)| o).collect();
            let mut count = had.len();
            let mut skip = refused;
            skip.extend(had);
            for (_, query, take, lengths) in
                video_searches(&subject, &name, local.as_deref(), &lang).into_iter().filter(|(k, ..)| *k == what)
            {
                if count >= target {
                    break;
                }
                let found = match crate::pull::search(&app.cfg, &query, 10) {
                    Ok(f) => f,
                    Err(e) => {
                        tracing::warn!("could not search YouTube for \"{query}\": {}", e.message());
                        continue;
                    }
                };
                for f in choose(&found, &about, what, &lengths, &skip, take.min(target - count)) {
                    let key = format!("youtube:{}", f.id);
                    if app.pull.enqueue_subject((subject.kind, subject.tmdb), &name, what, key.clone(), &f.title, None, auto)?.is_some() {
                        queued += 1;
                        count += 1;
                    }
                    skip.push(key);
                }
            }
            mark_looked(&*app.db.get()?, &subject, what)?;
        }
    }
    Ok(queued)
}

/// How many videos of a kind a page gets: two interviews and a documentary about a person, two documentaries
/// about a studio.
pub fn video_target(subject: &Subject, what: &str) -> usize {
    match (subject.kind, what) {
        (PERSON, "interview") => 2,
        (PERSON, "documentary") => 1,
        (COMPANY, "documentary") => 2,
        _ => 0,
    }
}

/// The language a collection's page is fetched in: that of most of its titles, else what the library uses.
pub fn language_for(app: &AppState, collection: i64) -> Result<String> {
    let c = app.db.get()?;
    Ok(match crate::api::items::language_of(&c, collection)? {
        Some(l) => l,
        None => {
            let name: String = c.query_row("SELECT name FROM collections WHERE id=?1", [collection], |r| r.get(0)).unwrap_or_default();
            crate::lang::for_title(&crate::lang::stored(&app.db), "", &name).tag
        }
    })
}

/// The studios', directors' and actors' collections there are (those someone made by hand, and those the library has
/// two films or more of): first those whose studio or person no fetch has told about yet, so that a card still waiting
/// for its logo or face gets it soonest.
fn subject_collections(app: &AppState) -> Result<Vec<i64>> {
    let c = app.db.get()?;
    let mut stmt = c.prepare(
        "SELECT c.id FROM collections c WHERE c.kind IN ('studio', 'director', 'actor')
           AND (c.auto=0 OR (SELECT COUNT(*) FROM collection_items ci WHERE ci.collection_id=c.id) >= 2) ORDER BY c.auto, c.id",
    )?;
    let rows = stmt.query_map([], |r| r.get::<_, i64>(0))?;
    let ids = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut known = HashSet::new();
    for &id in &ids {
        if let Some(s) = of_collection(&c, id)? {
            if stored(&c, s.kind, s.tmdb, None)?.is_some() {
                known.insert(id);
            }
        }
    }
    let (mut first, rest): (Vec<i64>, Vec<i64>) = ids.into_iter().partition(|id| !known.contains(id));
    first.extend(rest);
    Ok(first)
}

/// Fetches what TMDB tells about the studios and people of the collections there are, with their logos and portraits,
/// where it was not fetched yet in the language of their films (or a month ago). One TMDB fails on is left for the
/// next run; three failures in a row (TMDB unreachable, the key refused) end it, and so does stopping the run it is
/// part of. Their videos are left to `catch_up_videos`, after the films' own.
pub fn catch_up(app: &AppState, stop: &std::sync::atomic::AtomicBool) {
    let wanted = match subject_collections(app) {
        Ok(ids) => ids,
        Err(e) => {
            tracing::warn!("could not list the collections of studios and people to fetch: {}", e.message());
            return;
        }
    };
    let mut failed_in_a_row = 0;
    for id in wanted {
        if stop.load(std::sync::atomic::Ordering::SeqCst) {
            break;
        }
        let lang = match language_for(app, id) {
            Ok(l) => l,
            Err(_) => continue,
        };
        match fetch(app, id, &lang, false) {
            Ok(_) => failed_in_a_row = 0,
            Err(e) => {
                tracing::warn!("could not fetch the studio or person of collection {id}: {}", e.message());
                failed_in_a_row += 1;
                if failed_in_a_row >= 3 {
                    break;
                }
            }
        }
    }
    // The films TMDB now says are theirs join their collections, whatever their credits say.
    app.smart.touch();
}

/// Looks for the videos of the studios' and people's collections that fetches are told to get (interviews,
/// documentaries, the themes of their films): after the films' own, which take long.
pub fn catch_up_videos(app: &AppState, stop: &std::sync::atomic::AtomicBool) {
    let kinds = crate::pull::media_setting(&app.db);
    if kinds.is_empty() {
        return;
    }
    let wanted = match subject_collections(app) {
        Ok(ids) => ids,
        Err(e) => {
            tracing::warn!("could not list the collections of studios and people to look for videos of: {}", e.message());
            return;
        }
    };
    for id in wanted {
        if stop.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        if let Err(e) = extras(app, id, &kinds, false) {
            tracing::warn!("could not look for the videos of collection {id}: {}", e.message());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pull::Found;

    #[test]
    fn a_persons_films_come_once_the_most_voted_and_the_librarys_own_kept_in_the_order_they_came_out() {
        let list = json!([
            { "id": 1, "title": "Old", "release_date": "1950-01-01", "vote_count": 10, "vote_average": 7.0, "character": "Him" },
            { "id": 2, "title": "", "original_title": "Deuxième", "release_date": "2001-05-01", "vote_count": 900, "vote_average": 8.1 },
            { "id": 2, "title": "Again", "vote_count": 900 },
            { "id": 3, "title": "Unrated", "release_date": "", "vote_count": 0, "vote_average": 0.0 },
            { "title": "No id" },
        ]);
        let works = works_of(list.as_array().unwrap(), Some("character"));
        assert_eq!(works.iter().map(|w| w.tmdb).collect::<Vec<_>>(), vec![1, 2, 3]);
        assert_eq!(works[0].role.as_deref(), Some("Him"));
        assert_eq!(works[1].title, "Deuxième");
        assert_eq!(works[2].rating, None);
        assert_eq!(works[2].date, None);
        let kept = keep_works(works, &HashSet::new());
        assert_eq!(kept.iter().map(|w| w.tmdb).collect::<Vec<_>>(), vec![1, 2, 3]);

        let many: Vec<Work> = (1..=80)
            .map(|n| Work {
                tmdb: n,
                title: format!("Film {n}"),
                votes: n,
                date: Some(format!("{}-01-01", 1900 + n)),
                ..Default::default()
            })
            .collect();
        let kept = keep_works(many, &HashSet::from([1]));
        assert_eq!(kept.len(), MOST_WORKS + 1, "the sixty most voted on, and the library's own");
        assert_eq!(kept[0].tmdb, 1);
        assert!(kept.windows(2).all(|w| w[0].date <= w[1].date));
    }

    #[test]
    fn a_collection_search_gives_back_its_name() {
        assert_eq!(field_value(r#"director:"Hayao Miyazaki""#).as_deref(), Some("Hayao Miyazaki"));
        assert_eq!(field_value("studio:ghibli").as_deref(), Some("ghibli"));
        assert_eq!(field_value("studio:").as_deref(), None);
    }

    #[test]
    fn videos_about_someone_are_chosen_by_name_kind_length_and_how_often_they_were_watched() {
        let person = Subject { kind: PERSON, tmdb: 1, role: "director", name: "Hayao Miyazaki".into() };
        assert_eq!(telling_words(&person, &["Hayao Miyazaki", "Хаяо Миядзаки"]), vec!["miyazaki", "миядзаки"]);
        let studio = Subject { kind: COMPANY, tmdb: 2, role: "studio", name: "Studio Ghibli".into() };
        assert_eq!(telling_words(&studio, &["Studio Ghibli", "Студия Гибли"]), vec!["ghibli", "гибли"]);
        assert_eq!(telling_words(&studio, &["The Walt Disney Company"]), vec!["walt"]);
        let found = |id: &str, title: &str, duration: f64, views: u64| Found {
            id: id.into(),
            title: title.into(),
            duration,
            views,
            channel: String::new(),
        };
        let list = vec![
            found("aaaaaaaaaaa", "Miyazaki interview 2013", 900.0, 10),
            found("bbbbbbbbbbb", "Hayao MIYAZAKI: a conversation on drawing", 1200.0, 500),
            found("ccccccccccc", "Some other director's interview", 900.0, 9000),
            found("ddddddddddd", "Miyazaki interview in four minutes", 60.0, 9000),
            found("eeeeeeeeeee", "Miyazaki interview, refused", 900.0, 99999),
            found("fffffffffff", "Miyazaki at the Oscars", 900.0, 99999),
            found("ggggggggggg", "Интервью Хаяо Миядзаки", 900.0, 300),
            found("hhhhhhhhhhh", "Miyazaki interview reaction", 900.0, 99999),
        ];
        let about = vec!["miyazaki".to_string(), "миядзаки".to_string()];
        let chosen = choose(&list, &about, "interview", &(180.0..=2700.0), &["youtube:eeeeeeeeeee".into()], 3);
        assert_eq!(chosen.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), vec!["bbbbbbbbbbb", "ggggggggggg", "aaaaaaaaaaa"]);
        // A Russian name changes its ending; the stem still finds it.
        let tarkovsky = vec![found("iiiiiiiiiii", "Документальный фильм о жизни Тарковского", 3600.0, 1)];
        assert_eq!(choose(&tarkovsky, &["тарковский".to_string()], "documentary", &(900.0..=9000.0), &[], 1).len(), 1);
        let theme = vec![
            found("jjjjjjjjjjj", "Heat (1995) Official Trailer", 150.0, 99999),
            found("kkkkkkkkkkk", "Heat 1995 - Main Theme (Elliot Goldenthal)", 200.0, 50),
            found("lllllllllll", "Heatwave music mix", 200.0, 500),
        ];
        assert_eq!(choose(&theme, &["heat".to_string()], "theme", &(45.0..=480.0), &[], 1)[0].id, "kkkkkkkkkkk");

        let searches = video_searches(&person, "Hayao Miyazaki", Some("Хаяо Миядзаки"), "ru-RU");
        assert_eq!(searches[0].1, "Хаяо Миядзаки интервью");
        assert!(searches.iter().any(|s| s.0 == "interview" && s.1 == "Hayao Miyazaki interview"));
        assert!(searches.iter().any(|s| s.0 == "documentary" && s.1 == "Hayao Miyazaki documentary"));
        assert_eq!(video_searches(&person, "Hayao Miyazaki", Some("Хаяо Миядзаки"), "en-US")[0].1, "Hayao Miyazaki interview");
    }

    #[test]
    fn a_theme_is_looked_for_by_the_title_youtube_knows() {
        let w = |title: &str, original: &str| Work { title: title.into(), original_title: Some(original.into()), ..Default::default() };
        assert_eq!(theme_titles(&w("Схватка", "Heat")), vec!["Heat", "Схватка"]);
        assert_eq!(theme_titles(&w("Принцесса Мононоке", "もののけ姫")), vec!["Принцесса Мононоке"]);
        assert_eq!(
            theme_titles(&w("Amélie", "Le Fabuleux Destin d'Amélie Poulain")),
            vec!["Le Fabuleux Destin d'Amélie Poulain", "Amélie"]
        );
        assert_eq!(theme_titles(&w("Heat", "Heat")), vec!["Heat"]);
    }
}
