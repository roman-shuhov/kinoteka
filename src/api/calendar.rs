//! The release calendar: how many films came out, or are still to come, in a stretch of time (TMDB's count, rough
//! for long stretches, and the library's own, exact), and which ones. TMDB is asked only while someone looks at the
//! calendar, never offline, and what it answers is kept a while.
//!
//! A film the library does not have can be looked at before it is pinned (`film`): what TMDB tells about it, and its
//! trailer, which the server starts pulling the moment the film is looked at (`pull::PullManager::look_at`).

use super::{blocking, AppState};
use crate::auth::Who;
use crate::error::{AppError, Result};
use crate::model;
use crate::tmdb::Tmdb;
use crate::util::now;
use axum::extract::{Path, Query, Request, State};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use rusqlite::{params, Connection};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Mutex;

/// What TMDB answered, by what was asked, with when it stops being good.
static KEPT: Mutex<Option<HashMap<String, (i64, Value)>>> = Mutex::new(None);

/// How many stretches one look may count: the decades of film history, the days of a month.
const MOST_RANGES: usize = 40;
/// TMDB is asked this many things at once.
const AT_ONCE: usize = 6;
/// How many of TMDB's films a list gives: two of its pages.
const FILM_PAGES: u32 = 2;
/// How many films a list of someone's, or of a title's, shows at most for a stretch.
const MOST_LISTED: usize = 40;
/// How many pages of TMDB's search a title's words look through: its hundred best matches.
const SEARCH_PAGES: u32 = 5;

/// What narrows the calendar down. Every field is optional and comes as text, as a query string has it.
#[derive(Deserialize, Default, Clone, Debug)]
pub struct Filters {
    /// A country's two-letter code: films by the day they came out in its cinemas. Without one (or `any`), by the day
    /// they first came out anywhere.
    #[serde(default)]
    country: Option<String>,
    /// TMDB's id of an actor: their films alone, by the day each first came out.
    #[serde(default)]
    actor: Option<String>,
    /// TMDB's id of a director: their films alone.
    #[serde(default)]
    director: Option<String>,
    /// Words of a title.
    #[serde(default)]
    q: Option<String>,
}

impl Filters {
    fn region(&self) -> Option<String> {
        let c = self.country.as_deref()?.trim();
        (c.len() == 2 && c.chars().all(|ch| ch.is_ascii_alphabetic())).then(|| c.to_ascii_uppercase())
    }

    fn person(text: &Option<String>) -> Option<i64> {
        text.as_deref()?.trim().parse().ok().filter(|id| *id > 0)
    }

    fn actor(&self) -> Option<i64> {
        Self::person(&self.actor)
    }

    fn director(&self) -> Option<i64> {
        Self::person(&self.director)
    }

    fn words(&self) -> Option<String> {
        self.q.as_deref().map(str::trim).filter(|q| !q.is_empty()).map(|q| q.chars().take(80).collect())
    }

    /// Whether the films are a list (someone's, or those a title's words find) rather than all TMDB knows. A list goes
    /// by the day each film first came out, wherever: a country is not asked of it.
    fn listed(&self) -> bool {
        self.actor().is_some() || self.director().is_some() || self.words().is_some()
    }

    /// The country whose dates the calendar goes by, where it goes by one.
    fn dates_of(&self) -> Option<String> {
        if self.listed() {
            None
        } else {
            self.region()
        }
    }

    /// The part of a kept answer's name these filters make.
    fn key(&self) -> String {
        if self.listed() {
            let words = self.words().map(|w| crate::util::search_key(&[Some(&w)])).unwrap_or_default();
            format!("list:{}:{}:{words}", self.actor().unwrap_or(0), self.director().unwrap_or(0))
        } else {
            format!("all:{}", self.region().unwrap_or_default())
        }
    }

    /// What the library's films are asked for beside the stretch: the actor's and the director's TMDB ids and a title's
    /// words as `LIKE` takes them (`NULL` where not asked), for `?3`, `?4` and `?5` of `own_condition`.
    fn own_args(&self) -> [rusqlite::types::Value; 3] {
        use rusqlite::types::Value as V;
        let id = |v: Option<i64>| v.map(V::Integer).unwrap_or(V::Null);
        let like = self.words().map(|w| V::Text(format!("%{}%", like_escape(&crate::util::search_key(&[Some(&w)]))))).unwrap_or(V::Null);
        [id(self.actor()), id(self.director()), like]
    }
}

fn like_escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}

fn kept(key: &str) -> Option<Value> {
    let mut guard = KEPT.lock().unwrap();
    let map = guard.get_or_insert_with(HashMap::new);
    match map.get(key) {
        Some((until, value)) if *until > now() => Some(value.clone()),
        Some(_) => {
            map.remove(key);
            None
        }
        None => None,
    }
}

/// Keeps an answer: a week for a stretch long past, a day for one near today or still to come.
fn keep(key: String, to: &str, value: Value) {
    let year_ago = crate::util::today_minus_days(365);
    let ttl = if to < year_ago.as_str() { 7 * 86_400 } else { 86_400 };
    let mut guard = KEPT.lock().unwrap();
    let map = guard.get_or_insert_with(HashMap::new);
    if map.len() > 5_000 {
        let at = now();
        map.retain(|_, (until, _)| *until > at);
    }
    map.insert(key, (now() + ttl, value));
}

/// A day as `YYYY-MM-DD`, or nothing.
fn day(text: &str) -> Option<String> {
    let t = text.trim();
    let ok = t.len() == 10
        && t.chars().enumerate().all(|(n, c)| if n == 4 || n == 7 { c == '-' } else { c.is_ascii_digit() })
        && (1..=12).contains(&t[5..7].parse::<u32>().unwrap_or(0))
        && (1..=31).contains(&t[8..10].parse::<u32>().unwrap_or(0));
    ok.then(|| t.to_string())
}

