//! The release calendar: how many films came out, or are still to come, in a stretch of time (TMDB's count, rough
//! for long stretches, and the library's own, exact), and which ones. TMDB is asked only while someone looks at the
//! calendar, never offline, and what it answers is kept a while.

use super::{blocking, AppState};
use crate::error::{AppError, Result};
use crate::model;
use crate::tmdb::Tmdb;
use crate::util::now;
use axum::extract::{Query, State};
use axum::response::{IntoResponse, Response};
use axum::Json;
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

/// The library's films that came out in a stretch: by the day they came out, or, for a film without one, by its year
/// where the stretch holds the whole year.
fn own_condition() -> String {
    format!(
        "i.kind='movie' AND i.hidden=0 AND {} AND (i.release_date BETWEEN ?1 AND ?2
           OR (i.release_date IS NULL AND i.year IS NOT NULL AND printf('%04d-01-01', i.year) >= ?1 AND printf('%04d-12-31', i.year) <= ?2))",
        model::not_a_copy("i")
    )
}

fn own_counts(conn: &Connection, ranges: &[(String, String)]) -> rusqlite::Result<Vec<i64>> {
    let mut stmt = conn.prepare(&format!("SELECT COUNT(*) FROM items i WHERE {}", own_condition()))?;
    ranges.iter().map(|(from, to)| stmt.query_row(params![from, to], |r| r.get(0))).collect()
}

/// The language TMDB names films in for this library.
fn language(app: &AppState) -> String {
    crate::lang::for_title(&crate::lang::stored(&app.db), "", "").tag
}

/// TMDB's count of each stretch, asked a few at a time, or why it could not be asked.
fn tmdb_counts(app: &AppState, ranges: &[(String, String)]) -> (Vec<Option<i64>>, Option<String>) {
    let tmdb = match Tmdb::from_settings(&app.cfg, &app.db) {
        Ok(t) => t,
        Err(e) => return (vec![None; ranges.len()], Some(e.message())),
    };
    let mut out: Vec<Option<i64>> = vec![None; ranges.len()];
    let mut note = None;
    let wanted: Vec<usize> = (0..ranges.len())
        .filter(|&n| {
            let (from, to) = &ranges[n];
            match kept(&format!("count:{from}:{to}")) {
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
                    let tmdb = &tmdb;
                    let (from, to) = &ranges[n];
                    scope.spawn(move || (n, tmdb.releases(from, to, 1)))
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
                        keep(format!("count:{from}:{to}"), to, json!(total));
                    }
                    out[n] = total;
                }
                Err(e) => note = Some(e.message()),
            }
        }
    }
    (out, note)
}

#[derive(Deserialize)]
pub struct CountsQuery {
    ranges: String,
}

/// How many films came out in each stretch asked: `tmdb`, TMDB's count (rough, and `null` where it could not be
/// asked), and `own`, the library's.
pub async fn counts(State(app): State<AppState>, Query(q): Query<CountsQuery>) -> Result<Json<Value>> {
    let ranges = ranges(&q.ranges)?;
    let own = blocking(|| -> Result<Vec<i64>> { Ok(own_counts(&*app.db.get()?, &ranges)?) })?;
    let (app2, asked) = (app.clone(), ranges.clone());
    let (tmdb, note) = tokio::task::spawn_blocking(move || tmdb_counts(&app2, &asked)).await?;
    let counts: Vec<Value> = ranges
        .iter()
        .zip(own.iter().zip(tmdb.iter()))
        .map(|((from, to), (own, tmdb))| json!({ "from": from, "to": to, "own": own, "tmdb": tmdb }))
        .collect();
    Ok(Json(json!({ "counts": counts, "tmdb_note": note })))
}

#[derive(Deserialize)]
pub struct FilmsQuery {
    from: String,
    to: String,
}

