//! A finished recording moved into a library of films or of shows, at one press.
//!
//! Its file goes there under a name that library's scan reads: a film as "Title (Year)", an episode in its show's
//! folder, under its season, with its number. The names are what the guide said, without the marks guides put on
//! them ("Х/ф", "(16+)"): a season and an episode where the guide gives them ("2 сезон 5 серия", "Выпуск 12"),
//! else the year it was on as its season and the next number in it, with the day it was on beside the episode's
//! name. Once the scan has made it a title, its details are fetched from TMDB as for any title found there; a name
//! that came out wrong is fixed like any other title's.
//!
//! A file can be large and the library on another disk: it is moved in the background, and the recording says it
//! is being moved until it is there.

use super::dvr;
use crate::api::App;
use crate::error::{AppError, Result};
use crate::scan::names::{is_video_ext, parse_episode, parse_season_dir};
use crate::util::norm_title;
use regex::Regex;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

/// Where a recording can be moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shelf {
    Films,
    Shows,
}

impl Shelf {
    pub fn parse(word: &str) -> Result<Self> {
        match word {
            "movies" | "films" => Ok(Shelf::Films),
            "shows" => Ok(Shelf::Shows),
            _ => Err(AppError::bad("a recording is moved into \"movies\" or \"shows\"")),
        }
    }

    fn kind(self) -> &'static str {
        match self {
            Shelf::Films => "movies",
            Shelf::Shows => "shows",
        }
    }
}

/// The libraries of a kind a recording can be moved into, the first by default: `(id, name, folder)`, with a folder
/// that is there.
pub fn libraries(c: &Connection, kind: &str) -> Result<Vec<(i64, String, PathBuf)>> {
    let mut stmt = c.prepare("SELECT id, name, paths FROM libraries WHERE kind=?1 ORDER BY id")?;
    let rows: Vec<(i64, String, String)> =
        stmt.query_map([kind], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, name, paths)| {
            let folders: Vec<String> = serde_json::from_str(&paths).unwrap_or_default();
            folders.into_iter().map(PathBuf::from).find(|f| f.is_dir()).map(|folder| (id, name, folder))
        })
        .collect())
}

/// Where a finished recording can be moved, for whoever manages the server: `{"movies": [...], "shows": [...]}`.
pub fn places(c: &Connection) -> Result<Value> {
    let named = |kind: &str| -> Result<Vec<Value>> {
        Ok(libraries(c, kind)?.into_iter().map(|(id, name, _)| json!({ "id": id, "name": name })).collect())
    };
    Ok(json!({ "movies": named("movies")?, "shows": named("shows")? }))
}

// ───────────────────────────── names ─────────────────────────────

/// An age mark: "(16+)", "[12+]", "18+".
static AGE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[(\[]\s*\d{1,2}\s*\+\s*[)\]]|(?:^|\s)\d{1,2}\+(?:\s|$)").unwrap());
/// What kind of programme it is, said before its name: "Х/ф", "Т/с", "М/ф".
static KIND_SHORT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^\s*(?:х/ф|т/с|м/ф|д/ф|м/с|д/с|х\\ф|т\\с)\s*[.:\-–—]?\s*").unwrap());
/// The same said in words, before a colon, a dash or a quote: "Художественный фильм «Брат»".
static KIND_LONG: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)^\s*(?:художественный\s+фильм|худ\.\s*фильм|телесериал|многосерийный\s+фильм|сериал|мультфильм|мультсериал|документальный\s+фильм|документальный\s+сериал)\s*(?:[.:\-–—]\s*|(?P<quote>[«"“„]))"#,
    )
    .unwrap()
});
/// A name in quotes, and what follows it.
static QUOTED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^[«"“„]([^»"”“]+)[»"”“](.*)$"#).unwrap());
/// "5 серия", "5-я серия", "серия 5", "Выпуск 12", "Эпизод 3", "Episode 4".
static EPISODE_MARK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:^|[\s.,:;(\-–—])(?:(\d{1,4})(?:-?(?:я|й|ая|ый))?\s*(?:серия|серія|выпуск|эпизод|episode)|(?:серия|серія|выпуск|эпизод|episode|ep\.?)\s*№?\s*(\d{1,4}))(?:$|[\s.,:;)\-–—!?])",
    )
    .unwrap()
});
/// "2 сезон", "2-й сезон", "Сезон 2", "Season 2".
static SEASON_MARK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:^|[\s.,:;(\-–—])(?:(\d{1,2})(?:-?(?:й|ый|ой|ий))?\s*(?:сезон|season)|(?:сезон|season)\s*(\d{1,2}))(?:$|[\s.,:;)\-–—])",
    )
    .unwrap()
});
/// A film's year, where the guide says it plainly: "(1997)", "(Россия, 1997)", "1997 г.".
static YEAR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\((?:[^()]*?,\s*)?((?:19|20)\d{2})\)|(?:^|\s)((?:19|20)\d{2})\s*г(?:од[а]?)?\.?(?:\s|$|,)").unwrap());
/// A folder's year: "Интерны (2010)".
static YEAR_TAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s*\(\d{4}\)\s*$").unwrap());

