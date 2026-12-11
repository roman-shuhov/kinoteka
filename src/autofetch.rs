//! Looking titles up without being asked for each one.
//!
//! Nothing here runs unless the owner turns it on (Settings → Fetching
//! details) or presses "Fetch now": then every film and show that has no
//! details yet is looked up on TMDB and fetched, in the language chosen there.
//! With the switch on, the same happens after each scan, and titles are
//! fetched again when the language changes.
//!
//! A title is only fetched when it is plain which film it is: the same name
//! and the same year. Anything else is left as it is and listed for a person
//! to pick by hand; a wrong guess would put another film's poster and plot on
//! a title, and nobody would know to look.

use crate::api::fetch::{fetch_into, item_info, names_of, ItemInfo, Names};
use crate::api::AppState;
use crate::error::{AppError, Result};
use crate::lang;
use crate::tmdb::{Kind, Tmdb};
use crate::util::{now, search_key};
use rusqlite::params;
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// Which titles a run takes on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scope {
    /// Titles never looked up, and titles whose details are in another language than is wanted now.
    New,
    /// Those, and the ones an earlier run could not place.
    Again,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Status {
    pub running: bool,
    pub total: usize,
    pub done: usize,
    /// Titles that got their details in this run.
    pub fetched: usize,
    /// Titles left alone because it was not plain which film they are.
    pub unsure: usize,
    pub failed: usize,
    /// The title being looked up right now.
    pub current: Option<String>,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    /// Someone stopped the run before its end.
    pub stopped: bool,
    /// Why the run ended before its end on its own, if it did: the key was rejected, TMDB could not be reached.
    pub error: Option<String>,
}

#[derive(Default)]
pub struct AutoFetch {
    status: Mutex<Status>,
    stop: AtomicBool,
    /// A run was asked for while one was going: go round once more when it ends.
    once_more: AtomicBool,
    /// …and that one is to take the titles an earlier run could not place, too.
    once_more_again: AtomicBool,
}