/// `2019-01-01..2019-01-31,2019-02-01..2019-02-28`: the stretches to count, each from a day to a day.
fn ranges(text: &str) -> Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    for part in text.split(',').filter(|p| !p.trim().is_empty()) {
        let (from, to) = part.split_once("..").ok_or_else(|| AppError::bad("a stretch is written from..to"))?;
        let (from, to) = (day(from), day(to));
        match (from, to) {
            (Some(from), Some(to)) if from <= to => out.push((from, to)),
            _ => return Err(AppError::bad("a stretch is two days, YYYY-MM-DD, the first not after the second")),
        }
    }
    if out.is_empty() || out.len() > MOST_RANGES {
        return Err(AppError::bad(format!("between one and {MOST_RANGES} stretches, please")));
    }
    Ok(out)
}

/// The library's films that came out in a stretch (`?1` to `?2`): by the day they came out, or, for a film without
/// one, by its year where the stretch holds the whole year. Where asked, only an actor's (`?3`, TMDB's id), a
/// director's (`?4`) and those whose title has the words (`?5`, as `LIKE` takes them).
fn own_condition() -> String {
    format!(
        "i.kind='movie' AND i.hidden=0 AND i.wanted=0 AND {} AND (i.release_date BETWEEN ?1 AND ?2
           OR (i.release_date IS NULL AND i.year IS NOT NULL AND printf('%04d-01-01', i.year) >= ?1 AND printf('%04d-12-31', i.year) <= ?2))
         AND (?3 IS NULL OR EXISTS (SELECT 1 FROM credits cr JOIN people pe ON pe.id=cr.person_id
                                   WHERE cr.item_id=i.id AND cr.role='actor' AND pe.tmdb_id=?3))
         AND (?4 IS NULL OR EXISTS (SELECT 1 FROM credits cr JOIN people pe ON pe.id=cr.person_id
                                   WHERE cr.item_id=i.id AND cr.role='director' AND pe.tmdb_id=?4))
         AND (?5 IS NULL OR kt_fold(i.title) LIKE ?5 ESCAPE '\\' OR kt_fold(COALESCE(i.original_title, '')) LIKE ?5 ESCAPE '\\')",
        model::not_a_copy("i")
    )
}

fn own_counts(conn: &Connection, ranges: &[(String, String)], f: &Filters) -> rusqlite::Result<Vec<i64>> {
    let mut stmt = conn.prepare(&format!("SELECT COUNT(*) FROM items i WHERE {}", own_condition()))?;
    let [actor, director, like] = f.own_args();
    ranges.iter().map(|(from, to)| stmt.query_row(params![from, to, actor, director, like], |r| r.get(0))).collect()
}

/// The language TMDB names films in for this library.
fn language(app: &AppState) -> String {
    crate::lang::for_title(&crate::lang::stored(&app.db), "", "").tag
}

/// TMDB's count of each stretch, asked a few at a time, or why it could not be asked. Someone's films, or a title's,
/// are counted from their list, exactly.
fn tmdb_counts(app: &AppState, ranges: &[(String, String)], f: &Filters) -> (Vec<Option<i64>>, Option<String>) {
    if f.listed() {
        return match listed_films(app, f, &language(app)) {
            Ok(list) => (ranges.iter().map(|(from, to)| Some(in_stretch(&list, from, to).count() as i64)).collect(), None),
            Err(e) => (vec![None; ranges.len()], Some(e.message())),
        };
    }
    let tmdb = match Tmdb::from_settings(&app.cfg, &app.db) {
        Ok(t) => t,
        Err(e) => return (vec![None; ranges.len()], Some(e.message())),
    };
    let region = f.region();
    let key = f.key();
    let mut out: Vec<Option<i64>> = vec![None; ranges.len()];
    let mut note = None;
    let wanted: Vec<usize> = (0..ranges.len())
        .filter(|&n| {
            let (from, to) = &ranges[n];
            match kept(&format!("count:{from}:{to}:{key}")) {
                Some(v) => {
                    out[n] = v.as_i64();
                    false
                }
                None => true,
            }
        })
        .collect();
    for batch in wanted.chunks(AT_ONCE) {
        let answers: Vec<(usize, Result<Value>)> = std::thread::scope(|scope| {
            let handles: Vec<_> = batch
                .iter()
                .map(|&n| {
                    let (tmdb, region) = (&tmdb, region.as_deref());
                    let (from, to) = &ranges[n];
                    scope.spawn(move || (n, tmdb.releases(from, to, region, 1)))
                })
                .collect();
            handles.into_iter().filter_map(|h| h.join().ok()).collect()
        });
        for (n, answer) in answers {
            match answer {
                Ok(v) => {
                    let total = v["total_results"].as_i64();
                    let (from, to) = &ranges[n];
                    if let Some(total) = total {
                        keep(format!("count:{from}:{to}:{key}"), to, json!(total));
                    }
                    out[n] = total;
                }
                Err(e) => note = Some(e.message()),
            }
        }
    }
    (out, note)
}