/// Spaces made one, and no stray punctuation at either end.
fn tidy(text: &str) -> String {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    joined.trim_matches(|c: char| c.is_whitespace() || matches!(c, '.' | ',' | ':' | ';' | '-' | '–' | '—' | '(' | '|')).to_string()
}

/// A programme's name without the marks guides put on it: its age mark, what kind of programme it is, the quotes
/// around it.
pub fn clean(title: &str) -> String {
    let without_age = AGE.replace_all(title, " ");
    let short = KIND_SHORT.replace(&without_age, "");
    // The quote a name begins with stays, for the name to be taken from inside it.
    let long = KIND_LONG.replace(&short, "${quote}");
    let text = tidy(&long);
    if let Some(c) = QUOTED.captures(&text) {
        // «Брат». Россия, 1997: the name, without what follows the quotes, unless that is all there is.
        let inside = tidy(&c[1]);
        if !inside.is_empty() {
            return inside;
        }
    }
    let text = text.trim_matches(|c: char| matches!(c, '«' | '»' | '"' | '“' | '”' | '„')).to_string();
    if text.is_empty() {
        // Nothing but marks: the name as it was.
        title.split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        text
    }
}

/// The year a film came out, where the guide says it.
fn year_in(text: &str) -> Option<i64> {
    let latest = crate::util::today()[..4].parse::<i64>().unwrap_or(2100) + 1;
    YEAR.captures_iter(text)
        .filter_map(|c| c.get(1).or(c.get(2)).and_then(|m| m.as_str().parse::<i64>().ok()))
        .find(|y| (1895..=latest).contains(y))
}

/// What a recording is called as a film: its name, and its year where the guide gives it.
pub fn film_of(title: &str, subtitle: Option<&str>, description: Option<&str>) -> (String, Option<i64>) {
    let year = subtitle.and_then(year_in).or_else(|| description.and_then(|d| year_in(&d.chars().take(600).collect::<String>())));
    (clean(title), year)
}

/// An episode, as the guide named and numbered it.
#[derive(Debug, Clone, PartialEq)]
pub struct EpisodeName {
    pub show: String,
    pub season: Option<i32>,
    pub episode: Option<i32>,
    /// The episode's own name.
    pub name: Option<String>,
}

/// The numbers in a piece of the guide's text, with what stands before them (the show's name, where they are in the
/// title) and after them (the episode's own name).
struct Marks {
    before: Option<String>,
    season: Option<i32>,
    episode: i32,
    after: Option<String>,
}

