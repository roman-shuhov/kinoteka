//! Opt-in metadata fetch from The Movie Database (TMDB).
//!
//! Nothing here runs unless a person presses "Fetch" on an item, a TMDB key
//! is there (their own from Settings, or one that came with this copy), and
//! the server is not in offline mode. Everything fetched is stored on disk,
//! so it keeps working without internet.
//!
//! Every request names a language. Which one is decided per title (see
//! `crate::lang`); TMDB then answers with the title, description, poster and
//! trailers it has in that language. What it lacks there comes back empty,
//! not in English, so the gaps are filled from English here.

use crate::config::{Config, VERSION};
use crate::db::Db;
use crate::error::{AppError, Result};
use serde_json::Value;
use std::io::Read;
use std::time::Duration;

#[derive(Clone)]
pub struct Tmdb {
    api: String,
    img: String,
    key: String,
    /// The key came with this copy, not from Settings; decides what a refusal says.
    builtin: bool,
    /// The language of every answer, as TMDB's tag: `ru-RU`.
    pub lang: String,
    agent: ureq::Agent,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Movie,
    Tv,
}

impl Kind {
    fn path(self) -> &'static str {
        match self {
            Kind::Movie => "movie",
            Kind::Tv => "tv",
        }
    }
}

impl Tmdb {
    pub fn from_settings(cfg: &Config, db: &Db) -> Result<Tmdb> {
        if cfg.offline {
            return Err(AppError::Forbidden("the server runs in offline mode, so nothing is fetched from the internet".into()));
        }
        // The key saved in Settings wins; without one, the key that came with this copy is used.
        let own = db.setting("tmdb.api_key").map(|k| k.trim().to_string()).filter(|k| !k.is_empty());
        let builtin = own.is_none();
        let key = own
            .or_else(|| cfg.tmdb_key.clone())
            .ok_or_else(|| AppError::bad("fetching is off: add a TMDB API key in Settings to enable the Fetch button"))?;
        Ok(Tmdb {
            api: cfg.tmdb_api.trim_end_matches('/').to_string(),
            img: cfg.tmdb_img.trim_end_matches('/').to_string(),
            key,
            builtin,
            lang: crate::lang::FALLBACK.to_string(),
            agent: ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout(Duration::from_secs(30)).build(),
        })
    }

    /// The same connection, answering in another language.
    pub fn in_language(mut self, tag: &str) -> Tmdb {
        self.lang = tag.to_string();
        self
    }

    /// Languages for artwork and trailers: the title's own, then English, then pictures without words.
    fn with_english(&self) -> String {
        match self.lang.split('-').next().unwrap_or("en") {
            "en" => "en,null".to_string(),
            short => format!("{short},en,null"),
        }
    }

    fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        let mut req = self
            .agent
            .get(&format!("{}{path}", self.api))
            .set("User-Agent", &format!("kinoteka/{VERSION}"))
            .set("Accept", "application/json");
        // Long keys are v4 read tokens (Bearer); short ones are classic v3 keys.
        if self.key.len() > 40 {
            req = req.set("Authorization", &format!("Bearer {}", self.key));
        } else {
            req = req.query("api_key", &self.key);
        }
        for (k, v) in query {
            req = req.query(k, v);
        }
        match req.call() {
            Ok(r) => Ok(r.into_json::<Value>().map_err(|e| AppError::unavailable(format!("TMDB sent an unreadable answer: {e}")))?),
            Err(ureq::Error::Status(401, _)) if self.builtin => {
                Err(AppError::bad("TMDB rejected the key that came with this copy; add a TMDB key of your own in Settings"))
            }
            Err(ureq::Error::Status(401, _)) => Err(AppError::bad("TMDB rejected the API key; check it in Settings")),
            Err(ureq::Error::Status(429, _)) => {
                Err(AppError::TooMany("TMDB is answering too many requests from this address right now; try again in a minute".into()))
            }
            Err(ureq::Error::Status(404, _)) => Err(AppError::not_found("TMDB has no such title")),
            Err(ureq::Error::Status(code, _)) => Err(AppError::unavailable(format!("TMDB answered with status {code}"))),
            // Never print the error itself: it quotes the URL, and the URL can hold the key.
            Err(e) => Err(AppError::unavailable(format!("could not reach TMDB ({})", crate::util::net_reason(&e)))),
        }
    }

    pub fn search(&self, kind: Kind, query: &str, year: Option<i32>) -> Result<Vec<Value>> {
        let year_s = year.map(|y| y.to_string());
        let mut q: Vec<(&str, &str)> = vec![("query", query), ("language", &self.lang), ("include_adult", "false")];
        if let Some(y) = &year_s {
            q.push((if kind == Kind::Movie { "year" } else { "first_air_date_year" }, y));
        }
        let mut res = self.get(&format!("/search/{}", kind.path()), &q)?;
        let mut list = res["results"].take().as_array().cloned().unwrap_or_default();
        if list.is_empty() && year.is_some() {
            // The year in a file name is often off by one; retry without it.
            q.pop();
            res = self.get(&format!("/search/{}", kind.path()), &q)?;
            list = res["results"].take().as_array().cloned().unwrap_or_default();
        }
        Ok(list)
    }

    pub fn find_by_imdb(&self, kind: Kind, imdb: &str) -> Result<Option<i64>> {
        let res = self.get(&format!("/find/{imdb}"), &[("external_source", "imdb_id")])?;
        let key = if kind == Kind::Movie { "movie_results" } else { "tv_results" };
        Ok(res[key].as_array().and_then(|a| a.first()).and_then(|m| m["id"].as_i64()))
    }

    pub fn details(&self, kind: Kind, id: i64) -> Result<Value> {
        let langs = self.with_english();
        // `translations` carries the text in every language TMDB has it in: the source for filling gaps.
        let extra = if kind == Kind::Movie {
            "credits,images,release_dates,external_ids,translations"
        } else {
            "credits,images,content_ratings,external_ids,translations"
        };
        self.get(
            &format!("/{}/{id}", kind.path()),
            &[("language", &self.lang), ("append_to_response", extra), ("include_image_language", &langs)],
        )
    }

    /// Trailers, featurettes and other clips TMDB knows for a title (links, not files).
    pub fn videos(&self, kind: Kind, id: i64) -> Result<Value> {
        let langs = self.with_english();
        self.get(&format!("/{}/{id}/videos", kind.path()), &[("language", &self.lang), ("include_video_language", &langs)])
    }

    /// A set of films (TMDB calls it a collection): its name, story, pictures and every film in it.
    pub fn collection(&self, id: i64) -> Result<Value> {
        self.get(&format!("/collection/{id}"), &[("language", &self.lang)])
    }

    /// A person: their life, every film they made or played in, and their portraits.
    pub fn person(&self, id: i64) -> Result<Value> {
        self.get(&format!("/person/{id}"), &[("language", &self.lang), ("append_to_response", "movie_credits,images")])
    }

    /// People of a name, the best known first.
    pub fn search_person(&self, name: &str) -> Result<Vec<Value>> {
        let mut res = self.get("/search/person", &[("query", name), ("language", &self.lang), ("include_adult", "false")])?;
        Ok(res["results"].take().as_array().cloned().unwrap_or_default())
    }

    /// Studios of a name, as TMDB lists them.
    pub fn search_company(&self, name: &str) -> Result<Vec<Value>> {
        let mut res = self.get("/search/company", &[("query", name)])?;
        Ok(res["results"].take().as_array().cloned().unwrap_or_default())
    }

    /// A studio: where it is, its story (in English: TMDB keeps no other), and its logo.
    pub fn company(&self, id: i64) -> Result<Value> {
        self.get(&format!("/company/{id}"), &[])
    }

    /// Every logo TMDB has for a studio.
    pub fn company_images(&self, id: i64) -> Result<Value> {
        self.get(&format!("/company/{id}/images"), &[])
    }

    /// A studio's films, the most voted on first: twenty to a page.
    pub fn company_films(&self, id: i64, page: u32) -> Result<Value> {
        let (company, page) = (id.to_string(), page.to_string());
        self.get(
            "/discover/movie",
            &[
                ("with_companies", &company),
                ("sort_by", "vote_count.desc"),
                ("language", &self.lang),
                ("include_adult", "false"),
                ("page", &page),
            ],
        )
    }

    /// The genres TMDB sorts films into, or shows: each with its number and its name in the language asked. It
    /// numbers the two apart where they differ.
    pub fn genres(&self, of: Kind) -> Result<Value> {
        let path = match of {
            Kind::Movie => "/genre/movie/list",
            Kind::Tv => "/genre/tv/list",
        };
        self.get(path, &[("language", &self.lang)])
    }

    /// Films that came out between two days, the best known first: by the day each first came out anywhere, or, for
    /// a country (its two-letter code), by the day it came out in that country's cinemas. With `genres` (TMDB's
    /// numbers, `|` between them), those of any of these genres alone.
    pub fn releases(&self, from: &str, to: &str, region: Option<&str>, genres: Option<&str>, page: u32) -> Result<Value> {
        let page = page.to_string();
        let since = years_before(from, RERELEASE_YEARS);
        let mut query: Vec<(&str, &str)> = vec![
            ("sort_by", "popularity.desc"),
            ("include_adult", "false"),
            ("include_video", "false"),
            ("language", &self.lang),
            ("page", &page),
        ];
        match region {
            Some(region) => {
                query.extend([("region", region), ("release_date.gte", from), ("release_date.lte", to), ("with_release_type", "2|3")]);
                // A film shown in the country's cinemas again years after it came out (an anniversary, a restored
                // print) did not come out then: one that first came out long before the stretch is left out.
                if let Some(since) = since.as_deref() {
                    query.push(("primary_release_date.gte", since));
                }
            }
            None => query.extend([("primary_release_date.gte", from), ("primary_release_date.lte", to)]),
        }
        if let Some(genres) = genres {
            query.push(("with_genres", genres));
        }
        self.get("/discover/movie", &query)
    }

    /// The films a person played in (`cast`) and worked on (`crew`, each with the job), with the day each first came out.
    pub fn person_films(&self, id: i64) -> Result<Value> {
        self.get(&format!("/person/{id}/movie_credits"), &[("language", &self.lang)])
    }

    /// Films whose title has these words, the best match first: twenty to a page.
    pub fn search_movies(&self, words: &str, page: u32) -> Result<Value> {
        let page = page.to_string();
        self.get("/search/movie", &[("query", words), ("include_adult", "false"), ("language", &self.lang), ("page", &page)])
    }

    /// A film for a look at it, in one answer: its own fields, who made it and plays in it, its trailers (in the
    /// language asked in, then English), how it is rated where, and its texts in other languages.
    pub fn film_at_a_glance(&self, id: i64) -> Result<Value> {
        let langs = self.with_english();
        self.get(
            &format!("/movie/{id}"),
            &[
                ("language", &self.lang),
                ("append_to_response", "credits,videos,release_dates,translations"),
                ("include_video_language", &langs),
            ],
        )
    }

    /// Shows that first aired between two days, the best known first: twenty to a page. For a country (its
    /// two-letter code), the shows made there: a show has no day of its own in each country, as a film has in each
    /// country's cinemas. With `genres` (TMDB's numbers for shows, `|` between them), those of any of these genres.
    pub fn premieres(&self, from: &str, to: &str, country: Option<&str>, genres: Option<&str>, page: u32) -> Result<Value> {
        let page = page.to_string();
        let mut query: Vec<(&str, &str)> = vec![
            ("sort_by", "popularity.desc"),
            ("include_adult", "false"),
            ("language", &self.lang),
            ("page", &page),
            ("first_air_date.gte", from),
            ("first_air_date.lte", to),
        ];
        if let Some(country) = country {
            query.push(("with_origin_country", country));
        }
        if let Some(genres) = genres {
            query.push(("with_genres", genres));
        }
        self.get("/discover/tv", &query)
    }

    /// The shows a person played in (`cast`) and worked on (`crew`, each with the job), with the day each first aired.
    pub fn person_shows(&self, id: i64) -> Result<Value> {
        self.get(&format!("/person/{id}/tv_credits"), &[("language", &self.lang)])
    }

    /// Shows whose name has these words, the best match first: twenty to a page.
    pub fn search_shows(&self, words: &str, page: u32) -> Result<Value> {
        let page = page.to_string();
        self.get("/search/tv", &[("query", words), ("include_adult", "false"), ("language", &self.lang), ("page", &page)])
    }

    /// A show for a look at it, in one answer, as `film_at_a_glance` is of a film: its own fields, who made it and
    /// plays in it, its trailers, how it is rated where, and its texts in other languages.
    pub fn show_at_a_glance(&self, id: i64) -> Result<Value> {
        let langs = self.with_english();
        self.get(
            &format!("/tv/{id}"),
            &[
                ("language", &self.lang),
                ("append_to_response", "credits,videos,content_ratings,translations"),
                ("include_video_language", &langs),
            ],
        )
    }

    /// A film's own fields alone: what studios made it, with TMDB's ids for them.
    pub fn movie(&self, id: i64) -> Result<Value> {
        self.get(&format!("/movie/{id}"), &[("language", &self.lang)])
    }

    pub fn season(&self, show: i64, season: i32) -> Result<Value> {
        self.get(&format!("/tv/{show}/season/{season}"), &[("language", &self.lang)])
    }

    /// Downloads one image. `path` comes from TMDB (`/abc.jpg`), `size` is one
    /// of its size names (`w500`, `original`…).
    pub fn image(&self, path: &str, size: &str) -> Result<Vec<u8>> {
        if !valid_image_path(path) || !size.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Err(AppError::bad("invalid image reference"));
        }
        let res = self
            .agent
            .get(&format!("{}/{size}{path}", self.img))
            .set("User-Agent", &format!("kinoteka/{VERSION}"))
            .call()
            .map_err(|e| AppError::unavailable(format!("could not download artwork ({})", crate::util::net_reason(&e))))?;
        let mut buf = Vec::new();
        res.into_reader().take(40 * 1024 * 1024).read_to_end(&mut buf)?;
        Ok(buf)
    }
}

