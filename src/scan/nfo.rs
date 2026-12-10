//! Kodi-style `.nfo` files (`<movie>`, `<tvshow>`, `<episodedetails>`).
//!
//! Real-world NFO files are sloppy: unescaped ampersands, a URL after the
//! closing tag, or no XML at all. The parser keeps whatever it could read.

use quick_xml::events::Event;
use quick_xml::Reader;
use regex::Regex;
use std::sync::LazyLock;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Nfo {
    pub title: Option<String>,
    pub original_title: Option<String>,
    pub sort_title: Option<String>,
    pub year: Option<i32>,
    pub plot: Option<String>,
    pub tagline: Option<String>,
    pub rating: Option<f64>,
    pub mpaa: Option<String>,
    pub studio: Option<String>,
    pub premiered: Option<String>,
    pub genres: Vec<String>,
    pub directors: Vec<String>,
    pub writers: Vec<String>,
    pub actors: Vec<(String, Option<String>)>,
    pub set: Option<String>,
    pub tmdb_id: Option<i64>,
    pub imdb_id: Option<String>,
    pub season: Option<i32>,
    pub episode: Option<i32>,
}

static IMDB_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\btt\d{6,9}\b").unwrap());
static TMDB_URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"themoviedb\.org/(?:movie|tv)/(\d+)").unwrap());

