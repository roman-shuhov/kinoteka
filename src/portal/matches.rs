//! Which films TMDB knows are in the provider's library: what the release calendar opens online. A film is looked
//! up by its names when the calendar shows it, at most once a week, and a few at a time: the portal is asked no
//! more than what is on the screen needs. The calendar of shows asks the same of shows: those are looked for among
//! the provider's series, and kept apart from the films (TMDB counts its films and its shows apart, so what is
//! found out about a show is kept under its number below nought).

use super::{adult_shown, search};
use crate::api::App;
use crate::error::Result;
use crate::util::{norm_title, now, search_key};
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Map, Value};

/// How long what was found out about a film holds.
const AGAIN_AFTER: i64 = 7 * 86_400;
/// The most films looked up in the portal for one question; the others are said to be pending, for the next.
const MOST_LOOKUPS: usize = 6;

#[derive(Debug, Clone, Deserialize)]
pub struct Film {
    pub tmdb: i64,
    pub title: String,
    #[serde(default)]
    pub original_title: Option<String>,
    #[serde(default)]
    pub year: Option<i64>,
}

/// A name as names are compared: letters and digits only, in lower case, `ё` as `е`.
fn key(name: &str) -> String {
    norm_title(&search_key(&[Some(name)]))
}

/// The names a title of the portal goes by, as they are compared: without what stands in brackets (a year, a
/// quality), each of the names a slash puts side by side (`Брат / Brother`), letters and digits only.
pub fn names_of(title: &str) -> Vec<String> {
    let mut bare = String::with_capacity(title.len());
    let mut depth = 0i32;
    for c in title.chars() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = (depth - 1).max(0),
            _ if depth == 0 => bare.push(c),
            _ => {}
        }
    }
    bare.split(['/', '|']).map(key).filter(|n| !n.is_empty()).collect()
}

/// Whether a title the portal listed is this film: one of its names is one of the film's, and its year is the
/// film's, or a year off (a release here and there), or not said. For a show (`series`), a series of the portal's
/// by the same rule.
pub fn is_the_film(listed: &Value, film: &Film, series: bool) -> bool {
    if listed["kind"] != if series { "series" } else { "film" } {
        return false;
    }
    let wanted: Vec<String> =
        [Some(film.title.as_str()), film.original_title.as_deref()].into_iter().flatten().flat_map(names_of).collect();
    let names = names_of(listed["title"].as_str().unwrap_or(""));
    if !names.iter().any(|n| wanted.contains(n)) {
        return false;
    }
    match (listed["year"].as_i64(), film.year) {
        (Some(a), Some(b)) => (a - b).abs() <= 1,
        _ => true,
    }
}

/// Looks a film (or a show, among the series) up in the portal, under its title, then its original title.
fn look_up(app: &App, film: &Film, series: bool) -> Result<Option<i64>> {
    let mut asked: Vec<String> = Vec::new();
    for name in [Some(film.title.as_str()), film.original_title.as_deref()].into_iter().flatten() {
        let named = key(name);
        if named.is_empty() || asked.contains(&named) {
            continue;
        }
        asked.push(named);
        let answer = search(app, name)?;
        let shown = adult_shown(&app.db);
        if let Some(hit) = answer["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|i| shown || i["adult"] != json!(true))
            .find(|i| is_the_film(i, film, series))
        {
            return Ok(hit["id"].as_i64());
        }
    }
    Ok(None)
}

/// `POST /portal/match`: of these films, the ones the provider's library has, by TMDB's id, with the number its
/// page is opened by; and those still to be looked up, for a client to ask about again in a moment. With `series`,
/// these are shows, and the provider's series are what they are looked for among.
pub fn find(app: &App, films: &[Film], series: bool) -> Result<Value> {
    let at = now();
    // What is kept of a show is kept under its number below nought: a film may have the same one.
    let kept_as = |tmdb: i64| if series { -tmdb } else { tmdb };
    let mut found = Map::new();
    let mut pending = Vec::new();
    let mut lookups = 0;
    let mut error = Value::Null;
    for film in films.iter().take(120) {
        let kept: Option<(Option<i64>, i64)> = app
            .db
            .get()?
            .query_row("SELECT ref, checked_at FROM portal_matches WHERE tmdb=?1", [kept_as(film.tmdb)], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        if let Some((hit, when)) = kept.filter(|(_, when)| at - when < AGAIN_AFTER) {
            let _ = when;
            if let Some(hit) = hit {
                found.insert(film.tmdb.to_string(), json!(hit));
            }
            continue;
        }
        if lookups >= MOST_LOOKUPS || !error.is_null() {
            if error.is_null() {
                pending.push(film.tmdb);
            }
            continue;
        }
        lookups += 1;
        match look_up(app, film, series) {
            Ok(hit) => {
                app.db.get()?.execute(
                    "INSERT INTO portal_matches(tmdb, ref, checked_at) VALUES(?1, ?2, ?3)
                     ON CONFLICT(tmdb) DO UPDATE SET ref=excluded.ref, checked_at=excluded.checked_at",
                    params![kept_as(film.tmdb), hit, at],
                )?;
                if let Some(hit) = hit {
                    found.insert(film.tmdb.to_string(), json!(hit));
                }
            }
            // The portal could not be asked: nothing is written down, and nothing more is asked this time.
            Err(e) => error = json!(e.message()),
        }
    }
    Ok(json!({ "found": found, "pending": pending, "error": error }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_of_the_portal_is_a_film_by_one_of_its_names_and_its_year() {
        let brat = Film { tmdb: 1, title: "Брат".into(), original_title: Some("Brat".into()), year: Some(1997) };
        let listed = |title: &str, year: Option<i64>| json!({ "kind": "film", "title": title, "year": year });
        assert!(is_the_film(&listed("Брат", Some(1997)), &brat, false));
        assert!(is_the_film(&listed("Брат (1997) [HD]", Some(1998)), &brat, false));
        assert!(is_the_film(&listed("Брат / Brat", None), &brat, false));
        assert!(is_the_film(&listed("BRAT", Some(1997)), &brat, false));
        assert!(!is_the_film(&listed("Брат 2", Some(2000)), &brat, false));
        assert!(!is_the_film(&listed("Брат", Some(2005)), &brat, false));
        assert!(!is_the_film(&json!({ "kind": "series", "title": "Брат", "year": 1997 }), &brat, false));
        // A show is looked for among the series, and a film of its name is not it.
        assert!(is_the_film(&json!({ "kind": "series", "title": "Брат (сериал)", "year": 1998 }), &brat, true));
        assert!(!is_the_film(&listed("Брат", Some(1997)), &brat, true));
        assert!(!is_the_film(&json!({ "kind": "series", "title": "Брат", "year": 2005 }), &brat, true));
        assert_eq!(names_of("Ирония судьбы, или С лёгким паром! (1975)"), ["ирониясудьбыилислегкимпаром"]);
        assert!(is_the_film(
            &listed("Ёлки", Some(2010)),
            &Film { tmdb: 2, title: "Елки".into(), original_title: None, year: Some(2010) },
            false
        ));
    }
}