/// The numbers a piece of the guide's text gives: the scanner's own patterns first ("S01E05", "2 сезон 5 серия"),
/// then "5-я серия", "Выпуск 12", with a season beside it or not.
fn marks(text: &str) -> Option<Marks> {
    if let Some(p) = parse_episode(text, false) {
        return Some(Marks { before: p.show, season: p.season, episode: p.episode, after: p.title });
    }
    let found = EPISODE_MARK.captures(text)?;
    let whole = found.get(0)?;
    let episode: i32 = found.get(1).or(found.get(2))?.as_str().parse().ok()?;
    let mut start = whole.start();
    let mut end = whole.end();
    let season = SEASON_MARK.captures(text).and_then(|s| {
        let m = s.get(0)?;
        start = start.min(m.start());
        end = end.max(m.end());
        s.get(1).or(s.get(2))?.as_str().parse().ok()
    });
    let nonempty = |s: String| (!s.is_empty()).then_some(s);
    Some(Marks { before: nonempty(tidy(&text[..start])), season, episode, after: nonempty(tidy(&text[end.min(text.len())..])) })
}

/// What a recording is called as an episode: its show, and its season, number and own name where the guide gives
/// them, in its subtitle or in its title.
pub fn episode_of(title: &str, subtitle: Option<&str>) -> EpisodeName {
    let show = clean(title);
    let sub = subtitle.map(|s| tidy(&AGE.replace_all(s, " "))).filter(|s| !s.is_empty());
    if let Some(m) = sub.as_deref().and_then(marks) {
        return EpisodeName { show, season: m.season.or(Some(1)), episode: Some(m.episode), name: m.after };
    }
    if let Some(m) = marks(&show) {
        return EpisodeName {
            show: m.before.unwrap_or_else(|| show.clone()),
            season: m.season.or(Some(1)),
            episode: Some(m.episode),
            name: sub.or(m.after),
        };
    }
    EpisodeName { show, season: None, episode: None, name: sub }
}

// ───────────────────────────── places ─────────────────────────────

/// The show's folder in a library: the one it has by that name, with a year beside it or not ("Интерны (2010)"),
/// else a new one.
fn show_folder(library: &Path, show: &str) -> PathBuf {
    let wanted = norm_title(show);
    if let Ok(entries) = std::fs::read_dir(library) {
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if !wanted.is_empty() && norm_title(&YEAR_TAIL.replace(&name, "")) == wanted {
                return entry.path();
            }
        }
    }
    library.join(dvr::file_name(show))
}

/// A season's folder in a show's: the one it has, however it is named ("Season 2", "2 сезон"), else "Season 02".
fn season_folder(show: &Path, season: i32) -> PathBuf {
    if let Ok(entries) = std::fs::read_dir(show) {
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) && parse_season_dir(&entry.file_name().to_string_lossy()) == Some(season) {
                return entry.path();
            }
        }
    }
    show.join(format!("Season {season:02}"))
}

/// The number after the highest one a season's folder holds.
fn next_number(season: &Path) -> i32 {
    let Ok(entries) = std::fs::read_dir(season) else { return 1 };
    entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let ext = path.extension()?.to_string_lossy().to_lowercase();
            if !is_video_ext(&ext) {
                return None;
            }
            parse_episode(&path.file_stem()?.to_string_lossy(), true).map(|p| p.episode_end.unwrap_or(p.episode))
        })
        .max()
        .map_or(1, |n| n + 1)
}

/// A file's name that is free in a folder: as asked, else with a number.
fn free(folder: &Path, base: &str, ext: &str) -> PathBuf {
    (1..)
        .map(|n| folder.join(if n == 1 { format!("{base}.{ext}") } else { format!("{base} ({n}).{ext}") }))
        .find(|p| !p.exists())
        .expect("some name is free")
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Kodi's description of an episode, which the scan reads beside its file: its name, numbers, the day it was on,
/// and what the guide said of it.
fn episode_nfo(name: &str, season: i32, episode: i32, aired: &str, plot: Option<&str>) -> String {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<episodedetails>\n");
    out +=
        &format!("  <title>{}</title>\n  <season>{season}</season>\n  <episode>{episode}</episode>\n  <aired>{aired}</aired>\n", xml(name));
    if let Some(plot) = plot.filter(|p| !p.trim().is_empty()) {
        out += &format!("  <plot>{}</plot>\n", xml(plot.trim()));
    }
    out + "</episodedetails>\n"
}

/// Where a recording goes in a library, and the description to write beside it.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub path: PathBuf,
    pub nfo: Option<String>,
}