/// A title as two spellings of it compare: case, accents, punctuation and
/// the way a number is written ("Часть II", "Часть 2") make no difference.
pub fn match_key(title: &str) -> String {
    search_key(&[Some(title)])
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| match w {
            "i" => "1",
            "ii" => "2",
            "iii" => "3",
            "iv" => "4",
            "v" => "5",
            "vi" => "6",
            "vii" => "7",
            "viii" => "8",
            "ix" => "9",
            "x" => "10",
            other => other,
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// What a search's answers say about one title.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Choice {
    /// This TMDB id, and no other, is the title.
    One(i64),
    /// More than one answer fits; a person has to say which.
    Several,
    /// There were answers, but none that is plainly this title.
    Unlike,
    Nothing,
}

/// Picks the answer that is plainly the title, if one is. `names` are the
/// names the title goes by here; `results` is TMDB's answer to a search, the
/// best known first.
///
/// With a year: an answer of the same name and that very year; or the one
/// answer of the same name a year off (a release that crossed New Year); or,
/// failing both, the one answer of that very year whose name begins with
/// ours, or ours with its, or that begins with the name of the series the
/// film is kept in ("Голодные игры…" for a file in that series that spells
/// the rest its own way). Without a year only an answer of the same name
/// will do, and only if it is the only one.
///
/// "The same name" is always one of the title's names in full. The name of
/// its series only counts for "begins with": the first film of a series is
/// called what every later one begins with. The front of a name that is no
/// known series ("Любовь" of "Любовь. Свадьба. Повтор") counts for nothing;
/// it is only something to search under.
pub fn choose(kind: Kind, names: &Names, year: Option<i32>, results: &[Value]) -> Choice {
    let keys = |list: &[String]| list.iter().map(|n| match_key(n)).filter(|k| !k.is_empty()).collect::<Vec<String>>();
    let (own, series) = (keys(&names.own), keys(&names.series));
    let (title, original, date) = match kind {
        Kind::Movie => ("title", "original_title", "release_date"),
        Kind::Tv => ("name", "original_name", "first_air_date"),
    };
    struct Answer {
        id: i64,
        same: bool,
        begins_alike: bool,
        year: Option<i32>,
    }
    let begins = |long: &str, short: &str| long.len() > short.len() && long.starts_with(short) && long.as_bytes()[short.len()] == b' ';
    let answers: Vec<Answer> = results
        .iter()
        .filter_map(|r| {
            let theirs: Vec<String> =
                [title, original].iter().filter_map(|f| r[*f].as_str()).map(match_key).filter(|k| !k.is_empty()).collect();
            Some(Answer {
                id: r["id"].as_i64()?,
                same: theirs.iter().any(|t| own.contains(t)),
                begins_alike: theirs.iter().any(|t| own.iter().chain(&series).any(|o| begins(t, o)) || own.iter().any(|o| begins(o, t))),
                year: r[date].as_str().and_then(|d| d.get(0..4)).and_then(|y| y.parse().ok()),
            })
        })
        .collect();
    let one_of = |fitting: Vec<&Answer>| match fitting.len() {
        0 => None,
        1 => Some(Choice::One(fitting[0].id)),
        _ => Some(Choice::Several),
    };
    let nothing = if answers.is_empty() { Choice::Nothing } else { Choice::Unlike };
    match year {
        Some(year) => {
            // Two answers of one name and one year are a film and something small named after it; the film comes first.
            if let Some(a) = answers.iter().find(|a| a.same && a.year == Some(year)) {
                return Choice::One(a.id);
            }
            one_of(answers.iter().filter(|a| a.same && a.year.is_some_and(|y| (y - year).abs() == 1)).collect())
                .or_else(|| one_of(answers.iter().filter(|a| a.begins_alike && a.year == Some(year)).collect()))
                .unwrap_or(nothing)
        }
        None => one_of(answers.iter().filter(|a| a.same).collect()).unwrap_or(nothing),
    }
}

/// What happened to one title.
enum Outcome {
    Fetched,
    /// Already as it should be.
    Skipped,
    Unsure,
}

const SEVERAL: &str = "More than one title on TMDB fits this name.";
const UNLIKE: &str = "TMDB has titles like this one, but none with the same name and year.";
const NOTHING: &str = "Nothing on TMDB under this name.";
const NO_SUCH_ID: &str = "TMDB has no title under the id this one carries.";

/// Whether titles can be looked up at all: the server is not offline, and there is a TMDB key.
pub fn possible(app: &AppState) -> bool {
    !app.cfg.offline && (app.cfg.tmdb_key.is_some() || app.db.setting("tmdb.api_key").is_some_and(|k| !k.trim().is_empty()))
}

impl AutoFetch {
    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    /// Asks a run to end after the title it is on.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    /// Starts a run in the background. If one is going, it is followed by
    /// another pass when it ends (the libraries are scanned one after the
    /// other, and each scan asks). Returns whether a new run started.
    pub fn start(&self, app: &AppState, scope: Scope) -> bool {
        {
            let mut s = self.status.lock().unwrap();
            if s.running {
                self.once_more.store(true, Ordering::SeqCst);
                if scope == Scope::Again {
                    self.once_more_again.store(true, Ordering::SeqCst);
                }
                return false;
            }
            *s = Status { running: true, started_at: Some(now()), ..Default::default() };
        }
        self.stop.store(false, Ordering::SeqCst);
        let app = app.clone();
        std::thread::Builder::new()
            .name("fetch".into())
            .spawn(move || {
                let me = &app.autofetch;
                let mut scope = scope;
                let could_not_start = loop {
                    if let Err(e) = me.run(&app, scope) {
                        break Some(e.message());
                    }
                    let ended_early = {
                        let s = me.status.lock().unwrap();
                        s.stopped || s.error.is_some()
                    };
                    if ended_early || !me.once_more.swap(false, Ordering::SeqCst) {
                        break None;
                    }
                    scope = if me.once_more_again.swap(false, Ordering::SeqCst) { Scope::Again } else { Scope::New };
                };
                me.once_more.store(false, Ordering::SeqCst);
                me.once_more_again.store(false, Ordering::SeqCst);
                let done = {
                    let mut s = me.status.lock().unwrap();
                    s.running = false;
                    s.current = None;
                    s.finished_at = Some(now());
                    s.error = could_not_start.or(s.error.take());
                    s.clone()
                };
                if let Some(why) = &done.error {
                    tracing::warn!("fetching details ended early: {why}");
                }
                tracing::info!("fetched details for {} of {} titles; {} need a look, {} failed", done.fetched, done.total, done.unsure, done.failed);
                app.events.emit(
                    "fetch.finished",
                    json!({ "fetched": done.fetched, "unsure": done.unsure, "failed": done.failed, "stopped": done.stopped, "error": done.error }),
                );
            })
            .is_ok()
    }

    fn run(&self, app: &AppState, scope: Scope) -> Result<()> {
        // Without a key, or offline, nothing can be looked up: say so once instead of once per title.
        Tmdb::from_settings(&app.cfg, &app.db)?;
        let setting = lang::stored(&app.db);
        let work: Vec<i64> = {
            let c = app.db.get()?;
            let mut stmt = c.prepare(
                "SELECT i.id, i.title, i.path, i.tmdb_id, i.meta_lang, i.fetch_tried, i.meta_lang_chosen FROM items i
                 JOIN libraries l ON l.id=i.library_id
                 WHERE i.kind IN ('movie', 'show') AND l.kind IN ('movies', 'shows') ORDER BY i.added_at DESC, i.id DESC",
            )?;
            type Row = (i64, String, String, Option<i64>, Option<String>, Option<i64>, bool);
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))?;
            rows.collect::<rusqlite::Result<Vec<Row>>>()?
                .into_iter()
                .filter(|(_, title, path, tmdb_id, meta_lang, tried, chosen)| match tmdb_id {
                    // Known which title it is: fetch if that was never done, or was done in another
                    // language than is wanted now. A language someone chose for it by hand stays.
                    Some(_) => match meta_lang {
                        None => tried.is_none() || scope == Scope::Again,
                        Some(has) => !*chosen && *has != lang::for_title(&setting, path, title).tag,
                    },
                    None => tried.is_none() || scope == Scope::Again,
                })
                .map(|row| row.0)
                .collect()
        };
        self.status.lock().unwrap().total += work.len();
        let mut errors_in_a_row = 0;
        for id in work {
            if self.stop.load(Ordering::SeqCst) {
                self.status.lock().unwrap().stopped = true;
                break;
            }
            let outcome = self.one(app, id);
            let mut s = self.status.lock().unwrap();
            s.done += 1;
            match outcome {
                Ok(Outcome::Fetched) => s.fetched += 1,
                Ok(Outcome::Unsure) => s.unsure += 1,
                Ok(Outcome::Skipped) => {}
                Err(e) => {
                    s.failed += 1;
                    tracing::warn!("fetching details for item {id}: {}", e.message());
                    errors_in_a_row += 1;
                    if errors_in_a_row >= 3 {
                        // The key was rejected, TMDB wants a pause, or the network is gone: the rest would fail the same way.
                        s.error = Some(e.message());
                        break;
                    }
                    continue;
                }
            }
            errors_in_a_row = 0;
        }
        Ok(())
    }

    fn one(&self, app: &AppState, id: i64) -> Result<Outcome> {
        let info: ItemInfo = match item_info(&*app.db.get()?, id) {
            Ok(info) => info,
            Err(_) => return Ok(Outcome::Skipped), // gone since the list was made
        };
        self.status.lock().unwrap().current = Some(info.title.clone());
        let found = match info.tmdb_id {
            Some(tmdb_id) => Choice::One(tmdb_id),
            None => self.look_up(app, &info)?,
        };
        let note = match found {
            Choice::One(tmdb_id) => match fetch_into(app, id, tmdb_id, None) {
                Ok(_) => {
                    let payload = app.db.get().map(|c| crate::api::items::item_event(&c, id)).unwrap_or(Value::Null);
                    app.events.emit("item.updated", payload);
                    return Ok(Outcome::Fetched);
                }
                // An id from a file name or an NFO file that TMDB does not know: asking again would not help.
                Err(AppError::NotFound(_)) => NO_SUCH_ID,
                Err(e) => return Err(e),
            },
            Choice::Several => SEVERAL,
            Choice::Unlike => UNLIKE,
            Choice::Nothing => NOTHING,
        };
        app.db.get()?.execute("UPDATE items SET fetch_tried=?2, fetch_note=?3 WHERE id=?1", params![id, now(), note])?;
        Ok(Outcome::Unsure)
    }

    /// Searches TMDB under each name the title goes by, until one search gives a plain answer.
    fn look_up(&self, app: &AppState, info: &ItemInfo) -> Result<Choice> {
        let pick = lang::for_title(&lang::stored(&app.db), &info.path, &info.title);
        let tmdb = Tmdb::from_settings(&app.cfg, &app.db)?.in_language(&pick.tag);
        if let Some(imdb) = &info.imdb_id {
            // An id from an NFO file or a folder tag says more than any name.
            if let Some(id) = tmdb.find_by_imdb(info.kind, imdb)? {
                return Ok(Choice::One(id));
            }
        }
        let names = names_of(info);
        let mut least = Choice::Nothing;
        for name in names.to_search() {
            match choose(info.kind, &names, info.year, &tmdb.search(info.kind, &name, info.year)?) {
                Choice::One(id) => return Ok(Choice::One(id)),
                Choice::Several => least = Choice::Several,
                Choice::Unlike if least == Choice::Nothing => least = Choice::Unlike,
                _ => {}
            }
        }
        Ok(least)
    }
}