fn clean(s: &str) -> Option<String> {
    let t = s.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

pub fn parse_nfo(text: &str) -> Nfo {
    let mut nfo = Nfo::default();
    let text = text.trim_start_matches('\u{feff}');
    let mut reader = Reader::from_str(text);
    let mut stack: Vec<String> = Vec::new();
    let mut buf = String::new();
    let mut uid_type: Option<String> = None;
    let mut actor: (Option<String>, Option<String>) = (None, None);

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).to_lowercase();
                buf.clear();
                if name == "uniqueid" {
                    uid_type = e
                        .attributes()
                        .flatten()
                        .find(|a| a.key.as_ref() == b"type")
                        .map(|a| String::from_utf8_lossy(&a.value).to_lowercase());
                }
                if name == "actor" {
                    actor = (None, None);
                }
                stack.push(name);
            }
            Ok(Event::Text(t)) => match t.unescape() {
                Ok(s) => buf.push_str(&s),
                Err(_) => buf.push_str(&String::from_utf8_lossy(&t)),
            },
            Ok(Event::CData(t)) => buf.push_str(&String::from_utf8_lossy(&t)),
            Ok(Event::End(_)) => {
                let Some(name) = stack.pop() else { continue };
                if name == "actor" {
                    if let Some(person) = actor.0.take() {
                        nfo.actors.push((person, actor.1.take()));
                    }
                    buf.clear();
                    continue;
                }
                let depth = stack.len(); // 1 = direct child of the root element
                let parent = stack.last().map(String::as_str).unwrap_or("");
                let value = clean(&buf);
                buf.clear();
                let Some(v) = value else { continue };
                match (depth, name.as_str(), parent) {
                    (1, "title", _) => nfo.title = Some(v),
                    (1, "originaltitle", _) => nfo.original_title = Some(v),
                    (1, "sorttitle", _) => nfo.sort_title = Some(v),
                    (1, "year", _) => nfo.year = v.parse().ok(),
                    (1, "plot", _) => nfo.plot = Some(v),
                    (1, "outline", _) if nfo.plot.is_none() => nfo.plot = Some(v),
                    (1, "tagline", _) => nfo.tagline = Some(v),
                    (1, "mpaa", _) => nfo.mpaa = Some(v),
                    (1, "studio", _) if nfo.studio.is_none() => nfo.studio = Some(v),
                    (1, "premiered" | "releasedate" | "aired", _) if nfo.premiered.is_none() => nfo.premiered = Some(v),
                    (1, "genre", _) => nfo.genres.extend(v.split('/').filter_map(clean)),
                    (1, "director", _) => nfo.directors.push(v),
                    (1, "credits" | "writer", _) => nfo.writers.push(v),
                    (1, "season", _) => nfo.season = v.parse().ok(),
                    (1, "episode", _) => nfo.episode = v.parse().ok(),
                    (1, "rating", _) if nfo.rating.is_none() => nfo.rating = v.replace(',', ".").parse().ok(),
                    (1, "tmdbid", _) => nfo.tmdb_id = v.parse().ok(),
                    (1, "imdbid" | "imdb_id", _) => nfo.imdb_id = Some(v),
                    (1, "id", _) if v.starts_with("tt") => nfo.imdb_id = Some(v),
                    (1, "uniqueid", _) => match uid_type.as_deref() {
                        Some("tmdb") => nfo.tmdb_id = v.parse().ok(),
                        Some("imdb") => nfo.imdb_id = Some(v),
                        _ => {}
                    },
                    (1, "set", _) => nfo.set = Some(v),
                    (2, "name", "set") => nfo.set = Some(v),
                    (2, "name", "actor") => actor.0 = Some(v),
                    (2, "role", "actor") => actor.1 = Some(v),
                    (3, "value", "rating") if nfo.rating.is_none() => nfo.rating = v.replace(',', ".").parse().ok(),
                    _ => {}
                }
            }
            Ok(Event::Empty(_)) => {}
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }

    if nfo.imdb_id.is_none() {
        nfo.imdb_id = IMDB_ID.find(text).map(|m| m.as_str().to_string());
    }
    if nfo.tmdb_id.is_none() {
        nfo.tmdb_id = TMDB_URL.captures(text).and_then(|c| c[1].parse().ok());
    }
    if nfo.year.is_none() {
        nfo.year = nfo.premiered.as_deref().and_then(|d| d.get(0..4)).and_then(|y| y.parse().ok());
    }
    nfo
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn movie_nfo() {
        let nfo = parse_nfo(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<movie>
  <title>The Matrix</title>
  <originaltitle>The Matrix</originaltitle>
  <year>1999</year>
  <plot>A hacker learns the truth &amp; fights back.</plot>
  <tagline>Welcome to the Real World</tagline>
  <mpaa>R</mpaa>
  <genre>Action</genre>
  <genre>Science Fiction / Thriller</genre>
  <studio>Warner Bros.</studio>
  <director>Lana Wachowski</director>
  <credits>Lilly Wachowski</credits>
  <ratings><rating name="imdb" max="10" default="true"><value>8.7</value><votes>100</votes></rating></ratings>
  <uniqueid type="imdb">tt0133093</uniqueid>
  <uniqueid type="tmdb" default="true">603</uniqueid>
  <set><name>The Matrix Collection</name><overview>All of them</overview></set>
  <actor><name>Keanu Reeves</name><role>Neo</role><order>0</order></actor>
  <actor><name>Carrie-Anne Moss</name><role>Trinity</role></actor>
  <premiered>1999-03-31</premiered>
</movie>
https://www.imdb.com/title/tt0133093/"#,
        );
        assert_eq!(nfo.title.as_deref(), Some("The Matrix"));
        assert_eq!(nfo.year, Some(1999));
        assert_eq!(nfo.plot.as_deref(), Some("A hacker learns the truth & fights back."));
        assert_eq!(nfo.genres, vec!["Action", "Science Fiction", "Thriller"]);
        assert_eq!(nfo.rating, Some(8.7));
        assert_eq!(nfo.tmdb_id, Some(603));
        assert_eq!(nfo.imdb_id.as_deref(), Some("tt0133093"));
        assert_eq!(nfo.set.as_deref(), Some("The Matrix Collection"));
        assert_eq!(nfo.actors.len(), 2);
        assert_eq!(nfo.actors[0], ("Keanu Reeves".to_string(), Some("Neo".to_string())));
        assert_eq!(nfo.directors, vec!["Lana Wachowski"]);
        assert_eq!(nfo.writers, vec!["Lilly Wachowski"]);
        assert_eq!(nfo.mpaa.as_deref(), Some("R"));
    }

    #[test]
    fn sloppy_and_plain_nfo() {
        let nfo = parse_nfo("<movie><title>Fast & Furious</title><set>Fast Saga</set><year>2009</year></movie>");
        assert_eq!(nfo.year, Some(2009));
        assert_eq!(nfo.set.as_deref(), Some("Fast Saga"));
        let nfo = parse_nfo("https://www.imdb.com/title/tt0078748/\n");
        assert_eq!(nfo.imdb_id.as_deref(), Some("tt0078748"));
        assert_eq!(nfo.title, None);
        let nfo = parse_nfo(
            "<episodedetails><title>Pilot</title><season>1</season><episode>1</episode><aired>2008-01-20</aired></episodedetails>",
        );
        assert_eq!((nfo.season, nfo.episode, nfo.year), (Some(1), Some(1), Some(2008)));
    }
}
