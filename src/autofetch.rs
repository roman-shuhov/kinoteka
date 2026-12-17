//! Looking titles up without being asked for each one.
//!
//! Nothing here runs unless the owner turns it on (Settings → Fetching
//! details) or presses "Fetch all": then every film and show that has no
//! details yet is looked up on TMDB and fetched, in the language chosen there.
//! With the switch on, the same happens after each scan, and titles are
//! fetched again when the language changes.
//!
//! A run has two parts. First the details of every title, which is quick.
//! Then, if the owner chose media for a fetch to get as well (the trailer,
//! every extra, the theme song), those are downloaded title by title, which
//! is not: a title is ticked off when its downloads are through, so a run
//! that is stopped, or a server that is restarted, carries on where it was.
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

/// Which titles a run takes on besides the ones it always does: titles never
/// looked up, titles whose details are in another language than is wanted
/// now, and titles whose media has not been gone through.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Scope {
    /// Also the titles an earlier run could not place.
    pub unplaced: bool,
    /// Also the titles whose media a run has been through: what failed to download then is tried once more.
    pub media: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Status {
    pub running: bool,
    /// What the run is busy with. `details` while titles are looked up and fetched (`done` of `total`), and `media`
    /// while their trailers, extras and music are downloaded (`media_done` of `media_total`): only these two count
    /// titles, and only while some are left. `collections` while the series, studios and people the films belong to
    /// are fetched, and `collection_media` while videos and music of studios and people are looked for.
    pub phase: &'static str,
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
    /// Titles whose media this run goes through, and how many it is through with.
    pub media_total: usize,
    pub media_done: usize,
    /// Files this run downloaded, and downloads that failed.
    pub downloaded: usize,
    pub download_failed: usize,
}

impl Status {
    /// The titles the run is through with and the titles it takes on, in the part it is busy with; none of none in
    /// the parts that count no titles. A line that says how far a run is has something to say while the first is
    /// less than the second.
    pub fn counted(&self) -> (usize, usize) {
        match self.phase {
            "details" => (self.done, self.total),
            "media" => (self.media_done, self.media_total),
            _ => (0, 0),
        }
    }
}

