//! The release calendar: how many films came out, or are still to come, in a stretch of time (TMDB's count, rough
//! for long stretches, and the library's own, exact), and which ones. TMDB is asked only while someone looks at the
//! calendar, never offline, and what it answers is kept a while.
//!
//! A film the library does not have can be looked at before it is pinned (`film`): what TMDB tells about it, and its
//! trailer, which the server starts pulling the moment the film is looked at (`pull::PullManager::look_at`).
//!
//! The calendar is of films unless it is asked for shows (`kind=show`): then every stretch counts and lists the shows
//! that first aired in it, TMDB's and the library's own, narrowed down the same ways. A show is looked at like a
//! film, trailer and all; it is not pinned (a pin is a film's), and a country means where a show was made, since a
//! show has no day of its own in each country's cinemas.
//!
//! Asked for both (`kind=all`), a stretch counts and lists its films and its shows together, each title saying which
//! it is. TMDB and the library are asked a kind at a time, exactly as for that kind alone, so nothing more is kept
//! and nothing is asked twice by whoever looks at the films, then at the shows, then at both.

use super::{blocking, AppState};
use crate::auth::Who;
use crate::error::{AppError, Result};
use crate::model;
use crate::tmdb::{Kind, Tmdb};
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
    /// `show` for the calendar of shows, `all` for films and shows together; films without it.
    #[serde(default)]
    kind: Option<String>,
    /// TMDB's number of a genre (one of `GET /calendar/genres`): the titles of that genre alone.
    #[serde(default)]
    genre: Option<String>,
}

/// A genre as one kind has it. TMDB numbers most genres alike for films and for shows, joins some for shows (action
/// with adventure, science fiction with fantasy, war with politics) and has some for one kind alone. So a genre of
/// films is asked of shows as the joined one that holds it, and a joined one is asked of films as either of its
/// halves. A genre one kind lacks keeps its number, and finds nothing of that kind: TMDB has no title under it.
fn genre_of(of: Kind, genre: i64) -> Vec<i64> {
    match (of, genre) {
        (Kind::Tv, 28 | 12) => vec![10759],
        (Kind::Tv, 878 | 14) => vec![10765],
        (Kind::Tv, 10752) => vec![10768],
        (Kind::Movie, 10759) => vec![28, 12],
        (Kind::Movie, 10765) => vec![878, 14],
        (Kind::Movie, 10768) => vec![10752],
        _ => vec![genre],
    }
}

/// What a calendar is of, as a query string says it: shows for `show` (or `shows`, or TMDB's own `tv`), films otherwise.
fn kind_of(text: Option<&str>) -> Kind {
    match text.map(str::trim) {
        Some("show" | "shows" | "tv") => Kind::Tv,
        _ => Kind::Movie,
    }
}

/// The word for it in an answer, and in the library: `movie` or `show`.
fn word_of(of: Kind) -> &'static str {
    match of {
        Kind::Movie => "movie",
        Kind::Tv => "show",
    }
}

/// The kinds a calendar is of, as a query string says it: films and shows together for `all` (or `both`), and
/// otherwise the one kind `kind_of` reads. Films come first: they are what the calendar was made for.
fn kinds_of(text: Option<&str>) -> &'static [Kind] {
    match text.map(str::trim) {
        Some("all" | "both") => &[Kind::Movie, Kind::Tv],
        other => match kind_of(other) {
            Kind::Movie => &[Kind::Movie],
            Kind::Tv => &[Kind::Tv],
        },
    }
}

/// The word for what an answer is of: a kind's own, or `all` for films and shows together.
fn word_of_all(kinds: &[Kind]) -> &'static str {
    match kinds {
        [one] => word_of(*one),
        _ => "all",
    }
}

/// Two counts as one: their sum, or the one there is where the other could not be had.
fn together(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a + b),
        (a, b) => a.or(b),
    }
}

/// The number a look at a title goes by where trailers are pulled (`pull::PullManager::look_at`): TMDB's own for a
/// film, and the same below nought for a show, since TMDB counts its films and its shows apart.
fn look_of(of: Kind, tmdb: i64) -> i64 {
    match of {
        Kind::Movie => tmdb,
        Kind::Tv => -tmdb,
    }
}

impl Filters {
    /// Films, or shows: of filters that are of one kind (see `only`).
    fn of(&self) -> Kind {
        kind_of(self.kind.as_deref())
    }

    /// Films, shows, or both together.
    fn kinds(&self) -> &'static [Kind] {
        kinds_of(self.kind.as_deref())
    }

    /// The same filters of one kind alone: TMDB and the library are asked a kind at a time.
    fn only(&self, of: Kind) -> Filters {
        Filters { kind: Some(word_of(of).to_string()), ..self.clone() }
    }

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

    /// The genre asked for, by TMDB's number.
    fn genre(&self) -> Option<i64> {
        self.genre.as_deref()?.trim().parse().ok().filter(|id| *id > 0)
    }

    /// The genre asked for as this calendar's kind numbers it (`genre_of`); none where none is asked.
    fn genres(&self) -> Option<Vec<i64>> {
        self.genre().map(|genre| genre_of(self.of(), genre))
    }

    /// The same as TMDB's `with_genres` takes it: any of them.
    fn with_genres(&self) -> Option<String> {
        self.genres().map(|ids| ids.iter().map(i64::to_string).collect::<Vec<_>>().join("|"))
    }

    /// Whether a title of a list is of the genre asked for, by the `genre_ids` TMDB lists it with; every title where
    /// no genre is asked.
    fn of_genre(&self, title: &Value) -> bool {
        match self.genres() {
            None => true,
            Some(ids) => {
                title["genre_ids"].as_array().is_some_and(|theirs| theirs.iter().filter_map(Value::as_i64).any(|g| ids.contains(&g)))
            }
        }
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

    /// The part of a kept answer's name these filters make. A list (someone's, or a title's) is kept whole, whatever
    /// genre is asked of it: the genre is picked out of it each time.
    fn key(&self) -> String {
        let of = if self.of() == Kind::Tv { "shows:" } else { "" };
        if self.listed() {
            let words = self.words().map(|w| crate::util::search_key(&[Some(&w)])).unwrap_or_default();
            format!("{of}list:{}:{}:{words}", self.actor().unwrap_or(0), self.director().unwrap_or(0))
        } else {
            let genre = self.with_genres().map(|g| format!(":genre:{g}")).unwrap_or_default();
            format!("{of}all:{}{genre}", self.region().unwrap_or_default())
        }
    }

    /// What the library's films are asked for beside the stretch: the actor's and the director's TMDB ids and a title's
    /// words as `LIKE` takes them (`NULL` where not asked), for `?3`, `?4` and `?5` of `own_condition`, and for `?6`
    /// what the genre asked for is called (`own_genres`).
    fn own_args(&self, genres: rusqlite::types::Value) -> [rusqlite::types::Value; 4] {
        use rusqlite::types::Value as V;
        let id = |v: Option<i64>| v.map(V::Integer).unwrap_or(V::Null);
        let like = self.words().map(|w| V::Text(format!("%{}%", like_escape(&crate::util::search_key(&[Some(&w)]))))).unwrap_or(V::Null);
        [id(self.actor()), id(self.director()), like, genres]
    }
}

/// TMDB's genres of one kind, each with its number and its name in a language. Kept a day.
fn genre_list(app: &AppState, of: Kind, lang: &str) -> Result<Vec<(i64, String)>> {
    let key = format!("genres:{}:{lang}", word_of(of));
    let list = match kept(&key) {
        Some(v) => v,
        None => {
            let mut answer = Tmdb::from_settings(&app.cfg, &app.db)?.in_language(lang).genres(of)?;
            let v = answer["genres"].take();
            keep(key, &crate::util::today(), v.clone());
            v
        }
    };
    let named = |g: &Value| Some((g["id"].as_i64()?, g["name"].as_str().map(str::trim).filter(|n| !n.is_empty())?.to_string()));
    Ok(list.as_array().map(|a| a.iter().filter_map(named).collect()).unwrap_or_default())
}