/// The films of a stretch: the library's own (`own`, in the order they came out) and TMDB's best known
/// (`films`, each with the library's title where the library has it), with how many TMDB knows in all.
pub async fn films(State(app): State<AppState>, Query(q): Query<FilmsQuery>) -> Result<Json<Value>> {
    let (from, to) = match (day(&q.from), day(&q.to)) {
        (Some(from), Some(to)) if from <= to => (from, to),
        _ => return Err(AppError::bad("from and to are days, YYYY-MM-DD, the first not after the second")),
    };
    let own = blocking(|| -> Result<Vec<model::ItemSummary>> {
        let c = app.db.get()?;
        Ok(model::select_items(
            &c,
            &format!(
                "WHERE {} ORDER BY COALESCE(i.release_date, printf('%04d-12-31', i.year)), i.sort_title",
                own_condition().replace("?1", "?").replace("?2", "?")
            ),
            &[from.clone().into(), to.clone().into(), from.clone().into(), to.clone().into()],
        )?)
    })?;
    let (app2, f, t) = (app.clone(), from.clone(), to.clone());
    let asked = tokio::task::spawn_blocking(move || -> Result<(Vec<Value>, Option<i64>)> {
        let lang = language(&app2);
        let key = format!("films:{f}:{t}:{lang}");
        let answer = match kept(&key) {
            Some(v) => v,
            None => {
                let tmdb = Tmdb::from_settings(&app2.cfg, &app2.db)?.in_language(&lang);
                let mut list: Vec<Value> = Vec::new();
                let mut total = None;
                for page in 1..=FILM_PAGES {
                    let v = tmdb.releases(&f, &t, page)?;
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
    // Which of TMDB's films the library has: those open their page.
    let ids: Vec<i64> = list.iter().filter_map(|f| f["id"].as_i64()).collect();
    let mine: HashMap<i64, i64> = blocking(|| -> Result<HashMap<i64, i64>> {
        let c = app.db.get()?;
        let mut stmt = c.prepare(&format!(
            "SELECT i.tmdb_id, i.id FROM items i WHERE i.kind='movie' AND i.hidden=0 AND {} AND i.tmdb_id IN (SELECT value FROM json_each(?1))",
            model::not_a_copy("i")
        ))?;
        let rows = stmt.query_map([serde_json::to_string(&ids).unwrap_or_default()], |r| Ok((r.get(0)?, r.get(1)?)))?;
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
                "item": mine.get(&id),
            }))
        })
        .collect();
    Ok(Json(json!({ "from": from, "to": to, "own": own, "films": films, "count": total, "tmdb_note": note })))
}

#[derive(Deserialize)]
pub struct PictureQuery {
    path: String,
}

/// A poster of a film the calendar lists, from TMDB through the server, kept in the cache folder once fetched.
pub async fn picture(State(app): State<AppState>, Query(q): Query<PictureQuery>) -> Result<Response> {
    if !crate::tmdb::valid_image_path(&q.path) || q.path.ends_with(".svg") {
        return Err(AppError::bad("not a picture TMDB names"));
    }
    let file = app.cfg.cache_dir().join("calendar").join(q.path.trim_start_matches('/'));
    let mime = if q.path.ends_with(".png") { "image/png" } else { "image/jpeg" };
    let bytes = tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
        if let Ok(bytes) = std::fs::read(&file) {
            return Ok(bytes);
        }
        let bytes = Tmdb::from_settings(&app.cfg, &app.db)?.image(&q.path, "w185")?;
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
    fn stretches_are_read_and_checked() {
        assert_eq!(ranges("2019-01-01..2019-01-31,2019-02-01..2019-02-28").unwrap().len(), 2);
        assert!(ranges("2019-02-01..2019-01-01").is_err(), "backwards");
        assert!(ranges("2019-13-01..2019-12-31").is_err(), "no such month");
        assert!(ranges("2019-1-1..2019-12-31").is_err(), "not a day as written");
        assert!(ranges("").is_err());
        assert_eq!(day(" 2026-12-14 ").as_deref(), Some("2026-12-14"));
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
        let counts = own_counts(
            &c,
            &[
                ("1995-12-01".into(), "1995-12-31".into()),
                ("1995-01-01".into(), "1995-12-31".into()),
                ("1985-01-01".into(), "1985-06-30".into()),
                ("1980-01-01".into(), "1989-12-31".into()),
            ],
        )
        .unwrap();
        assert_eq!(counts, vec![1, 2, 0, 1], "a film without a day counts in its whole year only");
    }
}