#[derive(Default)]
pub struct AutoFetch {
    status: Mutex<Status>,
    stop: AtomicBool,
    /// A run was asked for while one was going: go round once more when it ends.
    once_more: AtomicBool,
    /// …and that one is to take the titles an earlier run could not place, too…
    again_unplaced: AtomicBool,
    /// …or the titles whose media a run has been through.
    again_media: AtomicBool,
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
    /// Left alone, and why.
    Unsure(&'static str),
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

    /// Asks a run to end: after the title it is on, or the download it is on.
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
                if scope.unplaced {
                    self.again_unplaced.store(true, Ordering::SeqCst);
                }
                if scope.media {
                    self.again_media.store(true, Ordering::SeqCst);
                }
                return false;
            }
            *s = Status { running: true, phase: "details", started_at: Some(now()), ..Default::default() };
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
                    scope = Scope {
                        unplaced: me.again_unplaced.swap(false, Ordering::SeqCst),
                        media: me.again_media.swap(false, Ordering::SeqCst),
                    };
                };
                for flag in [&me.once_more, &me.again_unplaced, &me.again_media] {
                    flag.store(false, Ordering::SeqCst);
                }
                let done = {
                    let mut s = me.status.lock().unwrap();
                    s.running = false;
                    s.current = None;
                    s.finished_at = Some(now());
                    s.error = could_not_start.or(s.error.take());
                    s.clone()
                };
                if let Some(why) = &done.error {
                    tracing::warn!("fetching ended early: {why}");
                }
                tracing::info!(
                    "fetched details for {} of {} titles ({} need a look, {} failed); downloaded {} media files ({} failed)",
                    done.fetched,
                    done.total,
                    done.unsure,
                    done.failed,
                    done.downloaded,
                    done.download_failed
                );
                app.events.emit(
                    "fetch.finished",
                    json!({
                        "fetched": done.fetched, "unsure": done.unsure, "failed": done.failed,
                        "downloaded": done.downloaded, "download_failed": done.download_failed,
                        "stopped": done.stopped, "error": done.error,
                    }),
                );
            })
            .is_ok()
    }

    /// One pass: the details of every title that wants them, then the media.
    fn run(&self, app: &AppState, scope: Scope) -> Result<()> {
        // Without a key, or offline, nothing can be looked up: say so once instead of once per title.
        Tmdb::from_settings(&app.cfg, &app.db)?;
        self.status.lock().unwrap().phase = "details";
        let setting = lang::stored(&app.db);
        let work: Vec<i64> = {
            let c = app.db.get()?;
            let mut stmt = c.prepare(
                "SELECT i.id, i.title, i.path, i.tmdb_id, i.meta_lang, i.fetch_tried, i.meta_lang_chosen, i.credits_lang,
                        json_extract(i.locks, '$.credits')
                 FROM items i JOIN libraries l ON l.id=i.library_id
                 WHERE i.kind IN ('movie', 'show') AND l.kind IN ('movies', 'shows') ORDER BY i.added_at DESC, i.id DESC",
            )?;
            type Row = (i64, String, String, Option<i64>, Option<String>, Option<i64>, bool, Option<String>, Option<String>);
            let rows = stmt.query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?))
            })?;
            rows.collect::<rusqlite::Result<Vec<Row>>>()?
                .into_iter()
                .filter(|(_, title, path, tmdb_id, meta_lang, tried, chosen, names, lock)| match tmdb_id {
                    // Known which title it is: fetch if that was never done, or was done in another
                    // language than is wanted now (a language someone chose for it by hand stays), or
                    // if its cast is still named in another language than its texts.
                    Some(_) => match meta_lang {
                        None => tried.is_none() || scope.unplaced,
                        Some(has) => {
                            (!*chosen && *has != lang::for_title(&setting, path, title).tag)
                                || names_in_another_language(has, names.as_deref(), lock.as_deref())
                        }
                    },
                    None => tried.is_none() || scope.unplaced,
                })
                .map(|row| row.0)
                .collect()
        };
        self.status.lock().unwrap().total += work.len();
        let mut errors_in_a_row = 0;
        for id in work {
            if self.stop.load(Ordering::SeqCst) {
                self.status.lock().unwrap().stopped = true;
                return Ok(());
            }
            let outcome = self.one(app, id, true);
            let mut s = self.status.lock().unwrap();
            s.done += 1;
            match outcome {
                Ok(Outcome::Fetched) => s.fetched += 1,
                Ok(Outcome::Unsure(_)) => s.unsure += 1,
                Ok(Outcome::Skipped) => {}
                Err(e) => {
                    s.failed += 1;
                    tracing::warn!("fetching details for item {id}: {}", e.message());
                    errors_in_a_row += 1;
                    if errors_in_a_row >= 3 {
                        // The key was rejected, TMDB wants a pause, or the network is gone: the rest would fail the same way.
                        s.error = Some(e.message());
                        return Ok(());
                    }
                    continue;
                }
            }
            errors_in_a_row = 0;
        }
        // The titles are through; what follows counts none of them, and says so.
        self.between("collections");
        // The sets their films are in, for the pages of the series: those fetched before sets were too.
        crate::sets::catch_up(app);
        // The studios, directors and actors with collections of their own, with their logos and faces: before the
        // videos, which take long.
        crate::subjects::catch_up(app, &self.stop);
        let kinds = crate::pull::media_setting(&app.db);
        if !kinds.is_empty() {
            self.media_pass(app, &kinds, scope.media)?;
        }
        // Their videos after the titles' own, so that they do not keep the titles' waiting.
        if !kinds.is_empty() {
            self.between("collection_media");
            crate::subjects::catch_up_videos(app, &self.stop);
        }
        Ok(())
    }

    /// The run is on to a part that counts no titles: the series, studios and people, or their videos.
    fn between(&self, phase: &'static str) {
        let mut s = self.status.lock().unwrap();
        s.phase = phase;
        s.current = None;
    }

    /// The second part of a run: for every title that is known to TMDB, the
    /// media a fetch was told to get as well. One title at a time, and a
    /// title is ticked off (`media_kinds`) when its downloads are through,
    /// whether they all succeeded or not; `again` goes through the ticked ones too.
    fn media_pass(&self, app: &AppState, kinds: &[String], again: bool) -> Result<()> {
        if !downloader_there(app) {
            tracing::warn!("a fetch is told to get media as well, but yt-dlp is not installed: nothing is downloaded");
            return Ok(());
        }
        let work: Vec<(i64, String)> = {
            let c = app.db.get()?;
            titles_wanting_media(&c, kinds, again)?
        };
        if work.is_empty() {
            // No title wants any: the run does not say it is getting media of none of none.
            return Ok(());
        }
        {
            let mut s = self.status.lock().unwrap();
            s.phase = "media";
            s.media_total = s.media_done + work.len();
        }
        let keep_free = crate::pull::keep_free_gb(&app.db);
        let (mut lookups_failed, mut downloads_failed) = (0, 0);
        for (id, title) in work {
            // A scan found something new meanwhile: its details come first, and this carries on after them.
            if self.once_more.load(Ordering::SeqCst) {
                break;
            }
            if self.stop.load(Ordering::SeqCst) {
                self.status.lock().unwrap().stopped = true;
                break;
            }
            if let Some(why) = disk_low(app, keep_free) {
                self.status.lock().unwrap().error = Some(why);
                break;
            }
            self.status.lock().unwrap().current = Some(title);
            match self.media_of(app, id, kinds, keep_free) {
                Ok((came, end)) => {
                    lookups_failed = 0;
                    let mut s = self.status.lock().unwrap();
                    s.downloaded += came.done;
                    s.download_failed += came.failed;
                    match end {
                        End::Stopped => {
                            s.stopped = true;
                            break;
                        }
                        End::NoRoom(why) => {
                            s.error = Some(why);
                            break;
                        }
                        End::Through => {}
                    }
                    s.media_done += 1;
                    downloads_failed = if came.done > 0 { 0 } else { downloads_failed + came.failed };
                    if downloads_failed >= 5 {
                        // The far end refuses, or the downloader is broken: the rest would go the same way.
                        s.error =
                            Some(format!("five downloads in a row failed ({})", came.why.unwrap_or_else(|| "no reason given".into())));
                        break;
                    }
                }
                Err(e) => {
                    tracing::warn!("looking up media for item {id}: {}", e.message());
                    lookups_failed += 1;
                    let mut s = self.status.lock().unwrap();
                    s.failed += 1;
                    if lookups_failed >= 3 {
                        s.error = Some(e.message());
                        break;
                    }
                }
            }
        }
        Ok(())
    }

    /// Downloads one title's media and waits for it. Gives what came of it
    /// and how the wait ended. Only a title whose downloads are through is
    /// ticked off; where the run was stopped or the disk ran low meanwhile,
    /// what still waited is taken out of the queue and the title is gone
    /// through again by a later run.
    fn media_of(&self, app: &AppState, id: i64, kinds: &[String], keep_free: u64) -> Result<(Came, End)> {
        let wanted = match app.pull.wanted_of(id, kinds) {
            Ok(wanted) => wanted,
            Err(AppError::NotFound(_)) => return Ok((Came::default(), End::Through)), // gone since the list was made
            Err(e) => return Err(e),
        };
        let jobs: Vec<u64> = app.pull.enqueue_as(id, wanted, true)?.iter().map(|j| j.id).collect();
        let end = loop {
            let mine: Vec<crate::pull::Job> = app.pull.jobs(Some(id)).into_iter().filter(|j| jobs.contains(&j.id)).collect();
            let failed: Vec<&crate::pull::Job> = mine.iter().filter(|j| j.state == "failed").collect();
            let came = Came {
                done: mine.iter().filter(|j| j.state == "done").count(),
                failed: failed.len(),
                why: failed.last().and_then(|j| j.error.clone()),
            };
            if mine.iter().all(|j| j.finished_at.is_some()) {
                break (came, End::Through);
            }
            let early = if self.stop.load(Ordering::SeqCst) { Some(End::Stopped) } else { disk_low(app, keep_free).map(End::NoRoom) };
            if let Some(end) = early {
                // The download that is under way is left to finish; the rest of this title's wait no longer.
                app.pull.cancel(&jobs);
                return Ok((came, end));
            }
            std::thread::sleep(std::time::Duration::from_millis(400));
        };
        app.db.get()?.execute("UPDATE items SET media_kinds=?2 WHERE id=?1", params![id, kinds.join(",")])?;
        Ok(end)
    }

    /// Looks one title up and fetches it if it is plain which title it is.
    /// `shown`: the title is named as the one a run is on.
    fn one(&self, app: &AppState, id: i64, shown: bool) -> Result<Outcome> {
        let info: ItemInfo = match item_info(&*app.db.get()?, id) {
            Ok(info) => info,
            Err(_) => return Ok(Outcome::Skipped), // gone since the list was made
        };
        if shown {
            self.status.lock().unwrap().current = Some(info.title.clone());
        }
        let (found, named_in) = match info.tmdb_id {
            Some(tmdb_id) => (Choice::One(tmdb_id), None),
            None => self.look_up(app, &info)?,
        };
        // Found as a Russian name spelled in Latin letters: with the language on "auto", its details are in Russian too.
        let language = named_in.filter(|_| lang::stored(&app.db) == lang::AUTO);
        let note = match found {
            Choice::One(tmdb_id) => match fetch_into(app, id, tmdb_id, language.as_deref(), false) {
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
        Ok(Outcome::Unsure(note))
    }

    /// One title, at one click: its details if it is plain which title it
    /// is, and then the media a fetch also gets. Gives why it was left alone,
    /// if it was, and how many downloads were queued.
    pub fn fetch_one(&self, app: &AppState, id: i64) -> Result<(Option<&'static str>, usize)> {
        // Says why not, where it cannot be done: no such title, or one that is no film or show.
        item_info(&*app.db.get()?, id)?;
        let why = match self.one(app, id, false)? {
            Outcome::Fetched => None,
            Outcome::Unsure(why) => Some(why),
            Outcome::Skipped => return Err(AppError::not_found("item not found")),
        };
        let queued = if why.is_none() { media_after_fetch(app, id) } else { 0 };
        Ok((why, queued))
    }

    /// Searches TMDB under each name the title goes by, until one search gives a plain answer. Says the language
    /// the title turned out to be named in, where that is not what its letters say: Russian, for a Russian name
    /// spelled in Latin letters.
    fn look_up(&self, app: &AppState, info: &ItemInfo) -> Result<(Choice, Option<String>)> {
        let tmdb = Tmdb::from_settings(&app.cfg, &app.db)?;
        if let Some(imdb) = &info.imdb_id {
            // An id from an NFO file or a folder tag says more than any name.
            if let Some(id) = tmdb.find_by_imdb(info.kind, imdb)? {
                return Ok((Choice::One(id), None));
            }
        }
        let names = names_of(info);
        let named_in = lang::for_title(lang::AUTO, &info.path, &info.title).tag;
        let wanted = lang::for_title(&lang::stored(&app.db), &info.path, &info.title).tag;
        let mut least = Choice::Nothing;
        for language in search_languages(&named_in, &wanted) {
            let tmdb = tmdb.clone().in_language(&language);
            for name in names.to_search() {
                match choose(info.kind, &names, info.year, &tmdb.search(info.kind, &name, info.year)?) {
                    Choice::One(id) => return Ok((Choice::One(id), None)),
                    Choice::Several => least = Choice::Several,
                    Choice::Unlike if least == Choice::Nothing => least = Choice::Unlike,
                    _ => {}
                }
            }
        }
        // A Russian name spelled in Latin letters: looked for as Russian spells it, in Russian. An answer is taken
        // only when its name is the same name spelled another way.
        if !names.russian.is_empty() {
            let ru = lang::tmdb_tag("ru");
            let tmdb = tmdb.clone().in_language(&ru);
            for (latin, cyrillic) in &names.russian {
                for query in crate::translit::queries(cyrillic) {
                    match choose_spelled(info.kind, latin, info.year, &tmdb.search(info.kind, &query, info.year)?) {
                        Some(Choice::One(id)) => return Ok((Choice::One(id), Some(ru))),
                        Some(_) => least = Choice::Several,
                        None => {}
                    }
                }
            }
        }
        Ok((least, None))
    }
}

/// Among TMDB's answers, the title whose name, in either alphabet, is `latin` spelled another way; of the year, where
/// it is known (or the next or last, as release dates differ by country). None when no answer spells the name.
fn choose_spelled(kind: Kind, latin: &str, year: Option<i32>, results: &[Value]) -> Option<Choice> {
    let key = crate::translit::skeleton(latin);
    if key.chars().count() < 3 {
        return None;
    }
    let (title, original, date) = match kind {
        Kind::Movie => ("title", "original_title", "release_date"),
        Kind::Tv => ("name", "original_name", "first_air_date"),
    };
    let mut same: Vec<(i64, Option<i32>)> = Vec::new();
    for r in results {
        let spelled = [title, original].iter().filter_map(|f| r[*f].as_str()).any(|t| crate::translit::skeleton(t) == key);
        if let (true, Some(id)) = (spelled, r["id"].as_i64()) {
            if !same.iter().any(|(i, _)| *i == id) {
                same.push((id, r[date].as_str().and_then(|d| d.get(0..4)).and_then(|y| y.parse().ok())));
            }
        }
    }
    let pick = |ids: Vec<i64>| match ids.len() {
        0 => None,
        1 => Some(Choice::One(ids[0])),
        _ => Some(Choice::Several),
    };
    match year {
        Some(y) => pick(same.iter().filter(|(_, ry)| *ry == Some(y)).map(|(id, _)| *id).collect())
            .or_else(|| pick(same.iter().filter(|(_, ry)| ry.is_some_and(|r| (r - y).abs() == 1)).map(|(id, _)| *id).collect())),
        None => pick(same.iter().map(|(id, _)| *id).collect()),
    }
}

/// The rules a title is looked up by, numbered. 2: searched for in the
/// language its file is named in.
const LOOKUP_RULES: u32 = 2;

/// Titles an earlier run could not place are worth another look once the
/// rules change: one of them may be plain now. This marks them as never
/// looked up, once per change, and says how many there were. Fetch all, or
/// the run after the next scan, then takes them like any new title.
pub fn look_again_after_new_rules(db: &crate::db::Db) -> Result<usize> {
    if db.setting("fetch.rules").and_then(|v| v.parse::<u32>().ok()).unwrap_or(1) >= LOOKUP_RULES {
        return Ok(0);
    }
    let again =
        db.get()?.execute("UPDATE items SET fetch_tried=NULL, fetch_note=NULL WHERE meta_lang IS NULL AND fetch_tried IS NOT NULL", [])?;
    db.set_setting("fetch.rules", &LOOKUP_RULES.to_string())?;
    Ok(again)
}

/// The languages to search TMDB in for a title, in turn. TMDB answers a
/// search with each film's name in the language asked for, and it is those
/// names that are held against the title's own. So the first is the language
/// the title is named in on disk, whatever language its details are wanted
/// in: asked in English, "Голодные игры" comes back as "The Hunger Games",
/// which is not what the file is called. The language wanted comes second,
/// for names whose letters do not tell their language: a film called
/// "Les Évadés" is found in French, if French is what is wanted.
fn search_languages(named_in: &str, wanted: &str) -> Vec<String> {
    let mut languages = vec![named_in.to_string()];
    if wanted != named_in {
        languages.push(wanted.to_string());
    }
    languages
}

/// What came of one title's downloads: files that arrived, downloads that failed, and why the last of those did.
#[derive(Default)]
struct Came {
    done: usize,
    failed: usize,
    why: Option<String>,
}

/// How the wait for one title's downloads ended.
enum End {
    /// They are all through, well or badly.
    Through,
    /// The run was stopped meanwhile.
    Stopped,
    /// The disk ran low meanwhile, and this is how it is said.
    NoRoom(String),
}

/// Says so when the disk the server keeps its data on has less room left
/// than a run over the library is to leave (`keep_gb`; nought: no such limit).
pub(crate) fn disk_low(app: &AppState, keep_gb: u64) -> Option<String> {
    let free = crate::util::free_space(&app.cfg.data_dir)?;
    (free < keep_gb.saturating_mul(1 << 30)).then(|| format!("less than {keep_gb} GB is left on the disk the server keeps its data on"))
}

/// Looks whether yt-dlp is installed, and remembers the answer for the pages that show it.
pub(crate) fn downloader_there(app: &AppState) -> bool {
    let version = crate::media::tools::ytdlp_version(&app.cfg.ytdlp);
    app.tools.write().unwrap().ytdlp = version.clone();
    version.is_some()
}

/// The films and shows known to TMDB whose media a run still has to go
/// through for the kinds chosen: never done, or done before a kind was added.
/// With `again`, all of them.
pub fn titles_wanting_media(conn: &rusqlite::Connection, kinds: &[String], again: bool) -> rusqlite::Result<Vec<(i64, String)>> {
    if kinds.is_empty() {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare(
        "SELECT i.id, i.title, i.media_kinds FROM items i JOIN libraries l ON l.id=i.library_id
         WHERE i.kind IN ('movie', 'show') AND l.kind IN ('movies', 'shows') AND i.tmdb_id IS NOT NULL
         ORDER BY i.added_at DESC, i.id DESC",
    )?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<String>>(2)?)))?;
    let mut out = Vec::new();
    for row in rows {
        let (id, title, been) = row?;
        let been: Vec<&str> = been.as_deref().unwrap_or("").split(',').collect();
        // "extras" is every video TMDB lists, the trailer among them.
        let covered = |kind: &str| been.contains(&kind) || (kind == "trailer" && been.contains(&"extras"));
        if again || !kinds.iter().all(|k| covered(k)) {
            out.push((id, title));
        }
    }
    Ok(out)
}