/// The films of a list: an actor's parts, a director's films (those of both, where both are asked), or, without
/// either, those TMDB's search finds for the words; with words beside a person, theirs whose title has them. Each once,
/// with the day it first came out. Kept a day.
fn listed_films(app: &AppState, f: &Filters, lang: &str) -> Result<Vec<Value>> {
    let key = format!("{}:{lang}", f.key());
    if let Some(v) = kept(&key) {
        return Ok(v.as_array().cloned().unwrap_or_default());
    }
    let tmdb = Tmdb::from_settings(&app.cfg, &app.db)?.in_language(lang);
    let mut lists: Vec<Vec<Value>> = Vec::new();
    if let Some(id) = f.actor() {
        let answer = tmdb.person_films(id)?;
        lists.push(answer["cast"].as_array().cloned().unwrap_or_default());
    }
    if let Some(id) = f.director() {
        let answer = tmdb.person_films(id)?;
        let crew = answer["crew"].as_array().cloned().unwrap_or_default();
        lists.push(crew.into_iter().filter(|c| c["job"].as_str() == Some("Director")).collect());
    }
    let words = f.words();
    let mut list: Vec<Value> = match lists.len() {
        0 => {
            let words = words.clone().unwrap_or_default();
            let mut found = Vec::new();
            for page in 1..=SEARCH_PAGES {
                let answer = tmdb.search_movies(&words, page)?;
                let results = answer["results"].as_array().cloned().unwrap_or_default();
                let last = results.is_empty() || answer["total_pages"].as_u64().unwrap_or(1) <= u64::from(page);
                found.extend(results);
                if last {
                    break;
                }
            }
            found
        }
        _ => {
            let mut lists = lists.into_iter();
            let first = lists.next().unwrap_or_default();
            let others: Vec<std::collections::HashSet<i64>> = lists.map(|l| l.iter().filter_map(|v| v["id"].as_i64()).collect()).collect();
            let mut kept_list: Vec<Value> =
                first.into_iter().filter(|v| v["id"].as_i64().is_some_and(|id| others.iter().all(|o| o.contains(&id)))).collect();
            if let Some(words) = &words {
                let folded = crate::util::search_key(&[Some(words)]);
                kept_list.retain(|v| {
                    [&v["title"], &v["original_title"]]
                        .iter()
                        .filter_map(|t| t.as_str())
                        .any(|t| crate::util::search_key(&[Some(t)]).contains(&folded))
                });
            }
            kept_list
        }
    };
    // One entry a film: an actor may have played two parts in it.
    let mut seen = std::collections::HashSet::new();
    list.retain(|v| v["id"].as_i64().is_some_and(|id| seen.insert(id)));
    keep(key, &crate::util::today(), json!(list));
    Ok(list)
}

/// The films of a list that first came out in a stretch.
fn in_stretch<'a>(list: &'a [Value], from: &'a str, to: &'a str) -> impl Iterator<Item = &'a Value> + 'a {
    list.iter().filter(move |v| v["release_date"].as_str().is_some_and(|d| d.len() == 10 && from <= d && d <= to))
}

#[derive(Deserialize)]
pub struct CountsQuery {
    ranges: String,
    #[serde(flatten)]
    filters: Filters,
}

/// How many films came out in each stretch asked: `tmdb`, TMDB's count (rough, and `null` where it could not be
/// asked), and `own`, the library's; narrowed down as `Filters` say. `country` is the country whose dates were gone
/// by, `null` where films go by the day they first came out anywhere.
pub async fn counts(State(app): State<AppState>, Query(q): Query<CountsQuery>) -> Result<Json<Value>> {
    let ranges = ranges(&q.ranges)?;
    let filters = q.filters;
    let own = blocking(|| -> Result<Vec<i64>> { Ok(own_counts(&*app.db.get()?, &ranges, &filters)?) })?;
    let (app2, asked, f) = (app.clone(), ranges.clone(), filters.clone());
    let (tmdb, note) = tokio::task::spawn_blocking(move || tmdb_counts(&app2, &asked, &f)).await?;
    let counts: Vec<Value> = ranges
        .iter()
        .zip(own.iter().zip(tmdb.iter()))
        .map(|((from, to), (own, tmdb))| json!({ "from": from, "to": to, "own": own, "tmdb": tmdb }))
        .collect();
    Ok(Json(json!({ "counts": counts, "tmdb_note": note, "country": filters.dates_of() })))
}

#[derive(Deserialize)]
pub struct FilmsQuery {
    from: String,
    to: String,
    #[serde(flatten)]
    filters: Filters,
}

/// The films of a stretch: the library's own (`own`, in the order they came out) and TMDB's best known
/// (`films`, each with the library's title where the library has it), with how many TMDB knows in all.
#[derive(Deserialize)]
pub struct PinFilm {
    tmdb: i64,
    /// As the calendar names it, and the day it came out there: for a title TMDB does not answer for at once.
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    date: Option<String>,
}

/// `POST /calendar/wanted`: pins a film of the calendar the library does not have, so that it opens like one of the
/// library's: TMDB's details, artwork and cast, and its trailers, extras and theme music fetched at once (see
/// `wanted`). Answers its title's `item`; a film the library has already is answered with that one (`created: false`).
pub async fn pin_film(State(app): State<AppState>, Extension(who): Extension<Who>, Json(b): Json<PinFilm>) -> Result<Json<Value>> {
    who.not_a_guest()?;
    let app2 = app.clone();
    let out = tokio::task::spawn_blocking(move || crate::wanted::pin(&app2, b.tmdb, b.title.as_deref().unwrap_or(""), b.date.as_deref()))
        .await??;
    // The collections that keep to a search, and the series TMDB puts it in, see it.
    app.smart.touch();
    Ok(Json(out))
}

/// `DELETE /calendar/wanted/{item}`: unpins it, with what was fetched for it.
pub async fn unpin_film(State(app): State<AppState>, Extension(who): Extension<Who>, Path(item): Path<i64>) -> Result<Json<Value>> {
    who.not_a_guest()?;
    blocking(|| crate::wanted::unpin(&app, item))?;
    app.smart.touch();
    Ok(Json(json!({ "ok": true })))
}