/// The English text of a title, from the translations that came with its details.
pub fn english(details: &Value) -> Option<&Value> {
    let all = details["translations"]["translations"].as_array()?;
    let en = |t: &&Value| t["iso_639_1"].as_str() == Some("en");
    all.iter().find(|t| en(t) && t["iso_3166_1"].as_str() == Some("US")).or_else(|| all.iter().find(en)).map(|t| &t["data"])
}

fn text(v: &Value) -> Option<&str> {
    v.as_str().map(str::trim).filter(|t| !t.is_empty())
}

/// "Эпизод 3", "Episode 3", "Folge 3": the name TMDB makes up for an episode nobody has named in that language.
fn made_up_name(name: &str, number: i64) -> bool {
    let mut words = name.split_whitespace();
    match (words.next(), words.next(), words.next()) {
        (Some(word), Some(n), None) => word.chars().all(char::is_alphabetic) && n.trim_start_matches('#').parse::<i64>() == Ok(number),
        _ => false,
    }
}

/// How long after a film first came out a release of it in a country's cinemas can still be its coming out there,
/// rather than its being shown again: a festival's film reaches some countries a year or more after its premiere.
pub const RERELEASE_YEARS: i32 = 2;

/// The day some years before a day written `YYYY-MM-DD`; the 29th of February goes to the 28th.
pub fn years_before(day: &str, years: i32) -> Option<String> {
    let (year, rest) = day.split_once('-')?;
    let year: i32 = year.parse().ok()?;
    if rest.len() != 5 {
        return None;
    }
    let rest = if rest == "02-29" { "02-28" } else { rest };
    Some(format!("{:04}-{rest}", year - years))
}