/// After a title was fetched by hand or at one click: queues the media a
/// fetch also gets, ahead of what a run over the library has waiting. Gives
/// how many downloads were queued; a lookup that fails is only logged, the
/// details are there all the same.
pub fn media_after_fetch(app: &AppState, id: i64) -> usize {
    let kinds = crate::pull::media_setting(&app.db);
    if kinds.is_empty() || app.cfg.offline || !downloader_there(app) {
        return 0;
    }
    match app.pull.wanted_of(id, &kinds).and_then(|wanted| app.pull.enqueue_as(id, wanted, false)) {
        Ok(jobs) => jobs.len(),
        Err(e) => {
            tracing::warn!("media for item {id} could not be queued: {}", e.message());
            0
        }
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

/// When the language wanted for titles changes, every title fetched in that language before takes back what
/// that fetch found, at once and without TMDB; the others still wait for a fetch. Gives how many changed.
pub fn use_kept_languages(app: &AppState) -> Result<usize> {
    let setting = lang::stored(&app.db);
    let wanted: Vec<(i64, String)> = {
        let c = app.db.get()?;
        let mut stmt = c.prepare(
            "SELECT i.id, i.title, i.path, i.meta_lang FROM items i JOIN libraries l ON l.id=i.library_id
             WHERE i.kind IN ('movie', 'show') AND l.kind IN ('movies', 'shows') AND i.meta_lang IS NOT NULL AND i.meta_lang_chosen=0
               AND EXISTS (SELECT 1 FROM texts t WHERE t.item_id=i.id AND t.lang<>i.meta_lang)",
        )?;
        let rows =
            stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .filter_map(|(id, title, path, has)| {
                let wanted = lang::for_title(&setting, &path, &title).tag;
                (wanted != has).then_some((id, wanted))
            })
            .collect()
    };
    let mut changed = Vec::new();
    for (id, language) in wanted {
        let mut c = app.db.get()?;
        let tx = c.transaction()?;
        if crate::api::fetch::use_kept(&tx, id, &language)? {
            tx.commit()?;
            changed.push(id);
        }
    }
    for &id in &changed {
        let payload = app.db.get().map(|c| crate::api::items::item_event(&c, id)).unwrap_or(Value::Null);
        app.events.emit("item.updated", payload);
    }
    Ok(changed.len())
}

/// Whether a title's cast and crew are named in another language than its texts are in: the language was
/// chosen again and its texts put back from what an earlier fetch kept, while the names were last fetched in
/// another. Names someone typed are theirs and never count.
fn names_in_another_language(meta_lang: &str, credits_lang: Option<&str>, credits_lock: Option<&str>) -> bool {
    credits_lock != Some("manual") && credits_lang.is_some_and(|names| names != meta_lang)
}

/// How many films and shows a run would take on now: those never looked up,
/// and those whose details, or the names of whose cast, are in another language than is wanted now.
pub fn waiting(conn: &rusqlite::Connection, setting: &str) -> rusqlite::Result<(i64, i64)> {
    let mut stmt = conn.prepare(
        "SELECT i.title, i.path, i.meta_lang, i.meta_lang_chosen, i.credits_lang, json_extract(i.locks, '$.credits'), i.tmdb_id
         FROM items i JOIN libraries l ON l.id=i.library_id
         WHERE i.kind IN ('movie', 'show') AND l.kind IN ('movies', 'shows') AND (i.meta_lang IS NOT NULL OR i.fetch_tried IS NULL)",
    )?;
    type Row = (String, String, Option<String>, bool, Option<String>, Option<String>, Option<i64>);
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))?;
    let (mut new, mut other_language) = (0, 0);
    for row in rows {
        let (title, path, meta_lang, chosen, names, lock, tmdb): Row = row?;
        match meta_lang {
            None => new += 1,
            Some(has) if !chosen && has != lang::for_title(setting, &path, &title).tag => other_language += 1,
            Some(has) if tmdb.is_some() && names_in_another_language(&has, names.as_deref(), lock.as_deref()) => other_language += 1,
            Some(_) => {}
        }
    }
    Ok((new, other_language))
}