/// Whether this calendar's kind has the genre asked for at all (a genre films alone have is no genre of shows, and the
/// other way about): TMDB is not asked for what it has no titles under. Yes where no genre is asked, and where the
/// kind's genres cannot be read: TMDB is then asked, and answers for itself.
fn has_genre(app: &AppState, f: &Filters) -> bool {
    let Some(ids) = f.genres() else {
        return true;
    };
    match genre_list(app, f.of(), &language(app)) {
        Ok(list) => list.iter().any(|(id, _)| ids.contains(id)),
        Err(_) => true,
    }
}

/// The genre of a list that stands for one chosen elsewhere: itself where the list has it, and otherwise what the
/// list's kinds know it as (a joined genre of shows for either of its halves; for a joined one, its first half).
/// Nothing where the list has none such: the genre is one these kinds lack.
fn chosen_in(list: &[(i64, String)], kinds: &[Kind], genre: i64) -> Option<i64> {
    let has = |id: i64| list.iter().any(|(had, _)| *had == id);
    if has(genre) {
        return Some(genre);
    }
    kinds.iter().flat_map(|&of| genre_of(of, genre)).find(|id| has(*id))
}

/// The languages the library's films and shows were fetched in, the most used first: a handful at most. With the
/// language left to each title's own name (`auto`), a library is fetched in as many as its names are written in.
fn own_languages(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare_cached(
        "SELECT meta_lang FROM items WHERE meta_lang IS NOT NULL AND kind IN ('movie', 'show') GROUP BY meta_lang ORDER BY COUNT(*) DESC LIMIT 6",
    )?;
    let langs = stmt.query_map([], |r| r.get(0))?.collect();
    langs
}

/// What the library calls the genre asked for, for `?6` of `own_condition`: the library keeps a title's genres by
/// name, as TMDB named them in the language the title was fetched in. So the names TMDB gives the genre, for films
/// (`movie`) and for shows (`show`), in every language the library's titles were fetched in, in the one the calendar
/// is told in, and in English. `NULL` where no genre is asked. Where TMDB cannot be asked the names are none, and no
/// title of the library is of the genre.
fn own_genres(app: &AppState, f: &Filters) -> rusqlite::types::Value {
    let Some(genre) = f.genre() else {
        return rusqlite::types::Value::Null;
    };
    let mut langs = vec![language(app), crate::lang::FALLBACK.to_string()];
    if let Some(theirs) = app.db.get().ok().and_then(|conn| own_languages(&conn).ok()) {
        langs.extend(theirs);
    }
    let mut seen = std::collections::HashSet::new();
    langs.retain(|l| seen.insert(l.clone()));
    let mut out = serde_json::Map::new();
    for of in [Kind::Movie, Kind::Tv] {
        let ids = genre_of(of, genre);
        let mut names: Vec<String> = Vec::new();
        for l in &langs {
            if let Ok(list) = genre_list(app, of, l) {
                names.extend(list.into_iter().filter(|(id, _)| ids.contains(id)).map(|(_, name)| name));
            }
        }
        names.sort();
        names.dedup();
        out.insert(word_of(of).to_string(), json!(names));
    }
    rusqlite::types::Value::Text(Value::Object(out).to_string())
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

/// The library's films that came out in a stretch (`?1` to `?2`), or its shows that first aired in it: by the day,
/// or, for a title without one, by its year where the stretch holds the whole year. Where asked, only an actor's
/// (`?3`, TMDB's id), a director's (`?4`; of a show, whoever directed or created it), those whose title has the
/// words (`?5`, as `LIKE` takes them) and those of a genre (`?6`, what it is called: `own_genres`).
fn own_condition(of: Kind) -> String {
    let (kind, directed) = match of {
        Kind::Movie => ("movie", "cr.role='director'"),
        Kind::Tv => ("show", "cr.role IN ('director', 'creator')"),
    };
    format!(
        "i.kind='{kind}' AND i.hidden=0 AND i.wanted=0 AND {} AND (i.release_date BETWEEN ?1 AND ?2
           OR (i.release_date IS NULL AND i.year IS NOT NULL AND printf('%04d-01-01', i.year) >= ?1 AND printf('%04d-12-31', i.year) <= ?2))
         AND (?3 IS NULL OR EXISTS (SELECT 1 FROM credits cr JOIN people pe ON pe.id=cr.person_id
                                   WHERE cr.item_id=i.id AND cr.role='actor' AND pe.tmdb_id=?3))
         AND (?4 IS NULL OR EXISTS (SELECT 1 FROM credits cr JOIN people pe ON pe.id=cr.person_id
                                   WHERE cr.item_id=i.id AND {directed} AND pe.tmdb_id=?4))
         AND (?5 IS NULL OR kt_fold(i.title) LIKE ?5 ESCAPE '\\' OR kt_fold(COALESCE(i.original_title, '')) LIKE ?5 ESCAPE '\\')
         AND (?6 IS NULL OR EXISTS (SELECT 1 FROM genres g WHERE g.item_id=i.id
                                   AND kt_fold(g.name) IN (SELECT kt_fold(value) FROM json_each(?6, '$.{kind}'))))",
        model::not_a_copy("i")
    )
}

fn own_counts(conn: &Connection, ranges: &[(String, String)], f: &Filters, genres: rusqlite::types::Value) -> rusqlite::Result<Vec<i64>> {
    let mut stmt = conn.prepare(&format!("SELECT COUNT(*) FROM items i WHERE {}", own_condition(f.of())))?;
    let [actor, director, like, genres] = f.own_args(genres);
    ranges.iter().map(|(from, to)| stmt.query_row(params![from, to, actor, director, like, genres], |r| r.get(0))).collect()
}

/// The language TMDB names films in for this library.
fn language(app: &AppState) -> String {
    crate::lang::for_title(&crate::lang::stored(&app.db), "", "").tag
}