/// A recording as the guide told it.
pub struct Told<'a> {
    pub title: &'a str,
    /// The show it goes under, where something knows it better than its own name does (a series being recorded).
    pub show: Option<&'a str>,
    pub subtitle: Option<&'a str>,
    pub description: Option<&'a str>,
    /// When it was on: `(year, "YYYY-MM-DD", "YYYY-MM-DD HH.MM")` by the server's own clock.
    pub when: (i32, String, String),
}

/// Where a recording goes in a library's folder, by what the guide said of it.
pub fn place(shelf: Shelf, folder: &Path, told: &Told, ext: &str) -> Place {
    match shelf {
        Shelf::Films => {
            let (title, year) = film_of(told.title, told.subtitle, told.description);
            Place { path: crate::portal::save::place_for(folder, &title, year, ext), nfo: None }
        }
        Shelf::Shows => {
            let mut ep = episode_of(told.title, told.subtitle);
            if let Some(name) = told.show.filter(|s| !s.trim().is_empty()) {
                ep.show = name.to_string();
            }
            let show = show_folder(folder, &ep.show);
            // Without numbers from the guide: the year it was on as its season, the next number in it.
            let season = ep.season.unwrap_or(told.when.0);
            let dir = season_folder(&show, season);
            let episode = ep.episode.unwrap_or_else(|| next_number(&dir));
            let shown =
                show.file_name().map(|n| YEAR_TAIL.replace(&n.to_string_lossy(), "").into_owned()).unwrap_or_else(|| ep.show.clone());
            // An episode with no name of its own is known by the day it was on.
            let name = ep.name.clone().unwrap_or_else(|| told.when.2.clone());
            let base = format!("{} - S{season:02}E{episode:02} - {}", dvr::file_name(&shown), dvr::file_name(&name));
            let path = free(&dir, &base, ext);
            Place { nfo: Some(episode_nfo(&name, season, episode, &told.when.1, told.description)), path }
        }
    }
}

// ───────────────────────────── moving ─────────────────────────────

/// Moves a file: renamed where it is the same disk, else copied beside where it goes (under a name the scan passes
/// over) and renamed there, and only then taken from where it was.
fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir)?;
    }
    match std::fs::rename(from, to) {
        Ok(()) => return Ok(()),
        Err(e) if !crate::os::other_disk(&e) => return Err(e),
        Err(_) => {}
    }
    let name = to.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let part = to.with_file_name(format!(".{name}.part"));
    if let Err(e) = std::fs::copy(from, &part).and_then(|_| std::fs::rename(&part, to)) {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    std::fs::remove_file(from)
}

/// `POST /live/recordings/{id}/move`: a finished recording goes into a library of films or of shows (the first of
/// its kind unless another is asked for). Answers at once: it is moved in the background, and is "moving" until it
/// is there.
pub fn ask(app: &Arc<App>, id: i64, shelf: Shelf, library: Option<i64>) -> Result<Value> {
    ask_as(app, id, shelf, library, None)
}