/// What a newer server puts right, once, in a library an older one fetched. 1: says which language each title's
/// cast is named in, and lets go of languages the look-up itself had marked as chosen by hand.
const FETCH_FIXES: u32 = 1;

/// Brings what earlier versions wrote down about fetched titles in line with how it is kept now. Runs once after
/// an update, asks TMDB nothing, and gives how many titles now wait for a fetch because of it.
///
/// Titles fetched before the names of a cast were kept for each language say nothing about the language of their
/// names. Their letters tell: a title whose texts are in English and whose cast is named in Cyrillic took its
/// texts back from an earlier fetch when the language was chosen again, and its names stayed. Such a title is
/// marked, and the next run fetches it again.
///
/// A film found as a Russian name spelled in Latin letters got its details in Russian, and was marked as if
/// someone had chosen Russian for it by hand, so it stayed in Russian whatever language was chosen later.
pub fn put_right_after_update(db: &crate::db::Db) -> Result<usize> {
    if db.setting("fetch.fixes").and_then(|v| v.parse::<u32>().ok()).unwrap_or(0) >= FETCH_FIXES {
        return Ok(0);
    }
    let mut c = db.get()?;
    let tx = c.transaction()?;
    let mut waiting = 0;
    let fetched: Vec<(i64, String, Option<String>)> = {
        let mut stmt = tx.prepare(
            "SELECT id, meta_lang, json_extract(locks, '$.credits') FROM items WHERE meta_lang IS NOT NULL AND credits_lang IS NULL",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for (id, meta_lang, lock) in fetched {
        let names: Vec<String> = {
            let mut stmt = tx.prepare_cached("SELECT pe.name FROM credits cr JOIN people pe ON pe.id=cr.person_id WHERE cr.item_id=?1")?;
            let rows = stmt.query_map([id], |r| r.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let names_lang = names_language(&meta_lang, &names);
        waiting += usize::from(names_in_another_language(&meta_lang, Some(&names_lang), lock.as_deref()));
        tx.execute("UPDATE items SET credits_lang=?2 WHERE id=?1", params![id, names_lang])?;
    }
    let pinned: Vec<i64> = {
        let mut stmt =
            tx.prepare("SELECT id FROM items WHERE meta_lang_chosen=1 AND meta_lang LIKE 'ru%' AND kind IN ('movie', 'show')")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for id in pinned {
        // Only the look-up finds a title this way: a person who picks a language picks it in the dialog.
        let found_by_spelling = item_info(&tx, id).is_ok_and(|info| !names_of(&info).russian.is_empty());
        if found_by_spelling {
            tx.execute("UPDATE items SET meta_lang_chosen=0 WHERE id=?1", [id])?;
            waiting += 1;
        }
    }
    tx.commit()?;
    db.set_setting("fetch.fixes", &FETCH_FIXES.to_string())?;
    Ok(waiting)
}

/// The language a cast's names are in, as far as their letters tell, given the language the title's texts are in.
/// Names written the way that language is written are taken to be in it. TMDB leaves a name in Latin letters
/// where nobody has written it in the language asked for, so a few Latin names among Cyrillic ones say nothing;
/// a whole cast in Latin letters under Russian texts does.
fn names_language(meta_lang: &str, names: &[String]) -> String {
    if names.is_empty() {
        return meta_lang.to_string();
    }
    let all = names.join(" ");
    if lang::written_like(meta_lang, &all) {
        return meta_lang.to_string();
    }
    match lang::of_script(&all) {
        Some(code) => lang::tmdb_tag(code),
        None if names.len() >= 5 => lang::FALLBACK.to_string(),
        None => meta_lang.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_counts_titles_only_in_the_parts_that_have_them() {
        let run = Status { running: true, phase: "details", done: 3, total: 40, media_done: 1, media_total: 9, ..Default::default() };
        assert_eq!(run.counted(), (3, 40));
        assert_eq!(Status { phase: "media", ..run.clone() }.counted(), (1, 9));
        // Busy with the series, studios and people, or their videos: the titles are through, and none are counted.
        assert_eq!(Status { phase: "collections", ..run.clone() }.counted(), (0, 0));
        assert_eq!(Status { phase: "collection_media", ..run }.counted(), (0, 0));
    }

    #[test]
    fn a_russian_name_spelled_in_latin_letters_is_taken_only_when_it_is_the_same_name() {
        let answers = vec![
            json!({"id": 1, "title": "Тайная жизнь домашних животных", "original_title": "The Secret Life of Pets", "release_date": "2016-06-18"}),
            json!({"id": 2, "title": "Тайная жизнь домашних животных 2", "original_title": "The Secret Life of Pets 2", "release_date": "2019-05-24"}),
            json!({"id": 3, "title": "Тайная жизнь пчёл", "original_title": "The Secret Life of Bees", "release_date": "2008-09-17"}),
        ];
        let spelled = "Tainaya zhizn` domashnih zhyvotnyh";
        assert_eq!(choose_spelled(Kind::Movie, spelled, Some(2016), &answers), Some(Choice::One(1)));
        assert_eq!(
            choose_spelled(Kind::Movie, spelled, Some(2017), &answers),
            Some(Choice::One(1)),
            "a year off, as dates differ by country"
        );
        assert_eq!(choose_spelled(Kind::Movie, spelled, None, &answers), Some(Choice::One(1)));
        assert_eq!(choose_spelled(Kind::Movie, spelled, Some(2010), &answers), None, "the name, but not of that year");
        assert_eq!(choose_spelled(Kind::Movie, "Tainaya zhizn", None, &answers), None, "a name that is only the start of theirs");
        assert_eq!(choose_spelled(Kind::Movie, "Big Buck Bunny", None, &answers), None);
    }

    fn film(id: i64, title: &str, original: &str, date: &str) -> Value {
        json!({ "id": id, "title": title, "original_title": original, "release_date": date })
    }

    #[test]
    fn new_rules_give_unplaced_titles_another_look_once() {
        let tmp = tempfile::tempdir().unwrap();
        let db = crate::db::Db::open(&tmp.path().join("kinoteka.db")).unwrap();
        {
            let conn = db.get().unwrap();
            conn.execute("INSERT INTO libraries(name, kind, paths, created_at) VALUES ('Movies', 'movies', '[]', 0)", []).unwrap();
            // One a run could not place, one that was fetched, one never looked up.
            for (title, tried, language) in [("Left", Some(5), None), ("Fetched", Some(5), Some("en-US")), ("New", None, None)] {
                conn.execute(
                    "INSERT INTO items(library_id, kind, title, sort_title, search, path, added_at, updated_at, fetch_tried, fetch_note, meta_lang)
                     VALUES (1, 'movie', ?1, ?1, ?1, ?1, 0, 0, ?2, ?3, ?4)",
                    params![title, tried, tried.map(|_| "a note"), language],
                )
                .unwrap();
            }
        }
        let tried = |db: &crate::db::Db| -> Vec<(String, Option<i64>, Option<String>)> {
            let conn = db.get().unwrap();
            let mut stmt = conn.prepare("SELECT title, fetch_tried, fetch_note FROM items ORDER BY id").unwrap();
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
            rows.flatten().collect()
        };
        assert_eq!(look_again_after_new_rules(&db).unwrap(), 1);
        assert_eq!(
            tried(&db),
            [("Left".into(), None, None), ("Fetched".into(), Some(5), Some("a note".into())), ("New".into(), None, None)]
        );
        // Once: a title left unplaced under these rules stays so until they change again.
        db.get().unwrap().execute("UPDATE items SET fetch_tried=9, fetch_note='still unsure' WHERE title='Left'", []).unwrap();
        assert_eq!(look_again_after_new_rules(&db).unwrap(), 0);
        assert_eq!(tried(&db)[0], ("Left".into(), Some(9), Some("still unsure".into())));
    }

    #[test]
    fn letters_tell_which_language_a_cast_is_named_in() {
        let names = |list: &[&str]| list.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let russian = names(&["Джонни Депп", "Кира Найтли", "Geoffrey Rush", "Гор Вербински"]);
        let english = names(&["Johnny Depp", "Keira Knightley", "Geoffrey Rush", "Gore Verbinski", "Orlando Bloom"]);
        assert_eq!(names_language("en-US", &russian), "ru-RU", "English texts over a cast named in Russian");
        assert_eq!(names_language("ru-RU", &russian), "ru-RU", "a few names TMDB has only in Latin letters say nothing");
        assert_eq!(names_language("uk-UA", &russian), "uk-UA", "Cyrillic under a language written in Cyrillic is taken as it");
        assert_eq!(names_language("en-US", &english), "en-US");
        assert_eq!(names_language("ru-RU", &english), "en-US", "a whole cast in Latin letters under Russian texts");
        assert_eq!(names_language("ru-RU", &english[..2]), "ru-RU", "two names are too few to tell");
        assert_eq!(names_language("ja-JP", &[]), "ja-JP");
    }

    #[test]
    fn an_older_library_is_put_right_once_and_its_names_are_fetched_again() {
        let tmp = tempfile::tempdir().unwrap();
        let db = crate::db::Db::open(&tmp.path().join("kinoteka.db")).unwrap();
        {
            let conn = db.get().unwrap();
            conn.execute_batch(
                "INSERT INTO libraries(id, name, kind, created_at) VALUES(1, 'Movies', 'movies', 0);
                 INSERT INTO items(id, library_id, kind, title, sort_title, search, path, added_at, updated_at, tmdb_id, meta_lang, meta_lang_chosen) VALUES
                   (1, 1, 'movie', 'Pirates of the Caribbean', 'p', 'p', '/m/Pirates.of.the.Caribbean.2003.mkv', 0, 0, 22, 'en-US', 0),
                   (2, 1, 'movie', 'Heat', 'h', 'h', '/m/Heat (1995).mkv', 0, 0, 949, 'en-US', 0),
                   (3, 1, 'movie', 'Ледниковый период 5', 'l', 'l', '/m/Lednikovyj.period.Stolknovenie.neizbezhno.2016.RUS.BDRip.avi', 0, 0, 278154, 'ru-RU', 1),
                   (4, 1, 'movie', 'Зелёная миля', 'z', 'z', '/m/The Green Mile (1999).mkv', 0, 0, 497, 'ru-RU', 1),
                   (5, 1, 'movie', 'Unfetched', 'u', 'u', '/m/Unfetched.mkv', 0, 0, NULL, NULL, 0),
                   (6, 1, 'movie', 'Typed', 't', 't', '/m/Typed (2000).mkv', 0, 0, 7, 'en-US', 0);
                 UPDATE items SET locks='{\"credits\":\"manual\"}' WHERE id=6;
                 INSERT INTO people(id, name) VALUES(1, 'Джонни Депп'), (2, 'Кира Найтли'), (3, 'Al Pacino'), (4, 'Рэй Романо'), (5, 'Том Хэнкс');
                 INSERT INTO credits(item_id, person_id, role) VALUES(1, 1, 'actor'), (1, 2, 'actor'), (2, 3, 'actor'), (3, 4, 'actor'), (4, 5, 'actor'), (6, 1, 'actor');",
            )
            .unwrap();
        }
        let state = |db: &crate::db::Db| -> Vec<(i64, Option<String>, bool)> {
            let conn = db.get().unwrap();
            let mut stmt = conn.prepare("SELECT id, credits_lang, meta_lang_chosen FROM items ORDER BY id").unwrap();
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
            rows.flatten().collect()
        };
        assert_eq!(waiting(&db.get().unwrap(), "en-US").unwrap(), (1, 0), "before: nothing looks amiss");
        // Pirates is in English with its cast in Russian; the film found by its spelled Russian name is let go of;
        // the one someone chose Russian for (a name no look-up would spell) keeps its language.
        assert_eq!(put_right_after_update(&db).unwrap(), 2);
        assert_eq!(
            state(&db),
            [
                (1, Some("ru-RU".into()), false),
                (2, Some("en-US".into()), false),
                (3, Some("ru-RU".into()), false),
                (4, Some("ru-RU".into()), true),
                (5, None, false),
                (6, Some("ru-RU".into()), false),
            ]
        );
        // English is chosen: Pirates for its names, the Ice Age for its texts; names someone typed never count.
        assert_eq!(waiting(&db.get().unwrap(), "en-US").unwrap(), (1, 2));
        // With each title in its own language the Ice Age stays Russian, as its title is.
        assert_eq!(waiting(&db.get().unwrap(), "auto").unwrap(), (1, 1));
        // Once: what is fetched from now on says its own language.
        db.get().unwrap().execute("UPDATE items SET credits_lang=NULL WHERE id=2", []).unwrap();
        assert_eq!(put_right_after_update(&db).unwrap(), 0);
        assert_eq!(state(&db)[1], (2, None, false));
    }

    #[test]
    fn a_title_is_searched_for_in_the_language_of_its_name() {
        // Named in Russian, wanted in English: asked in English its names would come back in English and match nothing.
        let named = |path: &str| lang::for_title(lang::AUTO, path, "").tag;
        assert_eq!(search_languages(&named("/films/Голодные игры (2012).mkv"), "en-US"), ["ru-RU", "en-US"]);
        // One language for both is asked once.
        assert_eq!(search_languages(&named("/films/Голодные игры (2012).mkv"), "ru-RU"), ["ru-RU"]);
        assert_eq!(search_languages(&named("/films/Heat (1995).mkv"), "en-US"), ["en-US"]);
        // Latin letters do not tell French from English: English first, then the language wanted.
        assert_eq!(search_languages(&named("/films/Les Évadés (1994).mkv"), "fr-FR"), ["en-US", "fr-FR"]);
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
            Names { own, fronts: marked("~"), series: marked("|"), russian: Vec::new() }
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