pub async fn films(State(app): State<AppState>, Extension(who): Extension<Who>, Query(q): Query<FilmsQuery>) -> Result<Json<Value>> {
    let (from, to) = match (day(&q.from), day(&q.to)) {
        (Some(from), Some(to)) if from <= to => (from, to),
        _ => return Err(AppError::bad("from and to are days, YYYY-MM-DD, the first not after the second")),
    };
    let filters = q.filters;
    let own = blocking(|| -> Result<Vec<model::ItemSummary>> {
        let c = app.db.get()?;
        let [actor, director, like] = filters.own_args();
        Ok(model::select_items(
            &c,
            &format!("WHERE {} ORDER BY COALESCE(i.release_date, printf('%04d-12-31', i.year)), i.sort_title", own_condition()),
            &[from.clone().into(), to.clone().into(), actor, director, like],
        )?)
    })?;
    let (app2, f, t, filters2) = (app.clone(), from.clone(), to.clone(), filters.clone());
    let asked = tokio::task::spawn_blocking(move || -> Result<(Vec<Value>, Option<i64>)> {
        let lang = language(&app2);
        if filters2.listed() {
            // Someone's films, or a title's: those of the stretch, the best known first.
            let list = listed_films(&app2, &filters2, &lang)?;
            let mut films: Vec<Value> = in_stretch(&list, &f, &t).cloned().collect();
            let total = films.len() as i64;
            films.sort_by_key(|v| std::cmp::Reverse(v["vote_count"].as_i64().unwrap_or(0)));
            films.truncate(MOST_LISTED);
            return Ok((films, Some(total)));
        }
        let region = filters2.region();
        let key = format!("films:{f}:{t}:{lang}:{}", filters2.key());
        let answer = match kept(&key) {
            Some(v) => v,
            None => {
                let tmdb = Tmdb::from_settings(&app2.cfg, &app2.db)?.in_language(&lang);
                let mut list: Vec<Value> = Vec::new();
                let mut total = None;
                for page in 1..=FILM_PAGES {
                    let v = tmdb.releases(&f, &t, region.as_deref(), page)?;
                    total = total.or(v["total_results"].as_i64());
                    let results = v["results"].as_array().cloned().unwrap_or_default();
                    let last = results.is_empty() || v["total_pages"].as_u64().unwrap_or(1) <= u64::from(page);
                    list.extend(results);
                    if last {
                        break;
                    }
                }
                let v = json!({ "results": list, "total": total });
                keep(key, &t, v.clone());
                v
            }
        };
        Ok((answer["results"].as_array().cloned().unwrap_or_default(), answer["total"].as_i64()))
    })
    .await?;
    let (list, total, note) = match asked {
        Ok((list, total)) => (list, total, None),
        Err(e) => (Vec::new(), None, Some(e.message())),
    };
    // Which of TMDB's films the library has, or has pinned: those open their page. A pinned film is not the library's
    // own: it stays among TMDB's, marked as pinned.
    let ids: Vec<i64> = list.iter().filter_map(|f| f["id"].as_i64()).collect();
    let mine: HashMap<i64, (i64, bool)> = blocking(|| -> Result<HashMap<i64, (i64, bool)>> {
        let c = app.db.get()?;
        let mut stmt = c.prepare(&format!(
            "SELECT i.tmdb_id, i.id, i.wanted FROM items i
             WHERE i.kind='movie' AND i.hidden=0 AND {} AND i.tmdb_id IN (SELECT value FROM json_each(?1))
             ORDER BY i.wanted DESC",
            model::not_a_copy("i")
        ))?;
        let rows = stmt.query_map([serde_json::to_string(&ids).unwrap_or_default()], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?;
        // A film the library has for real wins over its pin: later rows replace earlier ones.
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    })?;
    let text = |v: &Value| v.as_str().map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
    let films: Vec<Value> = list
        .iter()
        .filter_map(|f| {
            let id = f["id"].as_i64()?;
            Some(json!({
                "tmdb": id,
                "title": text(&f["title"]).or_else(|| text(&f["original_title"]))?,
                "original_title": text(&f["original_title"]),
                "date": text(&f["release_date"]),
                "overview": text(&f["overview"]),
                "rating": f["vote_average"].as_f64().filter(|r| *r > 0.0),
                "votes": f["vote_count"].as_i64().unwrap_or(0),
                "poster": f["poster_path"].as_str().filter(|p| crate::tmdb::valid_image_path(p))
                    .map(|p| format!("/api/v1/calendar/picture?path={}", crate::util::url_encode(p))),
                "item": mine.get(&id).map(|(item, _)| item),
                "pinned": mine.get(&id).is_some_and(|(_, pinned)| *pinned),
            }))
        })
        .collect();
    Ok(Json(json!({
        "from": from, "to": to, "own": own, "films": films, "count": total, "tmdb_note": note, "country": filters.dates_of(),
        // Whoever may watch may pin one of these films, but a guest's phone, and where nothing may be fetched (offline, or
        // the public demo).
        "can_pin": !app.cfg.offline && !who.is_guest(),
    })))
}

#[derive(Deserialize)]
pub struct PeopleQuery {
    #[serde(default)]
    q: String,
    /// `actor` or `director`: who is wanted, and listed first.
    #[serde(default)]
    role: Option<String>,
}

/// People to narrow the calendar to, for a name being typed: the library's own first (those whose TMDB id a fetch
/// told, the most films first), then those TMDB knows by it, those in the line of work asked first. Each with
/// TMDB's id, the name, a face where there is one, and how many of the library's films are theirs.
/// The server's TMDB key, for a paired app's own release calendar: with it the app shows the calendar where
/// it cannot reach the server, or after it has been moved to another. Only apps get it (the web client asks
/// the server instead), and a server that runs offline gives none.
pub async fn key(State(app): State<AppState>, axum::Extension(who): axum::Extension<crate::auth::Who>) -> Result<Json<Value>> {
    if who.device.is_none() {
        return Err(AppError::Forbidden("the TMDB key is only given to paired apps".into()));
    }
    let own = blocking(|| app.db.setting("tmdb.api_key")).map(|k| k.trim().to_string()).filter(|k| !k.is_empty());
    let (key, source) = match (own, app.cfg.tmdb_key.clone()) {
        _ if app.cfg.offline => (None, None),
        (Some(k), _) => (Some(k), Some("own")),
        (None, Some(k)) => (Some(k), Some("builtin")),
        (None, None) => (None, None),
    };
    Ok(Json(json!({ "key": key, "source": source })))
}

pub async fn people(State(app): State<AppState>, Query(q): Query<PeopleQuery>) -> Result<Json<Value>> {
    let words = q.q.trim().to_string();
    if words.chars().count() < 2 {
        return Ok(Json(json!({ "people": [], "tmdb_note": null })));
    }
    let role = if q.role.as_deref() == Some("director") { "director" } else { "actor" };
    let like = format!("%{}%", like_escape(&crate::util::search_key(&[Some(&words)])));
    let mine: Vec<Value> = blocking(|| -> Result<Vec<Value>> {
        let c = app.db.get()?;
        let mut stmt = c.prepare(&format!(
            "SELECT pe.tmdb_id, MIN(pe.name), MAX(pe.id * (pe.image IS NOT NULL)), COUNT(DISTINCT cr.item_id)
               FROM people pe JOIN credits cr ON cr.person_id=pe.id JOIN items i ON i.id=cr.item_id
              WHERE pe.tmdb_id IS NOT NULL AND cr.role=?1 AND kt_fold(pe.name) LIKE ?2 ESCAPE '\\'
                AND i.kind='movie' AND i.hidden=0 AND {}
              GROUP BY pe.tmdb_id ORDER BY COUNT(DISTINCT cr.item_id) DESC, MAX(pe.popularity) DESC LIMIT 8",
            model::not_a_copy("i")
        ))?;
        let rows = stmt.query_map(params![role, like], |r| {
            let face: i64 = r.get(2)?;
            Ok(json!({
                "tmdb": r.get::<_, i64>(0)?,
                "name": r.get::<_, String>(1)?,
                "image": (face > 0).then(|| format!("/api/v1/people/{face}/image")),
                "films": r.get::<_, i64>(3)?,
            }))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    })?;
    let known: std::collections::HashSet<i64> = mine.iter().filter_map(|p| p["tmdb"].as_i64()).collect();
    let (app2, w) = (app.clone(), words.clone());
    let asked = tokio::task::spawn_blocking(move || -> Result<Vec<Value>> {
        let lang = language(&app2);
        Tmdb::from_settings(&app2.cfg, &app2.db)?.in_language(&lang).search_person(&w)
    })
    .await?;
    let department = if role == "director" { "Directing" } else { "Acting" };
    let (mut theirs, note) = match asked {
        Ok(list) => (list, None),
        Err(e) => (Vec::new(), Some(e.message())),
    };
    // Those in the line of work asked first, keeping TMDB's order within each.
    theirs.sort_by_key(|p| p["known_for_department"].as_str() != Some(department));
    let theirs: Vec<Value> = theirs
        .iter()
        .filter_map(|p| {
            let id = p["id"].as_i64()?;
            if known.contains(&id) {
                return None;
            }
            Some(json!({
                "tmdb": id,
                "name": p["name"].as_str()?,
                "image": p["profile_path"].as_str().filter(|path| crate::tmdb::valid_image_path(path))
                    .map(|path| format!("/api/v1/calendar/picture?path={}", crate::util::url_encode(path))),
                "department": p["known_for_department"].as_str(),
                "films": 0,
            }))
        })
        .take(10)
        .collect();
    Ok(Json(json!({ "people": mine.into_iter().chain(theirs).collect::<Vec<_>>(), "tmdb_note": note })))
}

/// What a look at a film shows of TMDB's answer about it (`Tmdb::film_at_a_glance`): its names, its story and
/// tagline (the English ones where the language asked in has none), the day it comes out, its length, genres, score
/// and rating, its poster and backdrop, who directed it and the first of its cast.
fn glance(details: &Value) -> Value {
    let text = |v: &Value| v.as_str().map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
    let english = crate::tmdb::english(details);
    let or_english = |field: &str| text(&details[field]).or_else(|| english.and_then(|e| text(&e[field])));
    let picture = |v: &Value, size: &str| {
        v.as_str()
            .filter(|p| crate::tmdb::valid_image_path(p) && !p.ends_with(".svg"))
            .map(|p| format!("/api/v1/calendar/picture?path={}&size={size}", crate::util::url_encode(p)))
    };
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let directors: Vec<String> = list(&details["credits"]["crew"])
        .iter()
        .filter(|c| c["job"].as_str() == Some("Director"))
        .filter_map(|c| text(&c["name"]))
        .take(3)
        .collect();
    let cast: Vec<Value> = list(&details["credits"]["cast"])
        .iter()
        .filter_map(|c| {
            Some(json!({ "name": text(&c["name"])?, "character": text(&c["character"]), "picture": picture(&c["profile_path"], "w185") }))
        })
        .take(8)
        .collect();
    let title = text(&details["title"]).or_else(|| text(&details["original_title"]));
    json!({
        "tmdb": details["id"].as_i64(),
        "original_title": text(&details["original_title"]).filter(|o| Some(o) != title.as_ref()),
        "title": title,
        "tagline": or_english("tagline"),
        "overview": or_english("overview"),
        "date": text(&details["release_date"]),
        "runtime": details["runtime"].as_i64().filter(|minutes| *minutes > 0),
        "genres": list(&details["genres"]).iter().filter_map(|g| text(&g["name"])).collect::<Vec<_>>(),
        "rating": details["vote_average"].as_f64().filter(|r| *r > 0.0),
        "votes": details["vote_count"].as_i64().unwrap_or(0),
        "certification": crate::tmdb::movie_certification(details),
        "poster": picture(&details["poster_path"], "w342"),
        "backdrop": picture(&details["backdrop_path"], "w780"),
        "directors": directors,
        "cast": cast,
    })
}

/// What is said of a film rated for older than the adult PIN lets through, in place of its trailer.
const ASKS_FOR_PIN: &str = "This film asks for the PIN: pin it, and its trailer plays from its page.";

/// TMDB's answer about one film (`Tmdb::film_at_a_glance`) in a language, kept for a day. Blocking.
fn film_details(app: &AppState, tmdb: i64, lang: &str) -> Result<Value> {
    let key = format!("film:{tmdb}:{lang}");
    if let Some(v) = kept(&key) {
        return Ok(v);
    }
    let v = Tmdb::from_settings(&app.cfg, &app.db)?.in_language(lang).film_at_a_glance(tmdb)?;
    keep(key, "9999-12-31", v.clone());
    Ok(v)
}

/// Whether a film the library does not have is rated for older than the adult PIN lets through (`limit`: its age, or
/// none while no PIN is set). Nothing of such a film plays before it is pinned: pinned, its page asks for the PIN.
fn rated_past(limit: Option<u8>, details: &Value) -> bool {
    limit.is_some_and(|limit| crate::pin::locks(limit, crate::tmdb::movie_certification(details).as_deref(), false, None, false))
}

/// `GET /calendar/films/{tmdb}`: one film TMDB knows, for a look at it before it is pinned. What TMDB tells about it
/// (see `glance`); `item` and `pinned` where the library has it, or has it pinned, already; `can_pin`; and its
/// `trailer`, which the server starts pulling the moment the film is asked for, for whoever may pin: `state` is
/// `queued`, `running` (with `percent`), `ready` (with `url`, the trailer itself), `failed` (with `why`), or `none`
/// where TMDB lists no trailer, nothing can be pulled or the film is rated for older than the adult PIN lets through
/// (`why` says so), or the library has the film. Asked again, it says how far the trailer is; TMDB's answer is kept
/// for a day.
pub async fn film(State(app): State<AppState>, Extension(who): Extension<Who>, Path(tmdb): Path<i64>) -> Result<Json<Value>> {
    let downloader = app.probed_tools().await.ytdlp.is_some();
    let may_pin = !app.cfg.offline && !who.is_guest();
    let out = tokio::task::spawn_blocking(move || -> Result<Value> {
        let lang = language(&app);
        let details = film_details(&app, tmdb, &lang)?;
        let mut out = glance(&details);
        // The library's own title of it, where it has the film or has it pinned; the film itself before its pin.
        let mine: Option<(i64, bool)> = {
            let c = app.db.get()?;
            let found = c.query_row(
                &format!(
                    "SELECT i.id, i.wanted FROM items i WHERE i.kind='movie' AND i.hidden=0 AND {} AND i.tmdb_id=?1 ORDER BY i.wanted, i.id LIMIT 1",
                    model::not_a_copy("i")
                ),
                [tmdb],
                |r| Ok((r.get(0)?, r.get(1)?)),
            );
            match found {
                Ok(row) => Some(row),
                Err(rusqlite::Error::QueryReturnedNoRows) => None,
                Err(e) => return Err(e.into()),
            }
        };
        out["item"] = json!(mine.map(|(item, _)| item));
        out["pinned"] = json!(mine.is_some_and(|(_, pinned)| pinned));
        out["can_pin"] = json!(may_pin);
        // Its trailer: the best TMDB lists, as a pin would get first. Pulled for whoever may pin a film the library lacks.
        let trailer = crate::pull::video_refs(&details["videos"], &lang).into_iter().find(|v| v.extra_type == "trailer");
        // A film rated for older than the adult PIN lets through plays nothing here: once pinned, its page asks for the PIN.
        let asks_for_pin = rated_past(crate::pin::limit(), &details);
        out["trailer"] = match trailer {
            Some(_) if may_pin && mine.is_none() && asks_for_pin => {
                json!({ "state": "none", "why": ASKS_FOR_PIN })
            }
            Some(video) if may_pin && mine.is_none() && downloader => {
                let title = out["title"].as_str().unwrap_or_default().to_string();
                match app.pull.look_at(tmdb, &title, &video) {
                    Ok(look) => json!({
                        "state": look.state, "percent": look.percent, "name": look.name, "why": look.error,
                        "url": (look.state == "ready").then(|| format!("/api/v1/calendar/films/{tmdb}/trailer?v={}", crate::util::url_encode(&look.key))),
                    }),
                    Err(e) => json!({ "state": "none", "why": e.message() }),
                }
            }
            Some(_) if may_pin && mine.is_none() => json!({ "state": "none", "why": "yt-dlp is not installed on the server, so no videos can be pulled" }),
            _ => json!({ "state": "none" }),
        };
        Ok(out)
    })
    .await??;
    Ok(Json(out))
}

/// `GET /calendar/films/{tmdb}/trailer`: the trailer pulled for a look at the film, once its `state` is `ready`.
/// Refused (403) for a film rated for older than the adult PIN lets through, as `film` would not offer it: a PIN may
/// have been set, or its age lowered, since the trailer came down.
pub async fn film_trailer(State(app): State<AppState>, Path(tmdb): Path<i64>, req: Request) -> Result<Response> {
    let path = app.pull.look_file(tmdb).ok_or_else(|| AppError::not_found("no trailer of this film is here; ask for the film first"))?;
    if let Some(limit) = crate::pin::limit() {
        let app = app.clone();
        let locked = tokio::task::spawn_blocking(move || -> Result<bool> {
            Ok(rated_past(Some(limit), &film_details(&app, tmdb, &language(&app))?))
        })
        .await??;
        if locked {
            return Err(AppError::Forbidden(ASKS_FOR_PIN.into()));
        }
    }
    Ok(super::play::serve_path(&path, Some("video/mp4"), req, "private, max-age=600").await)
}

/// `DELETE /calendar/films/{tmdb}/trailer`: nobody looks at the film any more. Its trailer is not pulled where it
/// still waited for its turn; one that is coming down is left to finish, and is there for the next look.
pub async fn drop_trailer(State(app): State<AppState>, Extension(who): Extension<Who>, Path(tmdb): Path<i64>) -> Result<Json<Value>> {
    who.not_a_guest()?;
    Ok(Json(json!({ "ok": true, "stopped": app.pull.look_away(tmdb) })))
}

#[derive(Deserialize)]
pub struct PictureQuery {
    path: String,
    /// TMDB's name for how wide: `w185` (a card's poster, a face) unless `w342` (a poster looked at) or `w780` (a backdrop).
    #[serde(default)]
    size: Option<String>,
}

/// A picture of a film the calendar lists (its poster, its backdrop, a face of its cast), from TMDB through the
/// server, kept in the cache folder once fetched.
pub async fn picture(State(app): State<AppState>, Query(q): Query<PictureQuery>) -> Result<Response> {
    if !crate::tmdb::valid_image_path(&q.path) || q.path.ends_with(".svg") {
        return Err(AppError::bad("not a picture TMDB names"));
    }
    let size = match q.size.as_deref() {
        None | Some("") | Some("w185") => "w185",
        Some("w342") => "w342",
        Some("w780") => "w780",
        Some(_) => return Err(AppError::bad("size is w185, w342 or w780")),
    };
    // The small ones where they always were; the others beside them, by size.
    let folder = app.cfg.cache_dir().join("calendar");
    let folder = if size == "w185" { folder } else { folder.join(size) };
    let file = folder.join(q.path.trim_start_matches('/'));
    let mime = if q.path.ends_with(".png") { "image/png" } else { "image/jpeg" };
    let bytes = tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
        if let Ok(bytes) = std::fs::read(&file) {
            return Ok(bytes);
        }
        let bytes = Tmdb::from_settings(&app.cfg, &app.db)?.image(&q.path, size)?;
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&file, &bytes);
        Ok(bytes)
    })
    .await??;
    Ok(([(axum::http::header::CONTENT_TYPE, mime), (axum::http::header::CACHE_CONTROL, "private, max-age=604800")], bytes).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_look_at_a_film_shows_what_tmdb_tells_of_it() {
        let details = json!({
            "id": 77, "title": "Фильм", "original_title": "The Film", "overview": "", "tagline": " ", "release_date": "2027-03-05",
            "runtime": 132, "vote_average": 7.44, "vote_count": 210, "poster_path": "/p.jpg", "backdrop_path": "/../b.jpg",
            "genres": [{ "id": 18, "name": "драма" }, { "id": 53, "name": "триллер" }],
            "credits": {
                "cast": [{ "name": "First One", "character": "Her", "profile_path": "/f.jpg" }, { "name": "", "character": "Nobody" },
                         { "name": "Second One", "character": "", "profile_path": null }],
                "crew": [{ "name": "An Editor", "job": "Editor" }, { "name": "The Director", "job": "Director" }],
            },
            "release_dates": { "results": [{ "iso_3166_1": "US", "release_dates": [{ "certification": "PG-13" }] }] },
            "translations": { "translations": [{ "iso_639_1": "en", "iso_3166_1": "US", "data": { "overview": "In English.", "tagline": "A line." } }] },
        });
        let g = glance(&details);
        assert_eq!((g["tmdb"].as_i64(), g["title"].as_str(), g["original_title"].as_str()), (Some(77), Some("Фильм"), Some("The Film")));
        // No story in the language asked in: the English one, rather than none.
        assert_eq!((g["overview"].as_str(), g["tagline"].as_str()), (Some("In English."), Some("A line.")));
        assert_eq!(
            (g["date"].as_str(), g["runtime"].as_i64(), g["certification"].as_str()),
            (Some("2027-03-05"), Some(132), Some("PG-13"))
        );
        assert_eq!(g["genres"], json!(["драма", "триллер"]));
        assert_eq!(g["directors"], json!(["The Director"]));
        assert_eq!(g["cast"].as_array().unwrap().len(), 2, "one without a name is nobody");
        assert_eq!(
            g["cast"][0],
            json!({ "name": "First One", "character": "Her", "picture": "/api/v1/calendar/picture?path=/f.jpg&size=w185" })
        );
        assert_eq!(g["cast"][1]["picture"], Value::Null);
        assert_eq!(g["poster"].as_str(), Some("/api/v1/calendar/picture?path=/p.jpg&size=w342"));
        assert_eq!(g["backdrop"], Value::Null, "a path TMDB would not name is no picture");
        // A film TMDB says little of: nothing made up.
        let bare = glance(&json!({ "id": 5, "original_title": "Only This", "runtime": 0, "vote_average": 0.0 }));
        assert_eq!((bare["title"].as_str(), bare["original_title"].as_str()), (Some("Only This"), None));
        assert!(bare["runtime"].is_null() && bare["rating"].is_null() && bare["overview"].is_null() && bare["cast"] == json!([]));
    }

    #[test]
    fn a_film_rated_past_the_adult_pin_plays_no_trailer_before_it_is_pinned() {
        let rated = |certification: &str| json!({ "release_dates": { "results": [{ "iso_3166_1": "US", "release_dates": [{ "certification": certification }] }] } });
        // No PIN: nothing is held back, whatever the film is rated.
        assert!(!rated_past(None, &rated("NC-17")));
        // A PIN for anything past twelve: a film for thirteen and up asks for it, one for ten and up does not.
        assert!(rated_past(Some(12), &rated("PG-13")) && rated_past(Some(12), &rated("R")));
        assert!(!rated_past(Some(12), &rated("PG")) && !rated_past(Some(13), &rated("PG-13")));
        // A film nobody has rated yet, as most are before they come out, is not held back.
        assert!(!rated_past(Some(0), &rated("")) && !rated_past(Some(0), &json!({ "id": 5 })));
    }

    #[test]
    fn stretches_are_read_and_checked() {
        assert_eq!(ranges("2019-01-01..2019-01-31,2019-02-01..2019-02-28").unwrap().len(), 2);
        assert!(ranges("2019-02-01..2019-01-01").is_err(), "backwards");
        assert!(ranges("2019-13-01..2019-12-31").is_err(), "no such month");
        assert!(ranges("2019-1-1..2019-12-31").is_err(), "not a day as written");
        assert!(ranges("").is_err());
        assert_eq!(day(" 2026-12-14 ").as_deref(), Some("2026-12-14"));
    }

    #[test]
    fn filters_are_read_as_a_query_string_has_them() {
        let read = |q: &str| -> Filters {
            let uri: axum::http::Uri = format!("http://kinoteka/?{q}").parse().unwrap();
            Query::<Filters>::try_from_uri(&uri).unwrap().0
        };
        let f = read("country=us&actor=1158&q=%20heat%20");
        assert_eq!((f.region().as_deref(), f.actor(), f.director(), f.words().as_deref()), (Some("US"), Some(1158), None, Some("heat")));
        assert!(f.listed() && f.dates_of().is_none(), "someone's films go by the day each first came out");
        let all = read("country=any&actor=&director=x");
        assert!(!all.listed() && all.region().is_none() && all.dates_of().is_none());
        let us = read("country=US");
        assert_eq!((us.dates_of().as_deref(), us.key().as_str()), (Some("US"), "all:US"));
        let list = vec![
            json!({ "id": 1, "release_date": "1995-12-15" }),
            json!({ "id": 2, "release_date": "" }),
            json!({ "id": 3, "release_date": "1996-01-01" }),
        ];
        assert_eq!(in_stretch(&list, "1995-01-01", "1995-12-31").count(), 1);
        assert_eq!(in_stretch(&list, "1990-01-01", "1999-12-31").count(), 2, "a film without a day is in no stretch");
    }

    #[test]
    fn the_librarys_films_are_counted_by_day_or_by_a_whole_year() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::Db::open(&dir.path().join("k.db")).unwrap();
        let c = db.get().unwrap();
        c.execute("INSERT INTO libraries(id, name, kind, created_at) VALUES(1, 'Films', 'movies', 0)", []).unwrap();
        let film = |title: &str, year: i64, date: Option<&str>| {
            c.execute(
                "INSERT INTO items(library_id, kind, path, title, sort_title, search, year, release_date, added_at, updated_at)
                 VALUES(1, 'movie', ?1, ?1, ?1, ?1, ?2, ?3, 0, 0)",
                params![title, year, date],
            )
            .unwrap();
        };
        film("Heat", 1995, Some("1995-12-15"));
        film("Toy Story", 1995, Some("1995-11-22"));
        film("Ran", 1985, None);
        let stretches = [
            ("1995-12-01".to_string(), "1995-12-31".to_string()),
            ("1995-01-01".into(), "1995-12-31".into()),
            ("1985-01-01".into(), "1985-06-30".into()),
            ("1980-01-01".into(), "1989-12-31".into()),
        ];
        let counts = own_counts(&c, &stretches, &Filters::default()).unwrap();
        assert_eq!(counts, vec![1, 2, 0, 1], "a film without a day counts in its whole year only");

        // An actor's, a director's, a title's: the library's own narrowed down the same way.
        c.execute(
            "INSERT INTO people(id, name, tmdb_id) VALUES(1, 'Al Pacino', 1158), (2, 'Michael Mann', 638), (3, 'Аль Пачино', 1158)",
            [],
        )
        .unwrap();
        c.execute("INSERT INTO credits(item_id, person_id, role) VALUES(1, 1, 'actor'), (1, 2, 'director')", []).unwrap();
        let only = |f: Filters| own_counts(&c, &stretches, &f).unwrap();
        let text = |s: &str| Some(s.to_string());
        assert_eq!(only(Filters { actor: text("1158"), ..Default::default() }), vec![1, 1, 0, 0]);
        assert_eq!(only(Filters { director: text("638"), ..Default::default() }), vec![1, 1, 0, 0]);
        assert_eq!(only(Filters { director: text("1158"), ..Default::default() }), vec![0, 0, 0, 0], "an actor is no director");
        assert_eq!(only(Filters { q: text("toy"), ..Default::default() }), vec![0, 1, 0, 0]);
        assert_eq!(only(Filters { q: text("RA"), ..Default::default() }), vec![0, 0, 0, 1], "words of a title, in any case");
        assert_eq!(only(Filters { country: text("US"), ..Default::default() }), counts, "a country does not narrow the library's");
    }
}