/// The same, under a show's name given: a series' recordings all go under the name its rule keeps.
pub fn ask_as(app: &Arc<App>, id: i64, shelf: Shelf, library: Option<i64>, show: Option<String>) -> Result<Value> {
    let c = app.db.get()?;
    let (title, subtitle, description, start, state, path): (String, Option<String>, Option<String>, i64, String, Option<String>) = c
        .query_row("SELECT title, subtitle, description, start, state, path FROM live_recordings WHERE id=?1", [id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
        })
        .optional()?
        .ok_or_else(|| AppError::not_found("no such recording"))?;
    match state.as_str() {
        "recorded" => {}
        "moving" => return Err(AppError::bad("it is being moved already")),
        "moved" => return Err(AppError::bad("it was moved already")),
        _ => return Err(AppError::bad("only a recording that is done can be moved")),
    }
    let from = path
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .ok_or_else(|| AppError::not_found("the recording's file is not where it was written"))?;
    // Only ever a file under the recordings' own folder: what the row names is not taken on trust.
    let inside =
        crate::os::real_path(&dvr::folder(app)).ok().zip(crate::os::real_path(&from).ok()).is_some_and(|(dir, file)| file.starts_with(dir));
    if !inside {
        return Err(AppError::bad("the recording's file is not in the folder recordings are kept in"));
    }
    let choices = libraries(&c, shelf.kind())?;
    let (library, name, folder) = match library {
        Some(wanted) => choices.into_iter().find(|(id, ..)| *id == wanted).ok_or_else(|| AppError::bad("no such library"))?,
        None => choices.into_iter().next().ok_or_else(|| {
            AppError::bad(match shelf {
                Shelf::Films => "there is no library of films to move it into: add one in Settings",
                Shelf::Shows => "there is no library of shows to move it into: add one in Settings",
            })
        })?,
    };
    let stamp = dvr::local_stamp(start);
    let when = (stamp[..4].parse().unwrap_or(1970), stamp[..10].to_string(), stamp.clone());
    let ext = from.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_else(|| "mkv".into());
    let told = Told { title: &title, show: show.as_deref(), subtitle: subtitle.as_deref(), description: description.as_deref(), when };
    let to = place(shelf, &folder, &told, &ext);
    c.execute("UPDATE live_recordings SET state='moving', note=?2 WHERE id=?1 AND state='recorded'", params![id, name])?;
    let out = dvr::one(&c, id)?;
    drop(c);
    let app = app.clone();
    std::thread::spawn(move || {
        let nfo = to.nfo.as_ref().map(|_| to.path.with_extension("nfo"));
        let written = match (&to.nfo, &nfo) {
            (Some(text), Some(at)) => to.path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(at, text)),
            _ => Ok(()),
        };
        let moved = written.and_then(|_| move_file(&from, &to.path));
        let Ok(c) = app.db.get() else { return };
        match moved {
            Ok(()) => {
                let _ = c.execute(
                    "UPDATE live_recordings SET state='moved', path=?2, item_id=NULL WHERE id=?1",
                    params![id, crate::util::path_str(&to.path)],
                );
                tracing::info!("live television: recording {id} was moved to {}", to.path.display());
                app.events
                    .emit("recording.moved", json!({ "id": id, "title": title, "library": name, "path": crate::util::path_str(&to.path) }));
                app.scanner.request(library);
                if let Some(recorded) = dvr::library_id(&app.db, &c) {
                    app.scanner.request(recorded);
                }
            }
            Err(e) => {
                if let Some(at) = nfo {
                    let _ = std::fs::remove_file(at);
                }
                tracing::warn!("live television: recording {id} could not be moved to {}: {e}", to.path.display());
                let _ = c.execute(
                    "UPDATE live_recordings SET state='recorded', note=?2 WHERE id=?1",
                    params![id, format!("it could not be moved: {e}")],
                );
            }
        }
    });
    Ok(out)
}

/// At start: a move the server stopped in the middle of is to be asked for again. The file is still where it was
/// (it leaves only once it is whole where it goes).
pub fn recover(app: &App) {
    if let Ok(c) = app.db.get() {
        let _ = c.execute(
            "UPDATE live_recordings SET state='recorded', note='moving it was interrupted: move it again' WHERE state='moving'",
            [],
        );
    }
}