/// Whether a season's episodes lack a name or a description in the language asked for.
pub fn season_has_gaps(season: &Value) -> bool {
    season["episodes"].as_array().is_some_and(|eps| {
        eps.iter().any(|e| {
            let number = e["episode_number"].as_i64().unwrap_or(-1);
            text(&e["overview"]).is_none() || text(&e["name"]).is_none_or(|n| made_up_name(n, number))
        })
    })
}

/// Fills what a season lacks in its language from the same season in English:
/// its own description, and each episode's name and description. Returns how
/// many pieces of text were filled in.
pub fn fill_season_gaps(season: &mut Value, english: &Value) -> usize {
    let mut filled = 0;
    if text(&season["overview"]).is_none() {
        if let Some(o) = text(&english["overview"]) {
            season["overview"] = Value::from(o);
            filled += 1;
        }
    }
    let Some(episodes) = season["episodes"].as_array_mut() else { return filled };
    for e in episodes {
        let Some(number) = e["episode_number"].as_i64() else { continue };
        let Some(en) = english["episodes"].as_array().and_then(|a| a.iter().find(|x| x["episode_number"].as_i64() == Some(number))) else {
            continue;
        };
        if text(&e["overview"]).is_none() {
            if let Some(o) = text(&en["overview"]) {
                e["overview"] = Value::from(o);
                filled += 1;
            }
        }
        if text(&e["name"]).is_none_or(|n| made_up_name(n, number)) {
            if let Some(n) = text(&en["name"]).filter(|n| !made_up_name(n, number)) {
                e["name"] = Value::from(n);
                filled += 1;
            }
        }
    }
    filled
}