/// Titles an automatic run left alone, for a person to place by hand.
pub fn needs_a_look(conn: &rusqlite::Connection) -> rusqlite::Result<Vec<Value>> {
    let mut stmt = conn.prepare(
        "SELECT id, title, year, fetch_note, kind FROM items WHERE kind IN ('movie', 'show') AND fetch_note IS NOT NULL ORDER BY sort_title LIMIT 200",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(json!({
            "id": r.get::<_, i64>(0)?, "title": r.get::<_, String>(1)?, "year": r.get::<_, Option<i32>>(2)?,
            "why": r.get::<_, String>(3)?, "kind": r.get::<_, String>(4)?,
        }))
    })?;
    rows.collect()
}

/// How many films and shows a run would take on now: those never looked up,
/// and those whose details are in another language than is wanted now.
pub fn waiting(conn: &rusqlite::Connection, setting: &str) -> rusqlite::Result<(i64, i64)> {
    let mut stmt = conn.prepare(
        "SELECT i.title, i.path, i.meta_lang, i.meta_lang_chosen FROM items i JOIN libraries l ON l.id=i.library_id
         WHERE i.kind IN ('movie', 'show') AND l.kind IN ('movies', 'shows') AND (i.meta_lang IS NOT NULL OR i.fetch_tried IS NULL)",
    )?;
    let rows =
        stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?, r.get::<_, bool>(3)?)))?;
    let (mut new, mut other_language) = (0, 0);
    for row in rows {
        let (title, path, meta_lang, chosen) = row?;
        match meta_lang {
            None => new += 1,
            Some(has) if !chosen && has != lang::for_title(setting, &path, &title).tag => other_language += 1,
            Some(_) => {}
        }
    }
    Ok((new, other_language))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn film(id: i64, title: &str, original: &str, date: &str) -> Value {
        json!({ "id": id, "title": title, "original_title": original, "release_date": date })
    }

    #[test]
    fn spellings_of_one_title_compare_equal() {
        assert_eq!(match_key("Голодные игры: Сойка-пересмешница. Часть II"), match_key("Голодные игры - Сойка-пересмешница. Часть 2"));
        assert_eq!(match_key("Зелёная миля"), match_key("ЗЕЛЕНАЯ МИЛЯ"));
        assert_eq!(match_key("Amélie"), "amelie");
        assert_eq!(match_key("WALL·E"), "wall e");
        assert_eq!(match_key("Rocky III"), match_key("Rocky 3"));
        assert_ne!(match_key("Брат"), match_key("Брат 2"));
        assert_eq!(match_key("..."), "");
    }

    #[test]
    fn only_a_plain_answer_is_taken() {
        // The names a title has in full; after "|" the series it is kept in; after "~" a front of its name that is no series.
        let names = |list: &[&str]| {
            let marked = |mark: &str| list.iter().filter_map(|n| n.strip_prefix(mark)).map(str::to_string).collect::<Vec<_>>();
            let own = list.iter().filter(|n| !n.starts_with(['|', '~'])).map(|n| n.to_string()).collect();
            Names { own, fronts: marked("~"), series: marked("|") }
        };
        let hunger = vec![
            film(131634, "Голодные игры: Сойка-пересмешница. Часть II", "The Hunger Games: Mockingjay - Part 2", "2015-11-18"),
            film(131631, "Голодные игры: Сойка-пересмешница. Часть I", "The Hunger Games: Mockingjay - Part 1", "2014-11-19"),
            film(70160, "Голодные игры", "The Hunger Games", "2012-03-12"),
        ];
        // The file spells it with a dash and "2"; TMDB with a colon and "II": the same title.
        let ours = names(&["Голодные игры - Сойка-пересмешница. Часть 2", "|Голодные игры"]);
        assert_eq!(choose(Kind::Movie, &ours, Some(2015), &hunger), Choice::One(131634));
        // The series' name in front of ours is not our name: the first film, a year off, is not taken for the second…
        let second = names(&["Голодные игры - Часть вторая", "|Голодные игры"]);
        assert_eq!(choose(Kind::Movie, &second, Some(2013), &hunger), Choice::Unlike);
        // …but the one film of our year that begins with it is.
        let with_second =
            [hunger.clone(), vec![film(101299, "Голодные игры: И вспыхнет пламя", "The Hunger Games: Catching Fire", "2013-11-15")]]
                .concat();
        assert_eq!(choose(Kind::Movie, &second, Some(2013), &with_second), Choice::One(101299));
        // The front of a name that is no series the film is kept in says nothing about which film it is.
        let loose = names(&["Голодные игры - Часть вторая", "~Голодные игры"]);
        assert_eq!(choose(Kind::Movie, &loose, Some(2013), &with_second), Choice::Unlike);
        let love = vec![film(7, "Любовь и голуби", "Любовь и голуби", "2020-01-01")];
        assert_eq!(choose(Kind::Movie, &names(&["Любовь. Свадьба. Повтор", "~Любовь"]), Some(2020), &love), Choice::Unlike);
        // A title that only begins with ours, of our year, is ours: the file left the subtitle out.
        let avengers = vec![
            film(8, "Мстители: Эра Альтрона", "Avengers: Age of Ultron", "2015-04-22"),
            film(9, "Мстители", "The Avengers", "2012-04-25"),
        ];
        assert_eq!(choose(Kind::Movie, &names(&["Мстители"]), Some(2015), &avengers), Choice::One(8));
        // Of two answers with our name, the one of our year is ours, wherever it stands in the list.
        let remakes = vec![film(1, "Оно", "It", "2017-09-06"), film(3, "Оно", "It", "2016-01-01"), film(2, "Оно", "It", "1990-11-18")];
        assert_eq!(choose(Kind::Movie, &names(&["Оно"]), Some(2016), &remakes), Choice::One(3));
        assert_eq!(choose(Kind::Movie, &names(&["Оно"]), Some(1991), &remakes), Choice::One(2));
        assert_eq!(choose(Kind::Movie, &names(&["Оно"]), Some(2018), &remakes), Choice::One(1));
        // The year tells the parts of a series apart even under the series' name alone.
        assert_eq!(choose(Kind::Movie, &names(&["Голодные игры"]), Some(2014), &hunger), Choice::One(131631));
        assert_eq!(choose(Kind::Movie, &names(&["Голодные игры"]), Some(2012), &hunger), Choice::One(70160));
        // The name in either language will do, and a year one off (a release that crossed New Year).
        assert_eq!(choose(Kind::Movie, &names(&["The Hunger Games"]), Some(2011), &hunger), Choice::One(70160));
        // Without a year, a name that several films begin with is not enough…
        assert_eq!(
            choose(Kind::Movie, &names(&["Голодные игры"]), None, &hunger),
            Choice::One(70160),
            "…but the one film called exactly that is"
        );
        // A film of the right name and the wrong year is another film.
        assert_eq!(choose(Kind::Movie, &names(&["Голодные игры"]), Some(1999), &hunger), Choice::Unlike);
        // Two remakes of one name, no year on the file: a person has to say.
        let two = vec![film(1, "Оно", "It", "2017-09-06"), film(2, "Оно", "It", "1990-11-18")];
        assert_eq!(choose(Kind::Movie, &names(&["Оно"]), None, &two), Choice::Several);
        assert_eq!(choose(Kind::Movie, &names(&["Оно"]), Some(1990), &two), Choice::One(2));
        // Two films of one year that both begin like ours: not plain either.
        let alike = vec![film(1, "Тор: Рагнарёк", "Thor: Ragnarok", "2017-10-02"), film(2, "Тор: Команда", "Team Thor", "2017-08-28")];
        assert_eq!(choose(Kind::Movie, &names(&["Тор"]), Some(2017), &alike), Choice::Several);
        // Answers that have nothing to do with it are no answer.
        assert_eq!(choose(Kind::Movie, &names(&["Домашнее видео"]), Some(2015), &hunger), Choice::Unlike);
        assert_eq!(choose(Kind::Movie, &names(&["Heat"]), Some(1995), &[]), Choice::Nothing);
        // Shows go by their own fields.
        let shows = vec![json!({ "id": 1396, "name": "Во все тяжкие", "original_name": "Breaking Bad", "first_air_date": "2008-01-20" })];
        assert_eq!(choose(Kind::Tv, &names(&["Во все тяжкие"]), None, &shows), Choice::One(1396));
        assert_eq!(choose(Kind::Tv, &names(&["Breaking Bad"]), Some(2008), &shows), Choice::One(1396));
        assert_eq!(choose(Kind::Movie, &names(&["Во все тяжкие"]), None, &shows), Choice::Unlike, "a show's fields are not a film's");
    }
}