/// After a scan: a recording moved into a library that became a title there gets its details from TMDB: a film's
/// own, an episode's show's (where the show has none yet). Gives the titles that were.
pub fn after_scan(app: &Arc<App>, rt: &tokio::runtime::Handle) -> Vec<i64> {
    let Ok(c) = app.db.get() else { return vec![] };
    let found: Vec<(i64, i64)> = c
        .prepare("SELECT r.id, f.item_id FROM live_recordings r JOIN files f ON f.path=r.path WHERE r.state='moved' AND r.item_id IS NULL AND f.item_id IS NOT NULL")
        .and_then(|mut stmt| stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
        .unwrap_or_default();
    let mut titles = Vec::new();
    for (id, item) in &found {
        let _ = c.execute("UPDATE live_recordings SET item_id=?2 WHERE id=?1", params![id, item]);
        // An episode's details come with its show's: up from it to the film or show it belongs to.
        let mut title = None;
        let mut at = Some(*item);
        for _ in 0..4 {
            let Some(here) = at else { break };
            let row: Option<(String, Option<i64>, Option<i64>)> = c
                .query_row("SELECT kind, parent_id, tmdb_id FROM items WHERE id=?1", [here], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .optional()
                .ok()
                .flatten();
            match row {
                Some((kind, _, tmdb)) if kind == "movie" || kind == "show" => {
                    if kind == "show" {
                        super::series::learn_show(&c, *id, here);
                    }
                    // One that has its details already keeps them.
                    title = tmdb.is_none().then_some(here);
                    break;
                }
                Some((_, parent, _)) => at = parent,
                None => break,
            }
        }
        let Some(title) = title else { continue };
        if titles.contains(&title) {
            continue;
        }
        titles.push(title);
        let app = app.clone();
        rt.spawn_blocking(move || match app.autofetch.fetch_one(&app, title) {
            Ok((None, _)) => {}
            Ok((Some(why), _)) => tracing::info!("live television: the details of moved title {title} were not fetched: {why}"),
            Err(e) => tracing::info!("live television: the details of moved title {title} were not fetched: {}", e.message()),
        });
    }
    titles
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_programmes_name_loses_the_guides_marks() {
        assert_eq!(clean("Х/ф «Брат» (16+)"), "Брат");
        assert_eq!(clean("Т/с \"Интерны\""), "Интерны");
        assert_eq!(clean("Художественный фильм «Москва слезам не верит». 12+"), "Москва слезам не верит");
        assert_eq!(clean("Что? Где? Когда? 6+"), "Что? Где? Когда?");
        assert_eq!(clean("Вечерние новости"), "Вечерние новости");
        // A name that only looks like a kind of programme keeps it.
        assert_eq!(clean("Сериальный маньяк"), "Сериальный маньяк");
        assert_eq!(clean("(16+)"), "(16+)");
    }

    #[test]
    fn a_film_is_named_with_its_year_where_the_guide_says_it() {
        assert_eq!(
            film_of("Х/ф «Брат» (18+)", None, Some("Криминальная драма (Россия, 1997). Демобилизовавшись...")),
            ("Брат".into(), Some(1997))
        );
        assert_eq!(film_of("Брат 2", Some("2000 г."), None), ("Брат 2".into(), Some(2000)));
        // A year in what the film is about is not when it came out.
        assert_eq!(film_of("Офицеры", None, Some("В 1945 году герои фильма встречаются вновь")), ("Офицеры".into(), None));
    }

    #[test]
    fn an_episode_is_numbered_as_the_guide_numbers_it() {
        let ep = |t: &str, s: Option<&str>| {
            let e = episode_of(t, s);
            (e.show, e.season, e.episode, e.name)
        };
        assert_eq!(ep("Т/с «Интерны»", Some("5-я серия")), ("Интерны".into(), Some(1), Some(5), None));
        assert_eq!(ep("Интерны. 2 сезон 5 серия", None), ("Интерны".into(), Some(2), Some(5), None));
        assert_eq!(
            ep("Интерны", Some("Сезон 3. Серия 7. Быков в отпуске")),
            ("Интерны".into(), Some(3), Some(7), Some("Быков в отпуске".into()))
        );
        assert_eq!(ep("Comedy Club. Выпуск 12", Some("Лучшее")), ("Comedy Club".into(), Some(1), Some(12), Some("Лучшее".into())));
        assert_eq!(
            ep("Friends S02E05 The One with Five Steaks", None),
            ("Friends".into(), Some(2), Some(5), Some("The One with Five Steaks".into()))
        );
        // Without numbers, the name alone: the day it was on numbers it when it is moved.
        assert_eq!(
            ep("Вечерние новости (16+)", Some("Главное за день")),
            ("Вечерние новости".into(), None, None, Some("Главное за день".into()))
        );
        assert_eq!(ep("100 лучших песен", None), ("100 лучших песен".into(), None, None, None));
    }

    #[test]
    fn a_recording_is_placed_where_its_librarys_scan_reads_it() {
        let dir = std::env::temp_dir().join(format!("kinoteka-moves-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("Интерны (2010)").join("Сезон 2")).unwrap();
        std::fs::write(dir.join("Интерны (2010)").join("Сезон 2").join("Интерны - S02E04.mkv"), b"").unwrap();
        let when = (2026, "2026-12-14".to_string(), "2026-12-14 21.30".to_string());
        let told = |title: &'static str, subtitle: Option<&'static str>| Told {
            show: None,
            title,
            subtitle,
            description: Some("Что было."),
            when: when.clone(),
        };

        // The show's folder and the season's are the ones the library has.
        let p = place(Shelf::Shows, &dir, &told("Интерны", Some("2 сезон 5 серия")), "mkv");
        assert_eq!(p.path, dir.join("Интерны (2010)").join("Сезон 2").join("Интерны - S02E05 - 2026-12-14 21.30.mkv"));
        let nfo = p.nfo.unwrap();
        assert!(
            nfo.contains("<season>2</season>") && nfo.contains("<episode>5</episode>") && nfo.contains("<aired>2026-12-14</aired>"),
            "{nfo}"
        );
        assert!(nfo.contains("<plot>Что было.</plot>"), "{nfo}");

        // Without numbers: the year it was on is its season, and it comes after the season's last episode.
        std::fs::create_dir_all(dir.join("Новости").join("Season 2026")).unwrap();
        std::fs::write(dir.join("Новости").join("Season 2026").join("Новости - S2026E03 - 2026-12-13 21.00.mkv"), b"").unwrap();
        let p = place(Shelf::Shows, &dir, &told("Новости (16+)", None), "mkv");
        assert_eq!(p.path, dir.join("Новости").join("Season 2026").join("Новости - S2026E04 - 2026-12-14 21.30.mkv"));
        let parsed = parse_episode(p.path.file_stem().unwrap().to_str().unwrap(), false).unwrap();
        assert_eq!((parsed.season, parsed.episode), (Some(2026), 4));

        // A show of its own makes a folder of its own.
        let p = place(Shelf::Shows, &dir, &told("Т/с «Склифосовский»", Some("7-я серия. Дежурство")), "ts");
        assert_eq!(p.path, dir.join("Склифосовский").join("Season 01").join("Склифосовский - S01E07 - Дежурство.ts"));

        // A film: its name and year, beside the library's other films.
        let p = place(
            Shelf::Films,
            &dir,
            &Told {
                title: "Х/ф «Брат»", show: None, subtitle: None, description: Some("(Россия, 1997)"), when: when.clone()
            },
            "mkv",
        );
        assert_eq!((p.path, p.nfo), (dir.join("Брат (1997).mkv"), None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_is_moved_whole_or_not_at_all() {
        let dir = std::env::temp_dir().join(format!("kinoteka-move-file-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let from = dir.join("rec.mkv");
        std::fs::write(&from, b"film").unwrap();
        let to = dir.join("Films").join("Брат (1997).mkv");
        move_file(&from, &to).unwrap();
        assert!(!from.exists());
        assert_eq!(std::fs::read(&to).unwrap(), b"film");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
