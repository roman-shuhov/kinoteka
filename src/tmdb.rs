//! Opt-in metadata fetch from The Movie Database (TMDB).
//!
//! Nothing here runs unless a person presses "Fetch" on an item, has entered
//! their own TMDB API key in Settings, and the server is not in offline mode.
//! Everything fetched is stored on disk, so it keeps working without internet.

use crate::config::{Config, VERSION};
use crate::db::Db;
use crate::error::{AppError, Result};
use serde_json::Value;
use std::io::Read;
use std::time::Duration;

pub struct Tmdb {
    api: String,
    img: String,
    key: String,
    /// The key came with this copy, not from Settings; decides what a refusal says.
    builtin: bool,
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
            lang: db.setting_or("tmdb.language", "en-US"),
            agent: ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout(Duration::from_secs(30)).build(),
        })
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
        let short = self.lang.split('-').next().unwrap_or("en");
        let langs = format!("{short},en,null");
        let extra =
            if kind == Kind::Movie { "credits,images,release_dates,external_ids" } else { "credits,images,content_ratings,external_ids" };
        self.get(
            &format!("/{}/{id}", kind.path()),
            &[("language", &self.lang), ("append_to_response", extra), ("include_image_language", &langs)],
        )
    }

    /// Trailers, featurettes and other clips TMDB knows for a title (links, not files).
    pub fn videos(&self, kind: Kind, id: i64) -> Result<Value> {
        let short = self.lang.split('-').next().unwrap_or("en");
        let langs = format!("{short},en,null");
        self.get(&format!("/{}/{id}/videos", kind.path()), &[("language", &self.lang), ("include_video_language", &langs)])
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