pub fn valid_image_path(path: &str) -> bool {
    path.len() < 120
        && path.starts_with('/')
        && path[1..].chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-')
        && !path.contains("..")
        && [".jpg", ".jpeg", ".png", ".svg", ".webp"].iter().any(|e| path.ends_with(e))
}

/// US certification of a movie, or failing that any non-empty one.
pub fn movie_certification(details: &Value) -> Option<String> {
    let all = details["release_dates"]["results"].as_array()?;
    let pick = |country: Option<&str>| {
        all.iter()
            .filter(|r| country.is_none_or(|c| r["iso_3166_1"].as_str() == Some(c)))
            .flat_map(|r| r["release_dates"].as_array().cloned().unwrap_or_default())
            .find_map(|d| d["certification"].as_str().filter(|c| !c.is_empty()).map(str::to_string))
    };
    pick(Some("US")).or_else(|| pick(None))
}

pub fn tv_certification(details: &Value) -> Option<String> {
    let all = details["content_ratings"]["results"].as_array()?;
    let pick = |country: Option<&str>| {
        all.iter()
            .filter(|r| country.is_none_or(|c| r["iso_3166_1"].as_str() == Some(c)))
            .find_map(|r| r["rating"].as_str().filter(|c| !c.is_empty()).map(str::to_string))
    };
    pick(Some("US")).or_else(|| pick(None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_stretch_looks_back_two_years_for_films_that_first_came_out_before_it() {
        assert_eq!(years_before("2026-01-01", RERELEASE_YEARS).as_deref(), Some("2024-01-01"));
        assert_eq!(years_before("2024-02-29", 2).as_deref(), Some("2022-02-28"));
        assert_eq!(years_before("2026-12-31", 2).as_deref(), Some("2024-12-31"));
        assert_eq!((years_before("2026", 2), years_before("x-01-01", 2), years_before("2026-1-1", 2)), (None, None, None));
    }

    #[test]
    fn image_paths_are_validated() {
        assert!(valid_image_path("/kqjL17yufvn9OVLyXYpvtyrFfak.jpg"));
        assert!(valid_image_path("/logo_1-2.png"));
        assert!(!valid_image_path("/../../etc/passwd"));
        assert!(!valid_image_path("/a/b.jpg"));
        assert!(!valid_image_path("http://evil/x.jpg"));
        assert!(!valid_image_path("/x.exe"));
        assert!(!valid_image_path("/x.jpg?y=1"));
    }

    #[test]
    fn english_fills_what_a_language_lacks() {
        let d = json!({ "overview": "", "translations": { "translations": [
            { "iso_639_1": "en", "iso_3166_1": "GB", "data": { "overview": "British." } },
            { "iso_639_1": "ru", "iso_3166_1": "RU", "data": { "overview": "" } },
            { "iso_639_1": "en", "iso_3166_1": "US", "data": { "overview": "American." } }
        ]}});
        assert_eq!(english(&d).and_then(|e| e["overview"].as_str()), Some("American."));
        assert!(english(&json!({})).is_none());

        assert!(made_up_name("Эпизод 3", 3) && made_up_name("Episode 3", 3) && made_up_name("Folge 3", 3) && made_up_name("Серия #3", 3));
        assert!(
            !made_up_name("Эпизод 3", 4) && !made_up_name("Пилот", 1) && !made_up_name("Глава 1: Мандалорец", 1) && !made_up_name("33", 33)
        );

        let mut ru = json!({ "overview": "", "episodes": [
            { "episode_number": 1, "name": "Пилот", "overview": "Уолтер узнаёт диагноз." },
            { "episode_number": 2, "name": "Эпизод 2", "overview": "" },
            { "episode_number": 3, "name": "", "overview": "Своё описание." },
            { "episode_number": 4, "name": "Эпизод 4", "overview": "" }
        ]});
        let en = json!({ "overview": "The first season.", "episodes": [
            { "episode_number": 1, "name": "Pilot", "overview": "Walter learns." },
            { "episode_number": 2, "name": "Cat's in the Bag...", "overview": "They clean up." },
            { "episode_number": 3, "name": "...And the Bag's in the River", "overview": "A decision." },
            { "episode_number": 4, "name": "Episode 4", "overview": "" }
        ]});
        assert!(season_has_gaps(&ru));
        assert_eq!(fill_season_gaps(&mut ru, &en), 4);
        assert_eq!(ru["overview"], "The first season.");
        let eps = ru["episodes"].as_array().unwrap();
        // What was there in Russian stays.
        assert_eq!((eps[0]["name"].as_str(), eps[0]["overview"].as_str()), (Some("Пилот"), Some("Уолтер узнаёт диагноз.")));
        assert_eq!((eps[1]["name"].as_str(), eps[1]["overview"].as_str()), (Some("Cat's in the Bag..."), Some("They clean up.")));
        assert_eq!((eps[2]["name"].as_str(), eps[2]["overview"].as_str()), (Some("...And the Bag's in the River"), Some("Своё описание.")));
        // English has nothing better either: the made-up name stays as it came.
        assert_eq!((eps[3]["name"].as_str(), eps[3]["overview"].as_str()), (Some("Эпизод 4"), Some("")));
        assert!(!season_has_gaps(&json!({ "episodes": [{ "episode_number": 1, "name": "Пилот", "overview": "Есть." }] })));
    }

    #[test]
    fn certifications() {
        let d = json!({ "release_dates": { "results": [
            { "iso_3166_1": "DE", "release_dates": [{ "certification": "16" }] },
            { "iso_3166_1": "US", "release_dates": [{ "certification": "" }, { "certification": "R" }] }
        ]}});
        assert_eq!(movie_certification(&d).as_deref(), Some("R"));
        let d = json!({ "release_dates": { "results": [{ "iso_3166_1": "DE", "release_dates": [{ "certification": "16" }] }] } });
        assert_eq!(movie_certification(&d).as_deref(), Some("16"));
        let d = json!({ "content_ratings": { "results": [{ "iso_3166_1": "US", "rating": "TV-MA" }] } });
        assert_eq!(tv_certification(&d).as_deref(), Some("TV-MA"));
        assert_eq!(movie_certification(&json!({})), None);
    }
}