/// TMDB's count of each stretch, asked a few at a time, or why it could not be asked. Someone's films, or a title's,
/// are counted from their list, exactly.
fn tmdb_counts(app: &AppState, ranges: &[(String, String)], f: &Filters) -> (Vec<Option<i64>>, Option<String>) {
    if f.listed() {
        return match listed_titles(app, f, &language(app)) {
            Ok(list) => (ranges.iter().map(|(from, to)| Some(in_stretch(&list, from, to).count() as i64)).collect(), None),
            Err(e) => (vec![None; ranges.len()], Some(e.message())),
        };
    }
    let tmdb = match Tmdb::from_settings(&app.cfg, &app.db) {
        Ok(t) => t,
        Err(e) => return (vec![None; ranges.len()], Some(e.message())),
    };
    if !has_genre(app, f) {
        return (vec![Some(0); ranges.len()], None);
    }
    let region = f.region();
    let genres = f.with_genres();
    let key = f.key();
    let of = f.of();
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
                    let (tmdb, region, genres) = (&tmdb, region.as_deref(), genres.as_deref());
                    let (from, to) = &ranges[n];
                    scope.spawn(move || (n, stretch_of(tmdb, of, from, to, region, genres, 1)))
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

/// A stretch's titles as TMDB lists them, a page of twenty: films by the day they came out (`Tmdb::releases`), or
/// shows by the day they first aired (`Tmdb::premieres`), named as films are. With `genres`, those of any of these
/// genres alone (this kind's own numbers: `Filters::with_genres`).
fn stretch_of(tmdb: &Tmdb, of: Kind, from: &str, to: &str, region: Option<&str>, genres: Option<&str>, page: u32) -> Result<Value> {
    match of {
        Kind::Movie => tmdb.releases(from, to, region, genres, page),
        Kind::Tv => {
            let mut answer = tmdb.premieres(from, to, region, genres, page)?;
            if let Some(results) = answer["results"].as_array_mut() {
                results.iter_mut().for_each(as_film);
            }
            Ok(answer)
        }
    }
}

/// Names a show as TMDB lists it the way it names a film: its `name` as `title`, its `original_name` as
/// `original_title`, and the day it first aired as `release_date`, so that the rest reads either alike.
fn as_film(show: &mut Value) {
    for (films, shows) in [("title", "name"), ("original_title", "original_name"), ("release_date", "first_air_date")] {
        if show[films].is_null() {
            show[films] = show[shows].take();
        }
    }
}

/// The titles of a list: an actor's parts, a director's films (those of both, where both are asked), or, without
/// either, those TMDB's search finds for the words; with words beside a person, theirs whose title has them. Each once,
/// with the day it first came out. Of shows: those someone plays in, and those they directed or created. Kept a day.
fn listed_films(app: &AppState, f: &Filters, lang: &str) -> Result<Vec<Value>> {
    let key = format!("{}:{lang}", f.key());
    if let Some(v) = kept(&key) {
        return Ok(v.as_array().cloned().unwrap_or_default());
    }
    let tmdb = Tmdb::from_settings(&app.cfg, &app.db)?.in_language(lang);
    let of = f.of();
    let theirs = |id: i64| match of {
        Kind::Movie => tmdb.person_films(id),
        Kind::Tv => tmdb.person_shows(id),
    };
    let directed = |c: &Value| matches!((of, c["job"].as_str()), (_, Some("Director")) | (Kind::Tv, Some("Creator")));
    let mut lists: Vec<Vec<Value>> = Vec::new();
    if let Some(id) = f.actor() {
        let answer = theirs(id)?;
        lists.push(answer["cast"].as_array().cloned().unwrap_or_default());
    }
    if let Some(id) = f.director() {
        let answer = theirs(id)?;
        let crew = answer["crew"].as_array().cloned().unwrap_or_default();
        lists.push(crew.into_iter().filter(directed).collect());
    }
    if of == Kind::Tv {
        lists.iter_mut().flatten().for_each(as_film);
    }
    let words = f.words();
    let mut list: Vec<Value> = match lists.len() {
        0 => {
            let words = words.clone().unwrap_or_default();
            let mut found = Vec::new();
            for page in 1..=SEARCH_PAGES {
                let mut answer = match of {
                    Kind::Movie => tmdb.search_movies(&words, page)?,
                    Kind::Tv => tmdb.search_shows(&words, page)?,
                };
                if of == Kind::Tv {
                    if let Some(results) = answer["results"].as_array_mut() {
                        results.iter_mut().for_each(as_film);
                    }
                }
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

/// A list (`listed_films`) narrowed to the genre asked for, where one is.
fn listed_titles(app: &AppState, f: &Filters, lang: &str) -> Result<Vec<Value>> {
    let mut list = listed_films(app, f, lang)?;
    list.retain(|title| f.of_genre(title));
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
/// by, `null` where films go by the day they first came out anywhere. Asked for shows (`kind=show`), how many first
/// aired in each stretch, and `country` is where those counted were made. Asked for both (`kind=all`), the films and
/// the shows of each stretch added up, with each kind's own numbers beside the sum (`of`: `movie` and `show`, each
/// with `own` and `tmdb`); where TMDB could be asked about one kind only, that kind's count with the note.
pub async fn counts(State(app): State<AppState>, Query(q): Query<CountsQuery>) -> Result<Json<Value>> {
    let ranges = ranges(&q.ranges)?;
    let filters = q.filters;
    let kinds = filters.kinds();
    // A kind at a time; of both, each stretch's films and shows are added up, and told apart beside the sum.
    let mut each: Vec<(Kind, Vec<i64>, Vec<Option<i64>>)> = Vec::new();
    let mut note = None;
    for &of in kinds {
        let f = filters.only(of);
        let own = blocking(|| -> Result<Vec<i64>> {
            let genres = own_genres(&app, &f);
            Ok(own_counts(&*app.db.get()?, &ranges, &f, genres)?)
        })?;
        let (app2, asked) = (app.clone(), ranges.clone());
        let (tmdb, said) = tokio::task::spawn_blocking(move || tmdb_counts(&app2, &asked, &f)).await?;
        each.push((of, own, tmdb));
        note = note.or(said);
    }
    let counts: Vec<Value> = ranges
        .iter()
        .enumerate()
        .map(|(n, (from, to))| {
            let own: i64 = each.iter().map(|(_, own, _)| own[n]).sum();
            let tmdb = each.iter().fold(None, |sum, (_, _, tmdb)| together(sum, tmdb[n]));
            let mut count = json!({ "from": from, "to": to, "own": own, "tmdb": tmdb });
            if each.len() > 1 {
                count["of"] =
                    each.iter().map(|(of, own, tmdb)| (word_of(*of).to_string(), json!({ "own": own[n], "tmdb": tmdb[n] }))).collect();
            }
            count
        })
        .collect();
    Ok(Json(json!({ "kind": word_of_all(kinds), "counts": counts, "tmdb_note": note, "country": filters.dates_of() })))
}

/// What the genres are asked of: shows with `kind=show`, films and shows with `kind=all`, films without it.
#[derive(Deserialize, Default)]
pub struct GenresQuery {
    #[serde(default)]
    kind: Option<String>,
    /// A genre chosen already, perhaps under another kind: the answer says which of its own stands for it.
    #[serde(default)]
    genre: Option<String>,
}

/// A genre's name as a list shows it: TMDB writes some languages' in small letters throughout.
fn capitalised(name: &str) -> String {
    let mut letters = name.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => String::new(),
    }
}

/// `GET /calendar/genres`: the genres the calendar can be narrowed to, as TMDB names them in the library's language,
/// by name: `id` (what `genre=` takes) and `name`. Of films without `kind`, of shows with `kind=show`. With
/// `kind=all`, the films' genres and those shows alone have (a genre shows join, such as action with adventure, is
/// reached by either of its halves). `genres` is empty, with `tmdb_note`, where TMDB cannot be asked.
///
/// Any of these numbers may be asked of any kind: the calendar reads it as that kind has it (`genre_of`). With
/// `genre=`, a number chosen before (under another kind, perhaps), `chosen` is the one of this list that stands for
/// it, `null` where these kinds have no such genre: what a chooser shows after the kind was changed.
pub async fn genres(State(app): State<AppState>, Query(q): Query<GenresQuery>) -> Result<Json<Value>> {
    let kinds = kinds_of(q.kind.as_deref());
    let asked = Filters { genre: q.genre, ..Default::default() }.genre();
    let app2 = app.clone();
    let (mut list, note) = tokio::task::spawn_blocking(move || {
        let lang = language(&app2);
        let mut list: Vec<(i64, String)> = Vec::new();
        let mut note = None;
        for &of in kinds {
            match genre_list(&app2, of, &lang) {
                Ok(theirs) => {
                    for (id, name) in theirs {
                        // Of both: what films have under the same number, or as a half of a joined one, is there already.
                        let had = kinds.len() > 1
                            && of == Kind::Tv
                            && (list.iter().any(|(had, _)| *had == id) || genre_of(Kind::Movie, id) != [id]);
                        if !had {
                            list.push((id, name));
                        }
                    }
                }
                Err(e) => note = Some(e.message()),
            }
        }
        (list, note)
    })
    .await?;
    list.sort_by_cached_key(|(_, name)| crate::util::search_key(&[Some(name)]));
    let genres: Vec<Value> = list.iter().map(|(id, name)| json!({ "id": id, "name": capitalised(name) })).collect();
    let chosen = asked.and_then(|genre| chosen_in(&list, kinds, genre));
    Ok(Json(json!({ "kind": word_of_all(kinds), "genres": genres, "chosen": chosen, "tmdb_note": note })))
}

#[derive(Deserialize)]
pub struct FilmsQuery {
    from: String,
    to: String,
    #[serde(flatten)]
    filters: Filters,
}

#[derive(Deserialize)]
pub struct PinFilm {
    tmdb: i64,
    /// As the calendar names it, and the day it came out there: for a title TMDB does not answer for at once.
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    date: Option<String>,
    /// `show` to pin a show; a film without it.
    #[serde(default)]
    kind: Option<String>,
}

/// `POST /calendar/wanted`: pins a film of the calendar the library does not have, so that it opens like one of the
/// library's: TMDB's details, artwork and cast, and its trailers, extras and theme music fetched at once (see
/// `wanted`). Answers its title's `item`; a film the library has already is answered with that one (`created: false`).
/// With `"kind": "show"`, a show, pinned among the shows.
pub async fn pin_film(State(app): State<AppState>, Extension(who): Extension<Who>, Json(b): Json<PinFilm>) -> Result<Json<Value>> {
    who.not_a_guest()?;
    let app2 = app.clone();
    let of = kind_of(b.kind.as_deref());
    let out =
        tokio::task::spawn_blocking(move || crate::wanted::pin(&app2, of, b.tmdb, b.title.as_deref().unwrap_or(""), b.date.as_deref()))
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

/// One kind's titles of a stretch as TMDB has them, the best known first, and how many it knows in all: someone's, or
/// a title's, from their list (`listed_films`), and otherwise the first pages of all TMDB lists for the stretch, kept
/// a while. `f` is of one kind (`Filters::only`).
fn stretch_titles(app: &AppState, f: &Filters, from: &str, to: &str, lang: &str) -> Result<(Vec<Value>, Option<i64>)> {
    if f.listed() {
        // Someone's films, or a title's: those of the stretch, the best known first.
        let list = listed_titles(app, f, lang)?;
        let mut films: Vec<Value> = in_stretch(&list, from, to).cloned().collect();
        let total = films.len() as i64;
        films.sort_by_key(|v| std::cmp::Reverse(v["vote_count"].as_i64().unwrap_or(0)));
        films.truncate(MOST_LISTED);
        return Ok((films, Some(total)));
    }
    if !has_genre(app, f) {
        return Ok((Vec::new(), Some(0)));
    }
    let region = f.region();
    let genres = f.with_genres();
    let key = format!("films:{from}:{to}:{lang}:{}", f.key());
    let answer = match kept(&key) {
        Some(v) => v,
        None => {
            let tmdb = Tmdb::from_settings(&app.cfg, &app.db)?.in_language(lang);
            let mut list: Vec<Value> = Vec::new();
            let mut total = None;
            for page in 1..=FILM_PAGES {
                let v = stretch_of(&tmdb, f.of(), from, to, region.as_deref(), genres.as_deref(), page)?;
                total = total.or(v["total_results"].as_i64());
                let results = v["results"].as_array().cloned().unwrap_or_default();
                let last = results.is_empty() || v["total_pages"].as_u64().unwrap_or(1) <= u64::from(page);
                list.extend(results);
                if last {
                    break;
                }
            }
            let v = json!({ "results": list, "total": total });
            keep(key, to, v.clone());
            v
        }
    };
    Ok((answer["results"].as_array().cloned().unwrap_or_default(), answer["total"].as_i64()))
}

/// The films of a stretch: the library's own (`own`, in the order they came out) and TMDB's best known
/// (`films`, each with the library's title where the library has it), with how many TMDB knows in all. Asked for
/// shows (`kind=show`), the shows that first aired in it, told the same way; `kind` says which the answer is of.
/// Asked for both (`kind=all`), the films and the shows together, the best known of either first: every title of
/// `films` says its own `kind`, as the library's do, and `count` is of both, with each kind's own beside it
/// (`counts`: `movie` and `show`).
pub async fn films(State(app): State<AppState>, Extension(who): Extension<Who>, Query(q): Query<FilmsQuery>) -> Result<Json<Value>> {
    let (from, to) = match (day(&q.from), day(&q.to)) {
        (Some(from), Some(to)) if from <= to => (from, to),
        _ => return Err(AppError::bad("from and to are days, YYYY-MM-DD, the first not after the second")),
    };
    let filters = q.filters;
    let kinds = filters.kinds();
    let own = blocking(|| -> Result<Vec<model::ItemSummary>> {
        let genres = own_genres(&app, &filters);
        let c = app.db.get()?;
        let [actor, director, like, genres] = filters.own_args(genres);
        let either: Vec<String> = kinds.iter().map(|&of| format!("({})", own_condition(of))).collect();
        Ok(model::select_items(
            &c,
            &format!("WHERE ({}) ORDER BY COALESCE(i.release_date, printf('%04d-12-31', i.year)), i.sort_title", either.join(" OR ")),
            &[from.clone().into(), to.clone().into(), actor, director, like, genres],
        )?)
    })?;
    let (app2, f, t, filters2) = (app.clone(), from.clone(), to.clone(), filters.clone());
    // A kind at a time, as for that kind alone. Of both, what one kind could not be asked is said, and the other stays.
    let (mut list, totals, note) = tokio::task::spawn_blocking(move || {
        let lang = language(&app2);
        let mut list: Vec<(Kind, Value)> = Vec::new();
        let (mut totals, mut note) = (Vec::new(), None);
        for &of in kinds {
            match stretch_titles(&app2, &filters2.only(of), &f, &t, &lang) {
                Ok((titles, count)) => {
                    list.extend(titles.into_iter().map(|title| (of, title)));
                    totals.push((of, count));
                }
                Err(e) => {
                    totals.push((of, None));
                    note = Some(e.message());
                }
            }
        }
        (list, totals, note)
    })
    .await?;
    let total = totals.iter().fold(None, |sum, (_, count)| together(sum, *count));
    if kinds.len() > 1 {
        // Together, the best known of either first, as each kind's own list goes: by TMDB's own measure of it where
        // the stretch is all TMDB knows, and by how many rated it where it is someone's list, or a title's.
        if filters.listed() {
            list.sort_by_key(|(_, v)| std::cmp::Reverse(v["vote_count"].as_i64().unwrap_or(0)));
        } else {
            let known = |v: &Value| v["popularity"].as_f64().unwrap_or(0.0);
            list.sort_by(|(_, a), (_, b)| known(b).partial_cmp(&known(a)).unwrap_or(std::cmp::Ordering::Equal));
        }
    }
    // Which of TMDB's films the library has, or has pinned: those open their page. A pinned film is not the library's
    // own: it stays among TMDB's, marked as pinned. (TMDB counts its films and its shows apart, so each kind is asked
    // about by itself.)
    let mut mine: HashMap<(&'static str, i64), (i64, bool)> = HashMap::new();
    for &of in kinds {
        let ids: Vec<i64> = list.iter().filter(|(kind, _)| *kind == of).filter_map(|(_, f)| f["id"].as_i64()).collect();
        let found = blocking(|| -> Result<Vec<(i64, (i64, bool))>> {
            let c = app.db.get()?;
            let mut stmt = c.prepare(&format!(
                "SELECT i.tmdb_id, i.id, i.wanted FROM items i
                 WHERE i.kind='{}' AND i.hidden=0 AND {} AND i.tmdb_id IN (SELECT value FROM json_each(?1))
                 ORDER BY i.wanted DESC",
                word_of(of),
                model::not_a_copy("i")
            ))?;
            let rows = stmt.query_map([serde_json::to_string(&ids).unwrap_or_default()], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })?;
        // A film the library has for real wins over its pin: later rows replace earlier ones.
        mine.extend(found.into_iter().map(|(tmdb, title)| ((word_of(of), tmdb), title)));
    }
    let text = |v: &Value| v.as_str().map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
    let films: Vec<Value> = list
        .iter()
        .filter_map(|(of, f)| {
            let id = f["id"].as_i64()?;
            let mine = mine.get(&(word_of(*of), id));
            Some(json!({
                "kind": word_of(*of),
                "tmdb": id,
                "title": text(&f["title"]).or_else(|| text(&f["original_title"]))?,
                "original_title": text(&f["original_title"]),
                "date": text(&f["release_date"]),
                "overview": text(&f["overview"]),
                "rating": f["vote_average"].as_f64().filter(|r| *r > 0.0),
                "votes": f["vote_count"].as_i64().unwrap_or(0),
                "poster": f["poster_path"].as_str().filter(|p| crate::tmdb::valid_image_path(p))
                    .map(|p| format!("/api/v1/calendar/picture?path={}", crate::util::url_encode(p))),
                "item": mine.map(|(item, _)| item),
                "pinned": mine.is_some_and(|(_, pinned)| *pinned),
            }))
        })
        .collect();
    let mut answer = json!({
        "kind": word_of_all(kinds),
        "from": from, "to": to, "own": own, "films": films, "count": total, "tmdb_note": note, "country": filters.dates_of(),
        // Whoever may watch may pin one of these films, but a guest's phone, and where nothing may be fetched (offline, or
        // the public demo). Said of the films among them: a client from before shows could be pinned asks for a pin
        // without saying of what, and would get the film of a show's number.
        "can_pin": kinds.contains(&Kind::Movie) && !app.cfg.offline && !who.is_guest(),
        // And one of these shows, where there is a library of shows to pin it in.
        "can_pin_shows": kinds.contains(&Kind::Tv) && may_pin_shows(&app, &who)?,
    });
    if totals.len() > 1 {
        answer["counts"] = totals.iter().map(|(of, count)| (word_of(*of).to_string(), json!(count))).collect();
    }
    Ok(Json(answer))
}

/// Whether this visitor may pin a show: whoever may pin a film, where there is a library of shows for it.
fn may_pin_shows(app: &AppState, who: &Who) -> Result<bool> {
    if app.cfg.offline || who.is_guest() {
        return Ok(false);
    }
    blocking(|| -> Result<bool> {
        Ok(app.db.get()?.query_row("SELECT EXISTS (SELECT 1 FROM libraries WHERE kind='shows')", [], |r| r.get(0))?)
    })
}

#[derive(Deserialize)]
pub struct PeopleQuery {
    #[serde(default)]
    q: String,
    /// `actor` or `director`: who is wanted, and listed first.
    #[serde(default)]
    role: Option<String>,
    /// `show` where the calendar is of shows: the library's shows are counted, not its films. `all` where it is of
    /// both: the library's films and shows are counted together.
    #[serde(default)]
    kind: Option<String>,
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
    // Of a show, whoever created it counts with whoever directed it, as on the calendar itself.
    let theirs: Vec<String> = kinds_of(q.kind.as_deref())
        .iter()
        .map(|&of| {
            let roles = match (of, role) {
                (Kind::Tv, "director") => "cr.role IN ('director', 'creator')",
                (_, "director") => "cr.role='director'",
                _ => "cr.role='actor'",
            };
            format!("(i.kind='{}' AND {roles})", word_of(of))
        })
        .collect();
    let theirs = theirs.join(" OR ");
    let like = format!("%{}%", like_escape(&crate::util::search_key(&[Some(&words)])));
    let mine: Vec<Value> = blocking(|| -> Result<Vec<Value>> {
        let c = app.db.get()?;
        let mut stmt = c.prepare(&format!(
            "SELECT pe.tmdb_id, MIN(pe.name), MAX(pe.id * (pe.image IS NOT NULL)), COUNT(DISTINCT cr.item_id)
               FROM people pe JOIN credits cr ON cr.person_id=pe.id JOIN items i ON i.id=cr.item_id
              WHERE pe.tmdb_id IS NOT NULL AND ({theirs}) AND kt_fold(pe.name) LIKE ?1 ESCAPE '\\'
                AND i.hidden=0 AND {}
              GROUP BY pe.tmdb_id ORDER BY COUNT(DISTINCT cr.item_id) DESC, MAX(pe.popularity) DESC LIMIT 8",
            model::not_a_copy("i")
        ))?;
        let rows = stmt.query_map(params![like], |r| {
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
/// and rating, its poster and backdrop, who directed it and the first of its cast. Of a show
/// (`Tmdb::show_at_a_glance`) the same, with the day it first aired, an episode's length, who created it
/// (`creators`, where a film has `directors`), how many seasons and episodes it has, and who shows it (`networks`).
fn glance(details: &Value, of: Kind) -> Value {
    let named;
    let details = match of {
        Kind::Movie => details,
        Kind::Tv => {
            let mut show = details.clone();
            as_film(&mut show);
            named = show;
            &named
        }
    };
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
        .filter(|c| of == Kind::Movie && c["job"].as_str() == Some("Director"))
        .filter_map(|c| text(&c["name"]))
        .take(3)
        .collect();
    let names = |v: &Value| list(v).iter().filter_map(|c| text(&c["name"])).take(3).collect::<Vec<_>>();
    let (runtime, certification) = match of {
        Kind::Movie => (&details["runtime"], crate::tmdb::movie_certification(details)),
        Kind::Tv => (&details["episode_run_time"][0], crate::tmdb::tv_certification(details)),
    };
    let cast: Vec<Value> = list(&details["credits"]["cast"])
        .iter()
        .filter_map(|c| {
            Some(json!({ "name": text(&c["name"])?, "character": text(&c["character"]), "picture": picture(&c["profile_path"], "w185") }))
        })
        .take(8)
        .collect();
    let title = text(&details["title"]).or_else(|| text(&details["original_title"]));
    json!({
        "kind": word_of(of),
        "tmdb": details["id"].as_i64(),
        "original_title": text(&details["original_title"]).filter(|o| Some(o) != title.as_ref()),
        "title": title,
        "tagline": or_english("tagline"),
        "overview": or_english("overview"),
        "date": text(&details["release_date"]),
        "runtime": runtime.as_i64().filter(|minutes| *minutes > 0),
        "genres": list(&details["genres"]).iter().filter_map(|g| text(&g["name"])).collect::<Vec<_>>(),
        "rating": details["vote_average"].as_f64().filter(|r| *r > 0.0),
        "votes": details["vote_count"].as_i64().unwrap_or(0),
        "certification": certification,
        "poster": picture(&details["poster_path"], "w342"),
        "backdrop": picture(&details["backdrop_path"], "w780"),
        "directors": directors,
        "creators": if of == Kind::Tv { names(&details["created_by"]) } else { Vec::new() },
        "seasons": details["number_of_seasons"].as_i64().filter(|n| of == Kind::Tv && *n > 0),
        "episodes": details["number_of_episodes"].as_i64().filter(|n| of == Kind::Tv && *n > 0),
        "networks": if of == Kind::Tv { names(&details["networks"]) } else { Vec::new() },
        "cast": cast,
    })
}

/// What is said of a film rated for older than the adult PIN lets through, in place of its trailer.
const ASKS_FOR_PIN: &str = "This film asks for the PIN: pin it, and its trailer plays from its page.";
/// The same of a show, which is not pinned.
const SHOW_ASKS_FOR_PIN: &str = "This show asks for the PIN, so its trailer does not play here.";

/// What is said in place of a trailer that the adult PIN holds back.
fn asks_for_pin_text(of: Kind) -> &'static str {
    match of {
        Kind::Movie => ASKS_FOR_PIN,
        Kind::Tv => SHOW_ASKS_FOR_PIN,
    }
}

/// TMDB's answer about one film (`Tmdb::film_at_a_glance`) or one show (`Tmdb::show_at_a_glance`) in a language,
/// kept for a day. Blocking.
fn film_details(app: &AppState, of: Kind, tmdb: i64, lang: &str) -> Result<Value> {
    let key = format!("{}:{tmdb}:{lang}", if of == Kind::Tv { "show" } else { "film" });
    if let Some(v) = kept(&key) {
        return Ok(v);
    }
    let asked = Tmdb::from_settings(&app.cfg, &app.db)?.in_language(lang);
    let v = match of {
        Kind::Movie => asked.film_at_a_glance(tmdb)?,
        Kind::Tv => asked.show_at_a_glance(tmdb)?,
    };
    keep(key, "9999-12-31", v.clone());
    Ok(v)
}

/// Whether a film the library does not have is rated for older than the adult PIN lets through (`limit`: its age, or
/// none while no PIN is set). Nothing of such a film plays before it is pinned: pinned, its page asks for the PIN.
/// A show goes by its own rating (TV-14, TV-MA), and plays nothing here at all.
fn rated_past(limit: Option<u8>, details: &Value, of: Kind) -> bool {
    let rated = match of {
        Kind::Movie => crate::tmdb::movie_certification(details),
        Kind::Tv => crate::tmdb::tv_certification(details),
    };
    limit.is_some_and(|limit| crate::pin::locks(limit, rated.as_deref(), false, None, false))
}

/// What a look at one title is of: `kind=show` for a show, a film without it.
#[derive(Deserialize, Default)]
pub struct OneQuery {
    #[serde(default)]
    kind: Option<String>,
}

/// `GET /calendar/films/{tmdb}`: one film TMDB knows, for a look at it before it is pinned. What TMDB tells about it
/// (see `glance`); `item` and `pinned` where the library has it, or has it pinned, already; `can_pin`; and its
/// `trailer`, which the server starts pulling the moment the film is asked for, for whoever may pin: `state` is
/// `queued`, `running` (with `percent`), `ready` (with `url`, the trailer itself), `failed` (with `why`), or `none`
/// where TMDB lists no trailer, nothing can be pulled or the film is rated for older than the adult PIN lets through
/// (`why` says so), or the library has the film. Asked again, it says how far the trailer is; TMDB's answer is kept
/// for a day. With `kind=show` the same of a show TMDB knows: its trailer is pulled for whoever may pin a film;
/// `can_pin` is false (it is said of films), and `can_pin_shows` says whether the show may be pinned, which takes a
/// library of shows to pin it in.
pub async fn film(
    State(app): State<AppState>,
    Extension(who): Extension<Who>,
    Path(tmdb): Path<i64>,
    Query(one): Query<OneQuery>,
) -> Result<Json<Value>> {
    let downloader = app.probed_tools().await.ytdlp.is_some();
    let of = kind_of(one.kind.as_deref());
    // Whoever may pin a film may have a trailer pulled for a look, at a film or at a show.
    let may_pull = !app.cfg.offline && !who.is_guest();
    let may_pin = may_pull && of == Kind::Movie;
    let may_pin_show = of == Kind::Tv && may_pin_shows(&app, &who)?;
    let out = tokio::task::spawn_blocking(move || -> Result<Value> {
        let lang = language(&app);
        let details = film_details(&app, of, tmdb, &lang)?;
        let mut out = glance(&details, of);
        // The library's own title of it, where it has the film or has it pinned; the film itself before its pin.
        let mine: Option<(i64, bool)> = {
            let c = app.db.get()?;
            let found = c.query_row(
                &format!(
                    "SELECT i.id, i.wanted FROM items i WHERE i.kind='{}' AND i.hidden=0 AND {} AND i.tmdb_id=?1 ORDER BY i.wanted, i.id LIMIT 1",
                    word_of(of),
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
        out["can_pin_shows"] = json!(may_pin_show);
        // Its trailer: the best TMDB lists, as a pin would get first. Pulled for whoever may pin a film the library lacks.
        let trailer = crate::pull::video_refs(&details["videos"], &lang).into_iter().find(|v| v.extra_type == "trailer");
        // A film rated for older than the adult PIN lets through plays nothing here: once pinned, its page asks for the PIN.
        let asks_for_pin = rated_past(crate::pin::limit(), &details, of);
        // Whether TMDB lists a trailer at all: said where none is offered, so that "none" can be told from "not for you".
        let listed = trailer.is_some();
        out["trailer"] = match trailer {
            Some(_) if may_pull && mine.is_none() && asks_for_pin => {
                json!({ "state": "none", "why": asks_for_pin_text(of) })
            }
            Some(video) if may_pull && mine.is_none() && downloader => {
                let title = out["title"].as_str().unwrap_or_default().to_string();
                match app.pull.look_at(look_of(of, tmdb), &title, &video) {
                    Ok(look) => json!({
                        "state": look.state, "percent": look.percent, "name": look.name, "why": look.error,
                        "url": (look.state == "ready").then(|| format!(
                            "/api/v1/calendar/films/{tmdb}/trailer?v={}{}",
                            crate::util::url_encode(&look.key),
                            if of == Kind::Tv { "&kind=show" } else { "" }
                        )),
                    }),
                    Err(e) => json!({ "state": "none", "why": e.message() }),
                }
            }
            Some(_) if may_pull && mine.is_none() => json!({ "state": "none", "why": "yt-dlp is not installed on the server, so no videos can be pulled" }),
            _ => json!({ "state": "none", "listed": listed }),
        };
        Ok(out)
    })
    .await??;
    Ok(Json(out))
}

/// `GET /calendar/films/{tmdb}/trailer`: the trailer pulled for a look at the film, once its `state` is `ready`.
/// Refused (403) for a film rated for older than the adult PIN lets through, as `film` would not offer it: a PIN may
/// have been set, or its age lowered, since the trailer came down.
pub async fn film_trailer(
    State(app): State<AppState>,
    Path(tmdb): Path<i64>,
    Query(one): Query<OneQuery>,
    req: Request,
) -> Result<Response> {
    let path = look_trailer(&app, kind_of(one.kind.as_deref()), tmdb).await?;
    Ok(super::play::serve_path(&path, Some("video/mp4"), req, "private, max-age=600").await)
}

/// The trailer pulled for a look at a title, by the rule it is played by: there once the title was looked at, and
/// never of a title rated past what the adult PIN lets through.
async fn look_trailer(app: &AppState, of: Kind, tmdb: i64) -> Result<std::path::PathBuf> {
    let path = app
        .pull
        .look_file(look_of(of, tmdb))
        .ok_or_else(|| AppError::not_found("no trailer of this title is here; ask for the title first"))?;
    if let Some(limit) = crate::pin::limit() {
        let app = app.clone();
        let locked = tokio::task::spawn_blocking(move || -> Result<bool> {
            Ok(rated_past(Some(limit), &film_details(&app, of, tmdb, &language(&app))?, of))
        })
        .await??;
        if locked {
            return Err(AppError::Forbidden(asks_for_pin_text(of).into()));
        }
    }
    Ok(path)
}

/// That trailer for a television: its file, what TMDB calls it, and the title it is of where that is known without
/// asking anyone.
pub(super) async fn trailer_on_tv(app: &AppState, tmdb: i64, show: bool) -> Result<(std::path::PathBuf, String, Option<String>)> {
    let of = if show { Kind::Tv } else { Kind::Movie };
    let path = look_trailer(app, of, tmdb).await?;
    let (name, title) = app.pull.look_words(look_of(of, tmdb));
    let name = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| "Trailer".to_string());
    Ok(match title.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) {
        // The title first, as a television shows it, and what the video is under it.
        Some(title) => (path, title, Some(name)),
        None => (path, name, None),
    })
}

/// `DELETE /calendar/films/{tmdb}/trailer`: nobody looks at the film any more. Its trailer is not pulled where it
/// still waited for its turn; one that is coming down is left to finish, and is there for the next look.
pub async fn drop_trailer(
    State(app): State<AppState>,
    Extension(who): Extension<Who>,
    Path(tmdb): Path<i64>,
    Query(one): Query<OneQuery>,
) -> Result<Json<Value>> {
    who.not_a_guest()?;
    Ok(Json(json!({ "ok": true, "stopped": app.pull.look_away(look_of(kind_of(one.kind.as_deref()), tmdb)) })))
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
        let g = glance(&details, Kind::Movie);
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
        let bare = glance(&json!({ "id": 5, "original_title": "Only This", "runtime": 0, "vote_average": 0.0 }), Kind::Movie);
        assert_eq!((bare["title"].as_str(), bare["original_title"].as_str()), (Some("Only This"), None));
        assert!(bare["runtime"].is_null() && bare["rating"].is_null() && bare["overview"].is_null() && bare["cast"] == json!([]));
    }

    #[test]
    fn a_film_rated_past_the_adult_pin_plays_no_trailer_before_it_is_pinned() {
        let rated = |certification: &str| json!({ "release_dates": { "results": [{ "iso_3166_1": "US", "release_dates": [{ "certification": certification }] }] } });
        let film = Kind::Movie;
        // No PIN: nothing is held back, whatever the film is rated.
        assert!(!rated_past(None, &rated("NC-17"), film));
        // A PIN for anything past twelve: a film for thirteen and up asks for it, one for ten and up does not.
        assert!(rated_past(Some(12), &rated("PG-13"), film) && rated_past(Some(12), &rated("R"), film));
        assert!(!rated_past(Some(12), &rated("PG"), film) && !rated_past(Some(13), &rated("PG-13"), film));
        // A film nobody has rated yet, as most are before they come out, is not held back.
        assert!(!rated_past(Some(0), &rated(""), film) && !rated_past(Some(0), &json!({ "id": 5 }), film));
        // A show goes by its own rating, which TMDB keeps elsewhere than a film's.
        let show = |rating: &str| json!({ "content_ratings": { "results": [{ "iso_3166_1": "US", "rating": rating }] } });
        assert!(rated_past(Some(12), &show("TV-MA"), Kind::Tv) && rated_past(Some(12), &show("TV-14"), Kind::Tv));
        assert!(!rated_past(Some(12), &show("TV-PG"), Kind::Tv) && !rated_past(None, &show("TV-MA"), Kind::Tv));
        assert!(!rated_past(Some(12), &show("TV-MA"), film), "a film's rating is not looked for where a show keeps its own");
    }

    #[test]
    fn a_look_at_a_show_reads_what_tmdb_names_otherwise() {
        let details = json!({
            "id": 1399, "name": "Игра престолов", "original_name": "Game of Thrones", "overview": "Семь королевств.",
            "first_air_date": "2011-04-17", "episode_run_time": [57, 60], "runtime": 999, "vote_average": 8.46, "vote_count": 25000,
            "poster_path": "/got.jpg", "number_of_seasons": 8, "number_of_episodes": 73,
            "genres": [{ "id": 10765, "name": "НФ и Фэнтези" }],
            "created_by": [{ "id": 1, "name": "David Benioff" }, { "id": 2, "name": "D. B. Weiss" }],
            "networks": [{ "id": 49, "name": "HBO" }],
            "credits": {
                "cast": [{ "name": "Emilia Clarke", "character": "Daenerys", "profile_path": "/e.jpg" }],
                "crew": [{ "name": "Someone", "job": "Director" }],
            },
            "content_ratings": { "results": [{ "iso_3166_1": "DE", "rating": "16" }, { "iso_3166_1": "US", "rating": "TV-MA" }] },
            "release_dates": { "results": [{ "iso_3166_1": "US", "release_dates": [{ "certification": "PG" }] }] },
        });
        let g = glance(&details, Kind::Tv);
        assert_eq!((g["kind"].as_str(), g["tmdb"].as_i64()), (Some("show"), Some(1399)));
        assert_eq!((g["title"].as_str(), g["original_title"].as_str()), (Some("Игра престолов"), Some("Game of Thrones")));
        assert_eq!((g["date"].as_str(), g["runtime"].as_i64(), g["certification"].as_str()), (Some("2011-04-17"), Some(57), Some("TV-MA")));
        assert_eq!((g["seasons"].as_i64(), g["episodes"].as_i64()), (Some(8), Some(73)));
        assert_eq!(g["creators"], json!(["David Benioff", "D. B. Weiss"]));
        assert_eq!(g["networks"], json!(["HBO"]));
        assert_eq!(g["directors"], json!([]), "whoever directed an episode did not direct the show");
        assert_eq!(g["cast"][0]["name"].as_str(), Some("Emilia Clarke"));
        // The same answer read as a film's has none of a show's own, and a film says it is one.
        let film = glance(&json!({ "id": 5, "title": "A Film", "number_of_seasons": 3, "created_by": [{ "name": "X" }] }), Kind::Movie);
        assert_eq!(
            (film["kind"].as_str(), film["seasons"].is_null(), &film["creators"], &film["networks"]),
            (Some("movie"), true, &json!([]), &json!([]))
        );
        // A show as a list names it becomes what a film's entry is, and a film's entry is left as it is.
        let mut listed = json!({ "id": 7, "name": "Шоу", "original_name": "A Show", "first_air_date": "2027-01-09" });
        as_film(&mut listed);
        assert_eq!(
            (listed["title"].as_str(), listed["original_title"].as_str(), listed["release_date"].as_str()),
            (Some("Шоу"), Some("A Show"), Some("2027-01-09"))
        );
        let mut is_film = json!({ "id": 8, "title": "Kept", "name": "Not this", "release_date": "2020-02-02" });
        as_film(&mut is_film);
        assert_eq!((is_film["title"].as_str(), is_film["release_date"].as_str()), (Some("Kept"), Some("2020-02-02")));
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
        // Films unless shows are asked for; what is kept of shows is kept apart from what is kept of films.
        assert!(us.of() == Kind::Movie && read("kind=movie").of() == Kind::Movie && read("kind=nonsense").of() == Kind::Movie);
        let shows = read("kind=show&country=US");
        assert_eq!((shows.of(), shows.key().as_str(), shows.dates_of().as_deref()), (Kind::Tv, "shows:all:US", Some("US")));
        assert!(read("kind=tv").of() == Kind::Tv && read("kind=shows&actor=7").key() == "shows:list:7:0:");
        assert_eq!((look_of(Kind::Movie, 603), look_of(Kind::Tv, 603)), (603, -603), "a film and a show of one number are two looks");
        // Both together are asked a kind at a time: each kind's own filters, and so its own kept answers.
        let both = read("kind=all&country=US&actor=7");
        assert_eq!(both.kinds(), &[Kind::Movie, Kind::Tv]);
        assert_eq!((word_of_all(both.kinds()), word_of_all(shows.kinds()), word_of_all(us.kinds())), ("all", "show", "movie"));
        assert_eq!((both.only(Kind::Movie).key().as_str(), both.only(Kind::Tv).key().as_str()), ("list:7:0:", "shows:list:7:0:"));
        assert_eq!(both.only(Kind::Tv).region().as_deref(), Some("US"), "what narrows the calendar stays with each kind");
        assert!(
            read("kind=both").kinds().len() == 2 && read("kind=tv").kinds() == [Kind::Tv] && read("kind=nonsense").kinds() == [Kind::Movie]
        );
        assert_eq!(
            (together(Some(2), Some(3)), together(None, Some(3)), together(Some(2), None), together(None, None)),
            (Some(5), Some(3), Some(2), None)
        );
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
        let none = rusqlite::types::Value::Null;
        let counts = own_counts(&c, &stretches, &Filters::default(), none.clone()).unwrap();
        assert_eq!(counts, vec![1, 2, 0, 1], "a film without a day counts in its whole year only");

        // An actor's, a director's, a title's: the library's own narrowed down the same way.
        c.execute(
            "INSERT INTO people(id, name, tmdb_id) VALUES(1, 'Al Pacino', 1158), (2, 'Michael Mann', 638), (3, 'Аль Пачино', 1158)",
            [],
        )
        .unwrap();
        c.execute("INSERT INTO credits(item_id, person_id, role) VALUES(1, 1, 'actor'), (1, 2, 'director')", []).unwrap();
        let only = |f: Filters| own_counts(&c, &stretches, &f, none.clone()).unwrap();
        let text = |s: &str| Some(s.to_string());
        assert_eq!(only(Filters { actor: text("1158"), ..Default::default() }), vec![1, 1, 0, 0]);
        assert_eq!(only(Filters { director: text("638"), ..Default::default() }), vec![1, 1, 0, 0]);
        assert_eq!(only(Filters { director: text("1158"), ..Default::default() }), vec![0, 0, 0, 0], "an actor is no director");
        assert_eq!(only(Filters { q: text("toy"), ..Default::default() }), vec![0, 1, 0, 0]);
        assert_eq!(only(Filters { q: text("RA"), ..Default::default() }), vec![0, 0, 0, 1], "words of a title, in any case");
        assert_eq!(only(Filters { country: text("US"), ..Default::default() }), counts, "a country does not narrow the library's");

        // The calendar of shows counts the library's shows, by the day each first aired; a season is not a show.
        c.execute("INSERT INTO libraries(id, name, kind, created_at) VALUES(2, 'Shows', 'shows', 0)", []).unwrap();
        let titled = |id: i64, kind: &str, title: &str, year: i64, date: Option<&str>| {
            c.execute(
                "INSERT INTO items(id, library_id, kind, path, title, sort_title, search, year, release_date, added_at, updated_at)
                 VALUES(?1, 2, ?2, ?3, ?3, ?3, ?3, ?4, ?5, 0, 0)",
                params![id, kind, title, year, date],
            )
            .unwrap();
        };
        titled(10, "show", "Heat: The Series", 1995, Some("1995-12-20"));
        titled(11, "season", "Season 2", 1996, Some("1995-12-27"));
        titled(12, "show", "Old Show", 1985, None);
        c.execute("INSERT INTO credits(item_id, person_id, role) VALUES(10, 1, 'actor'), (10, 2, 'creator')", []).unwrap();
        let shows = |f: Filters| own_counts(&c, &stretches, &Filters { kind: text("show"), ..f }, none.clone()).unwrap();
        assert_eq!(shows(Filters::default()), vec![1, 1, 0, 1]);
        assert_eq!(shows(Filters { actor: text("1158"), ..Default::default() }), vec![1, 1, 0, 0]);
        assert_eq!(
            shows(Filters { director: text("638"), ..Default::default() }),
            vec![1, 1, 0, 0],
            "whoever created a show counts as its director"
        );
        assert_eq!(shows(Filters { q: text("old"), ..Default::default() }), vec![0, 0, 0, 1]);
        assert_eq!(only(Filters::default()), counts, "and the films are counted as before");

        // A genre: the library's own by what the genre is called, in the library's language or in English, whatever
        // the case; each kind by its own names for it.
        c.execute("INSERT INTO genres(item_id, name) VALUES(1, 'Crime'), (1, 'боевик'), (2, 'Animation'), (10, 'Action & Adventure')", [])
            .unwrap();
        let named = |names: &str| rusqlite::types::Value::Text(names.to_string());
        let action = named(r#"{"movie":["Action","Боевик"],"show":["Action & Adventure"]}"#);
        let genre = Filters { genre: text("28"), ..Default::default() };
        assert_eq!(
            own_counts(&c, &stretches, &genre, action.clone()).unwrap(),
            vec![1, 1, 0, 0],
            "Heat, by its Russian genre in another case"
        );
        let of_shows = Filters { kind: text("show"), genre: text("28"), ..Default::default() };
        assert_eq!(own_counts(&c, &stretches, &of_shows, action).unwrap(), vec![1, 1, 0, 0], "the show, by the joined genre's name");
        let cartoons = named(r#"{"movie":["Animation"],"show":["Animation"]}"#);
        assert_eq!(own_counts(&c, &stretches, &genre, cartoons.clone()).unwrap(), vec![0, 1, 0, 0]);
        assert_eq!(own_counts(&c, &stretches, &of_shows, cartoons).unwrap(), vec![0, 0, 0, 0], "no show of the library is a cartoon");
        let unknown = named(r#"{"movie":[],"show":[]}"#);
        assert_eq!(own_counts(&c, &stretches, &genre, unknown).unwrap(), vec![0, 0, 0, 0], "a genre nobody could name finds nothing");
    }

    #[test]
    fn a_genre_is_asked_of_each_kind_as_that_kind_numbers_it() {
        let read = |q: &str| -> Filters {
            let uri: axum::http::Uri = format!("http://kinoteka/?{q}").parse().unwrap();
            Query::<Filters>::try_from_uri(&uri).unwrap().0
        };
        // Numbered alike for both, joined for shows, and a kind's own.
        assert_eq!((genre_of(Kind::Movie, 35), genre_of(Kind::Tv, 35)), (vec![35], vec![35]));
        assert_eq!(
            (genre_of(Kind::Tv, 28), genre_of(Kind::Tv, 12), genre_of(Kind::Movie, 10759)),
            (vec![10759], vec![10759], vec![28, 12])
        );
        assert_eq!(
            (genre_of(Kind::Tv, 878), genre_of(Kind::Tv, 14), genre_of(Kind::Movie, 10765)),
            (vec![10765], vec![10765], vec![878, 14])
        );
        assert_eq!((genre_of(Kind::Tv, 10752), genre_of(Kind::Movie, 10768)), (vec![10768], vec![10752]));
        assert_eq!(
            (genre_of(Kind::Tv, 27), genre_of(Kind::Movie, 10764)),
            (vec![27], vec![10764]),
            "a genre one kind lacks keeps its number"
        );

        let action = read("genre=28&country=us");
        assert_eq!((action.genre(), action.with_genres().as_deref()), (Some(28), Some("28")));
        assert_eq!(action.only(Kind::Tv).with_genres().as_deref(), Some("10759"));
        assert_eq!(read("genre=10765&kind=all").only(Kind::Movie).with_genres().as_deref(), Some("878|14"));
        assert_eq!((action.key().as_str(), action.only(Kind::Tv).key().as_str()), ("all:US:genre:28", "shows:all:US:genre:10759"));
        assert_ne!(action.key(), read("country=us").key(), "a genre's answers are kept apart from the whole calendar's");
        for nothing in ["genre=", "genre=0", "genre=-3", "genre=drama", "country=us"] {
            let f = read(nothing);
            assert!(f.genre().is_none() && f.with_genres().is_none() && f.of_genre(&json!({ "id": 1 })), "{nothing}");
        }
        assert!(!action.listed(), "a genre alone is no list: TMDB is asked for the stretch's titles of the genre");

        // Someone's list keeps its name whatever genre is asked, and the genre is picked out of it.
        let theirs = read("actor=7&genre=28");
        assert_eq!(theirs.key(), read("actor=7").key());
        assert!(theirs.of_genre(&json!({ "id": 1, "genre_ids": [18, 28] })));
        assert!(!theirs.of_genre(&json!({ "id": 2, "genre_ids": [18] })));
        assert!(!theirs.of_genre(&json!({ "id": 3 })), "a title listed without genres is of none");
        let shows = theirs.only(Kind::Tv);
        assert!(shows.of_genre(&json!({ "id": 4, "genre_ids": [10759] })) && !shows.of_genre(&json!({ "id": 5, "genre_ids": [28] })));
        assert!(read("actor=7&genre=10759").of_genre(&json!({ "id": 6, "genre_ids": [12] })), "either half of a joined genre, of films");

        assert_eq!(
            (capitalised("боевик"), capitalised("Sci-Fi & Fantasy"), capitalised("")),
            ("Боевик".to_string(), "Sci-Fi & Fantasy".to_string(), String::new())
        );

        // What a chooser shows after the kind was changed: the genre itself, or what the new kinds know it as.
        let named = |ids: &[i64]| ids.iter().map(|id| (*id, format!("genre {id}"))).collect::<Vec<_>>();
        let (films, shows) = (named(&[28, 12, 35, 27, 878, 14, 10752]), named(&[10759, 35, 10762, 10765, 10768]));
        let both = named(&[28, 12, 35, 27, 878, 14, 10752, 10762]);
        assert_eq!(chosen_in(&films, &[Kind::Movie], 35), Some(35));
        assert_eq!(chosen_in(&shows, &[Kind::Tv], 28), Some(10759), "action, of shows, is action and adventure");
        assert_eq!(chosen_in(&shows, &[Kind::Tv], 14), Some(10765));
        assert_eq!(chosen_in(&films, &[Kind::Movie], 10759), Some(28), "a joined genre, of films, is its first half");
        assert_eq!(chosen_in(&both, &[Kind::Movie, Kind::Tv], 10768), Some(10752));
        assert_eq!(chosen_in(&both, &[Kind::Movie, Kind::Tv], 10762), Some(10762), "a genre of shows alone stays among both");
        assert_eq!(chosen_in(&shows, &[Kind::Tv], 27), None, "shows have no horror of their own");
        assert_eq!(chosen_in(&films, &[Kind::Movie], 10762), None);
        assert_eq!(chosen_in(&[], &[Kind::Movie], 28), None, "and a list that could not be read has none");
    }
}
