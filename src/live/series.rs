//! Recording a series every week.
//!
//! One press on a programme in the guide ("Every week") writes down a rule: this channel, this programme, around
//! this day and time. From then on the server looks through the guide by itself, finds each airing of it (the name
//! is matched without the guide's marks and numbers, so "МастерШеф. 12 выпуск" is "МастерШеф"; the time may move by
//! the rule's slack, three hours either way unless set otherwise), and writes it down to be recorded as if it had
//! been pressed. A recording made by a rule goes on its own into the rule's show, in a library of shows, as an
//! episode (its numbers where the guide gives them, else the day it was on), and stays listed under Recordings too.
//!
//! When the guide already reaches the day the series is usually on and has no airing of it around then, the rule says
//! so (`missing`), days ahead as a rule, so that someone can look for it by hand; plugins hear `series.missing`.

use super::{channel, dvr, moves, Channel, Listed};
use crate::api::App;
use crate::error::{AppError, Result};
use crate::util::{norm_title, now};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;

/// How far ahead the guide is looked through.
const AHEAD: i64 = 15 * 86_400;
/// Minutes in a week, for the distance between two moments of the week.
const WEEK_MINUTES: i64 = 7 * 1440;
/// The slack a rule starts with, in minutes either side of its usual time.
pub const SLACK: i64 = 180;
/// The most rules there may be.
const MOST: i64 = 200;
/// How often the guide is looked through for every rule, besides when a guide was read and when a rule changes.
const EVERY: Duration = Duration::from_secs(15 * 60);

#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    pub id: i64,
    pub channel_id: Option<i64>,
    pub channel_name: String,
    pub title: String,
    pub key: String,
    /// 0 is Sunday; empty: any day.
    pub weekdays: Vec<u32>,
    /// Minute of the day; None: any time.
    pub minute: Option<i64>,
    pub slack: i64,
    pub file_into: Option<i64>,
    pub file: bool,
    pub show: Option<i64>,
    pub created_at: i64,
    pub warned_for: Option<i64>,
}

const COLUMNS: &str =
    "id, channel_id, channel_name, title, match_key, weekdays, minute, slack, file_into, file, show_item_id, created_at, warned_for";

fn rule(r: &rusqlite::Row) -> rusqlite::Result<Rule> {
    let days: String = r.get(5)?;
    Ok(Rule {
        id: r.get(0)?,
        channel_id: r.get(1)?,
        channel_name: r.get(2)?,
        title: r.get(3)?,
        key: r.get(4)?,
        weekdays: parse_days(&days),
        minute: r.get(6)?,
        slack: r.get(7)?,
        file_into: r.get(8)?,
        file: r.get(9)?,
        show: r.get(10)?,
        created_at: r.get(11)?,
        warned_for: r.get(12)?,
    })
}

fn parse_days(text: &str) -> Vec<u32> {
    let mut days: Vec<u32> = text.split(',').filter_map(|d| d.trim().parse().ok()).filter(|d| *d < 7).collect();
    days.sort_unstable();
    days.dedup();
    days
}

fn days_text(days: &[u32]) -> String {
    days.iter().map(|d| d.to_string()).collect::<Vec<_>>().join(",")
}

/// What an airing is known by: its show's name without the guide's marks, numbers and age ratings, letters and digits
/// only.
pub fn key_of(title: &str, subtitle: Option<&str>) -> String {
    norm_title(&moves::episode_of(title, subtitle).show)
}

/// The show's name as a rule keeps it.
pub fn show_of(title: &str, subtitle: Option<&str>) -> String {
    moves::episode_of(title, subtitle).show
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// A moment as the server's clock tells it: the day of the week (0 is Sunday) and the minute of the day.
pub fn week_minute(at: i64) -> Option<(u32, i64)> {
    let t = crate::os::local_time(at)?;
    let days = days_from_civil(t.year as i64, t.month as i64, t.day as i64);
    let weekday = (days + 4).rem_euclid(7) as u32;
    Some((weekday, t.hour as i64 * 60 + t.minute as i64))
}

/// How far apart two moments of the week are, in minutes, either way round.
fn apart(a: i64, b: i64) -> i64 {
    let d = (a - b).rem_euclid(WEEK_MINUTES);
    d.min(WEEK_MINUTES - d)
}

/// Whether an airing that starts at a moment of the week (day, minute) is the rule's: on one of its days around its
/// minute, a little across midnight included.
pub fn fits(rule: &Rule, weekday: u32, minute: i64) -> bool {
    let here = weekday as i64 * 1440 + minute;
    match (rule.weekdays.is_empty(), rule.minute) {
        (true, None) => true,
        (true, Some(usual)) => (0..7).any(|d| apart(here, d * 1440 + usual) <= rule.slack),
        (false, None) => rule.weekdays.contains(&weekday),
        (false, Some(usual)) => rule.weekdays.iter().any(|d| apart(here, *d as i64 * 1440 + usual) <= rule.slack),
    }
}

/// The rules of a channel, for marking its guide.
pub fn of_channel(c: &Connection, channel: i64) -> Result<Vec<Rule>> {
    let mut stmt = c.prepare(&format!("SELECT {COLUMNS} FROM live_series WHERE channel_id=?1"))?;
    let rules = stmt.query_map([channel], rule)?.collect::<rusqlite::Result<_>>()?;
    Ok(rules)
}

/// The rule an airing of a channel is recorded by, if one is: its name and its moment of the week fit.
pub fn rule_for(rules: &[Rule], title: &str, subtitle: Option<&str>, start: i64) -> Option<i64> {
    if rules.is_empty() {
        return None;
    }
    let key = key_of(title, subtitle);
    let (day, minute) = week_minute(start)?;
    rules.iter().find(|r| r.key == key && fits(r, day, minute)).map(|r| r.id)
}

/// The airings of the rule's programme on its channel the guide lists between two moments, soonest first.
fn airings(c: &Connection, rule: &Rule, ch: &Channel, from: i64, to: i64) -> Result<Vec<Listed>> {
    let Some(guide) = &ch.guide_channel else { return Ok(vec![]) };
    let mut stmt = c.prepare(
        "SELECT start, stop, title, subtitle, description, category FROM guide.programmes
         WHERE source_id=?1 AND channel=?2 AND stop>?3 AND start<?4 ORDER BY start",
    )?;
    let listed: Vec<Listed> = stmt
        .query_map(params![ch.source_id, guide, from - ch.shift, to - ch.shift], |r| {
            Ok(Listed {
                start: r.get::<_, i64>(0)? + ch.shift,
                stop: r.get::<_, i64>(1)? + ch.shift,
                title: r.get(2)?,
                subtitle: r.get(3)?,
                description: r.get(4)?,
                category: r.get(5)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(listed
        .into_iter()
        .filter(|p| key_of(&p.title, p.subtitle.as_deref()) == rule.key)
        .filter(|p| week_minute(p.start).is_some_and(|(day, minute)| fits(rule, day, minute)))
        .collect())
}

/// How far the guide reaches for a channel.
fn guide_until(c: &Connection, ch: &Channel) -> Result<Option<i64>> {
    let Some(guide) = &ch.guide_channel else { return Ok(None) };
    let last: Option<i64> =
        c.query_row("SELECT MAX(stop) FROM guide.programmes WHERE source_id=?1 AND channel=?2", params![ch.source_id, guide], |r| {
            r.get(0)
        })?;
    Ok(last.map(|t| t + ch.shift))
}

/// When the next airing is due by the rule's days and time, from `at` on: the first usual moment whose slack has not
/// passed yet. None for a rule with no usual time.
pub fn next_due(rule: &Rule, at: i64) -> Option<i64> {
    let usual = rule.minute?;
    let (today, minute_now) = week_minute(at)?;
    // The server's midnight today, near enough (a change of clocks in between moves it by an hour at most).
    let midnight = at - minute_now * 60 - at.rem_euclid(60);
    (0..=7).map(|k| (k, midnight + k * 86_400 + usual * 60)).find_map(|(k, due)| {
        let day = (today + k as u32) % 7;
        let on_day = rule.weekdays.is_empty() || rule.weekdays.contains(&day);
        (on_day && due + rule.slack * 60 > at).then_some(due)
    })
}

/// What a rule says of itself: its airings to come, whether one is missing from the guide, how far the guide reaches.
fn told(c: &Connection, r: &Rule, at: i64) -> Result<Value> {
    let ch = r.channel_id.map(|id| channel(c, id)).transpose().ok().flatten();
    let (upcoming, until, missing) = match &ch {
        Some(ch) => {
            let found = airings(c, r, ch, at, at + AHEAD)?;
            let until = guide_until(c, ch)?;
            let missing = missing_for(r, &found, until, at);
            let upcoming: Vec<Value> = found
                .iter()
                .map(|p| {
                    let rec: Option<(i64, String)> = c
                        .query_row(
                            "SELECT id, state FROM live_recordings WHERE channel_id=?1 AND start=?2 ORDER BY id DESC LIMIT 1",
                            params![ch.id, p.start],
                            |row| Ok((row.get(0)?, row.get(1)?)),
                        )
                        .optional()
                        .ok()
                        .flatten();
                    json!({
                        "channel": ch.id, "channel_name": ch.name,
                        "title": p.title, "subtitle": p.subtitle, "description": p.description,
                        "start": p.start, "stop": p.stop,
                        "recording": rec.as_ref().map(|(id, state)| json!({ "id": id, "state": state })),
                    })
                })
                .collect();
            (upcoming, until, missing)
        }
        None => (vec![], None, None),
    };
    let recorded: i64 = c.query_row(
        "SELECT COUNT(*) FROM live_recordings WHERE series_id=?1 AND state IN ('recorded', 'moving', 'moved')",
        [r.id],
        |row| row.get(0),
    )?;
    Ok(json!({
        "id": r.id,
        "channel": r.channel_id,
        "channel_name": r.channel_name,
        "logo": r.channel_id.map(|ch| format!("/api/v1/live/channels/{ch}/logo")),
        "title": r.title,
        "weekdays": r.weekdays,
        "minute": r.minute,
        "slack": r.slack,
        "file": r.file,
        "library": r.file_into,
        "show": r.show,
        "created_at": r.created_at,
        "upcoming": upcoming,
        "missing": missing,
        "guide_until": until,
        "recorded": recorded,
        "channel_gone": r.channel_id.is_none(),
    }))
}

/// The usual airing the guide already covers but has no airing of the programme around: the moment it was due.
fn missing_for(r: &Rule, found: &[Listed], until: Option<i64>, at: i64) -> Option<i64> {
    let due = next_due(r, at)?;
    let until = until?;
    // The guide does not reach that far yet: nothing can be said.
    if until < due + r.slack * 60 {
        return None;
    }
    let near = found.iter().any(|p| (p.start - due).abs() <= r.slack * 60);
    (!near).then_some(due)
}

pub fn list(app: &App) -> Result<Value> {
    let c = app.db.get()?;
    let at = now();
    let rules = all(&c)?;
    let told: Vec<Value> = rules.iter().map(|r| told(&c, r, at)).collect::<Result<_>>()?;
    Ok(json!({ "series": told, "at": at }))
}

fn all(c: &Connection) -> Result<Vec<Rule>> {
    let mut stmt = c.prepare(&format!("SELECT {COLUMNS} FROM live_series ORDER BY title, id"))?;
    let rules = stmt.query_map([], rule)?.collect::<rusqlite::Result<_>>()?;
    Ok(rules)
}

fn one_rule(c: &Connection, id: i64) -> Result<Rule> {
    c.query_row(&format!("SELECT {COLUMNS} FROM live_series WHERE id=?1"), [id], rule)
        .optional()?
        .ok_or_else(|| AppError::not_found("no such series"))
}

pub fn one(app: &App, id: i64) -> Result<Value> {
    let c = app.db.get()?;
    let r = one_rule(&c, id)?;
    told(&c, &r, now())
}

/// How many rules there are, and how many are missing their next airing: for `GET /live`.
pub fn counts(c: &Connection) -> (i64, i64) {
    let at = now();
    let rules = all(c).unwrap_or_default();
    let missing = rules
        .iter()
        .filter(|r| {
            let Some(ch) = r.channel_id.and_then(|id| channel(c, id).ok()) else { return false };
            let found = airings(c, r, &ch, at, at + AHEAD).unwrap_or_default();
            missing_for(r, &found, guide_until(c, &ch).ok().flatten(), at).is_some()
        })
        .count();
    (rules.len() as i64, missing as i64)
}

/// Writes down a rule from a programme in the guide: its channel, its name, the day and time it is on. The programme
/// itself is recorded too. Asked twice for the same programme on the same channel, the rule is made once.
pub fn create(app: &Arc<App>, channel_id: i64, start: i64) -> Result<Value> {
    let rule_id = {
        let c = app.db.get()?;
        let ch = channel(&c, channel_id)?;
        let p = super::programme(&c, &ch, start)?.ok_or_else(|| AppError::not_found("the guide has no such programme (any more)"))?;
        let key = key_of(&p.title, p.subtitle.as_deref());
        if key.is_empty() {
            return Err(AppError::bad("this programme has no name to look for"));
        }
        let existing: Option<i64> =
            c.query_row("SELECT id FROM live_series WHERE channel_id=?1 AND match_key=?2", params![ch.id, key], |r| r.get(0)).optional()?;
        match existing {
            Some(id) => id,
            None => {
                if c.query_row("SELECT COUNT(*) FROM live_series", [], |r| r.get::<_, i64>(0))? >= MOST {
                    return Err(AppError::bad("there are too many series to record already"));
                }
                let (day, minute) = week_minute(p.start).ok_or_else(|| AppError::bad("the server's clock cannot tell the day"))?;
                c.execute(
                    "INSERT INTO live_series(channel_id, channel_name, title, match_key, weekdays, minute, slack, created_at)
                     VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![ch.id, ch.name, show_of(&p.title, p.subtitle.as_deref()), key, day.to_string(), minute, SLACK, now()],
                )?;
                c.last_insert_rowid()
            }
        }
    };
    look_one(app, rule_id);
    one(app, rule_id)
}

/// What may be changed of a rule.
#[derive(serde::Deserialize, Default)]
pub struct Change {
    pub weekdays: Option<Vec<u32>>,
    /// The minute of the day; -1: any time.
    pub minute: Option<i64>,
    pub slack: Option<i64>,
    pub file: Option<bool>,
    /// The library of shows its recordings go into; 0: the first there is.
    pub library: Option<i64>,
}

pub fn change(app: &Arc<App>, id: i64, ch: Change) -> Result<Value> {
    {
        let c = app.db.get()?;
        one_rule(&c, id)?;
        if let Some(days) = &ch.weekdays {
            if days.iter().any(|d| *d > 6) {
                return Err(AppError::bad("days are 0 (Sunday) to 6 (Saturday)"));
            }
            let mut days = days.clone();
            days.sort_unstable();
            days.dedup();
            c.execute("UPDATE live_series SET weekdays=?2, warned_for=NULL WHERE id=?1", params![id, days_text(&days)])?;
        }
        if let Some(minute) = ch.minute {
            let minute = match minute {
                -1 => None,
                m if (0..1440).contains(&m) => Some(m),
                _ => return Err(AppError::bad("a time of day is a minute from 0 to 1439, or -1 for any time")),
            };
            c.execute("UPDATE live_series SET minute=?2, warned_for=NULL WHERE id=?1", params![id, minute])?;
        }
        if let Some(slack) = ch.slack {
            if !(0..=720).contains(&slack) {
                return Err(AppError::bad("an airing may move by twelve hours at most"));
            }
            c.execute("UPDATE live_series SET slack=?2, warned_for=NULL WHERE id=?1", params![id, slack])?;
        }
        if let Some(file) = ch.file {
            c.execute("UPDATE live_series SET file=?2 WHERE id=?1", params![id, file])?;
        }
        if let Some(library) = ch.library {
            let library = if library == 0 {
                None
            } else {
                let fits: bool =
                    c.query_row("SELECT kind='shows' FROM libraries WHERE id=?1", [library], |r| r.get(0)).optional()?.unwrap_or(false);
                if !fits {
                    return Err(AppError::bad("that is not a library of shows"));
                }
                Some(library)
            };
            c.execute("UPDATE live_series SET file_into=?2 WHERE id=?1", params![id, library])?;
        }
    }
    look_one(app, id);
    one(app, id)
}

/// Takes a rule away. What it wrote down and is not being recorded yet goes with it; what was recorded stays.
pub fn remove(app: &App, id: i64) -> Result<()> {
    let c = app.db.get()?;
    one_rule(&c, id)?;
    c.execute("DELETE FROM live_recordings WHERE series_id=?1 AND state='scheduled'", [id])?;
    c.execute("DELETE FROM live_series WHERE id=?1", [id])?;
    app.live.dvr.wake();
    Ok(())
}

/// A recording written down by a rule and taken off by hand: that airing is not written down again.
pub fn skip(c: &Connection, recording: i64) {
    let _ = c.execute(
        "INSERT OR IGNORE INTO live_series_skips(series_id, start)
         SELECT series_id, start FROM live_recordings WHERE id=?1 AND series_id IS NOT NULL AND state='scheduled'",
        [recording],
    );
}

/// Looks through the guide for one rule and writes down each airing found.
fn look_one(app: &Arc<App>, id: i64) {
    let Ok(c) = app.db.get() else { return };
    let Ok(r) = one_rule(&c, id) else { return };
    drop(c);
    look_rule(app, &r, now());
}

fn look_rule(app: &Arc<App>, r: &Rule, at: i64) {
    let Some(channel_id) = r.channel_id else { return };
    let Ok(c) = app.db.get() else { return };
    let Ok(ch) = channel(&c, channel_id) else { return };
    let found = airings(&c, r, &ch, at, at + AHEAD).unwrap_or_default();
    let mut wrote = false;
    for p in &found {
        if p.stop <= at {
            continue;
        }
        let skipped: bool = c
            .query_row("SELECT 1 FROM live_series_skips WHERE series_id=?1 AND start=?2", params![r.id, p.start], |_| Ok(true))
            .optional()
            .ok()
            .flatten()
            .unwrap_or(false);
        // Already written down, or recorded, by the rule or by hand: once is enough.
        let known: bool = c
            .query_row("SELECT 1 FROM live_recordings WHERE channel_id=?1 AND start=?2 LIMIT 1", params![ch.id, p.start], |_| Ok(true))
            .optional()
            .ok()
            .flatten()
            .unwrap_or(false);
        if skipped || known {
            continue;
        }
        match dvr::schedule(app, ch.id, Some(p.start), None) {
            Ok(made) => {
                if let Some(rec) = made["id"].as_i64() {
                    let _ = c.execute("UPDATE live_recordings SET series_id=?2 WHERE id=?1 AND series_id IS NULL", params![rec, r.id]);
                }
                wrote = true;
                tracing::info!("live television: \"{}\" on {} is written down to record, as a series", p.title, ch.name);
                app.events.emit(
                    "recording.scheduled",
                    json!({ "id": made["id"], "title": made["title"], "channel": made["channel_name"], "start": made["start"], "stop": made["stop"], "series": r.id }),
                );
            }
            Err(e) => tracing::info!("live television: an airing of \"{}\" could not be written down: {}", r.title, e.message()),
        }
    }
    if wrote {
        let _ = c.execute("UPDATE live_series SET found_at=?2 WHERE id=?1", params![r.id, at]);
    }
    // Missing from the guide where it is usually on: said once for each airing it is missing for.
    let until = guide_until(&c, &ch).ok().flatten();
    if let Some(due) = missing_for(r, &found, until, at) {
        if r.warned_for != Some(due) {
            let _ = c.execute("UPDATE live_series SET warned_for=?2 WHERE id=?1", params![r.id, due]);
            tracing::info!("live television: \"{}\" is not in {}'s guide where it is usually on", r.title, ch.name);
            app.events.emit("series.missing", json!({ "id": r.id, "title": r.title, "channel": ch.name, "due": due }));
        }
    }
}

/// Looks through the guide for every rule.
pub fn look(app: &Arc<App>) {
    let at = now();
    let rules = match app.db.get().map_err(AppError::from).and_then(|c| all(&c)) {
        Ok(rules) => rules,
        Err(_) => return,
    };
    for r in &rules {
        look_rule(app, r, at);
    }
}

/// Keeps looking: now and then, and as soon as a guide was read ([`super::Live::guide_read`] rings it).
pub async fn keep(app: Arc<App>) {
    if app.cfg.offline {
        return;
    }
    loop {
        let app2 = app.clone();
        let _ = tokio::task::spawn_blocking(move || look(&app2)).await;
        let _ = tokio::time::timeout(EVERY, app.live.guide_read.notified()).await;
    }
}

/// A recording of a rule's that is done goes into the rule's show, unless the rule keeps its recordings in Recorded.
pub fn file_away(app: &Arc<App>, recording: i64) {
    let Ok(c) = app.db.get() else { return };
    let found: Option<(i64, bool, Option<i64>, String)> = c
        .query_row(
            "SELECT s.id, s.file, s.file_into, s.title FROM live_recordings r JOIN live_series s ON s.id=r.series_id WHERE r.id=?1",
            [recording],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .ok()
        .flatten();
    drop(c);
    let Some((series, file, library, show)) = found else { return };
    if !file {
        return;
    }
    match moves::ask_as(app, recording, moves::Shelf::Shows, library, Some(show)) {
        Ok(_) => tracing::info!("live television: recording {recording} of series {series} is filed into its show"),
        Err(e) => tracing::info!("live television: recording {recording} of series {series} stays in Recorded: {}", e.message()),
    }
}

/// The airings of a show to come, for its page: those of every rule filed into it.
pub fn upcoming_of_show(c: &Connection, show: i64) -> Result<Vec<Value>> {
    let mut stmt = c.prepare(&format!("SELECT {COLUMNS} FROM live_series WHERE show_item_id=?1"))?;
    let rules: Vec<Rule> = stmt.query_map([show], rule)?.collect::<rusqlite::Result<_>>()?;
    let at = now();
    let mut out = Vec::new();
    for r in &rules {
        let v = told(c, r, at)?;
        if let Some(list) = v["upcoming"].as_array() {
            for a in list {
                let mut a = a.clone();
                a["series"] = json!(r.id);
                out.push(a);
            }
        }
    }
    out.sort_by_key(|a| a["start"].as_i64().unwrap_or(0));
    Ok(out)
}

/// Once the scan has made a filed recording an episode: its rule knows its show from then on.
pub fn learn_show(c: &Connection, recording: i64, show: i64) {
    let _ = c.execute(
        "UPDATE live_series SET show_item_id=?2 WHERE id=(SELECT series_id FROM live_recordings WHERE id=?1) AND show_item_id IS NOT ?2",
        params![recording, show],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(days: &[u32], minute: Option<i64>, slack: i64) -> Rule {
        Rule {
            id: 1,
            channel_id: Some(1),
            channel_name: "СТБ".into(),
            title: "МастерШеф".into(),
            key: key_of("МастерШеф", None),
            weekdays: days.to_vec(),
            minute,
            slack,
            file_into: None,
            file: true,
            show: None,
            created_at: 0,
            warned_for: None,
        }
    }

    #[test]
    fn an_airing_is_known_by_its_show_whatever_the_guide_adds() {
        let key = key_of("МастерШеф", None);
        assert_eq!(key_of("МастерШеф. 12 выпуск", None), key);
        assert_eq!(key_of("МастерШеф (12+)", None), key);
        assert_eq!(key_of("Мастер Шеф", None), key);
        assert_ne!(key_of("МастерШеф. Дети", None), key);
    }

    #[test]
    fn an_airing_fits_around_its_usual_day_and_time() {
        // Saturday at 10:00, three hours either way.
        let rule = r(&[6], Some(600), 180);
        assert!(fits(&rule, 6, 600));
        assert!(fits(&rule, 6, 780));
        assert!(fits(&rule, 6, 430));
        assert!(!fits(&rule, 6, 800));
        assert!(!fits(&rule, 5, 600));
        assert!(!fits(&rule, 0, 600));
        // Late on Saturday: a few minutes past midnight is still it.
        let late = r(&[6], Some(23 * 60 + 30), 60);
        assert!(fits(&late, 0, 10));
        assert!(!fits(&late, 0, 120));
        // Any day, any time.
        assert!(fits(&r(&[], None, 0), 3, 5));
        // Any day around ten.
        assert!(fits(&r(&[], Some(600), 30), 2, 620));
        assert!(!fits(&r(&[], Some(600), 30), 2, 700));
    }

    #[test]
    fn a_week_wraps_round() {
        assert_eq!(apart(0, WEEK_MINUTES - 10), 10);
        assert_eq!(apart(100, 40), 60);
    }

    #[test]
    fn days_are_read_and_written_alike() {
        assert_eq!(parse_days("6, 1,9,x,1"), vec![1, 6]);
        assert_eq!(days_text(&[1, 6]), "1,6");
        assert!(parse_days("").is_empty());
    }

    #[test]
    fn a_missing_airing_is_said_only_once_the_guide_reaches_it() {
        let at = 1_800_000_000;
        let Some((_, minute_now)) = week_minute(at) else { return };
        let Some((today, _)) = week_minute(at) else { return };
        // Usually on tomorrow, at this minute.
        let rule = r(&[(today + 1) % 7], Some(minute_now), 60);
        let due = next_due(&rule, at).expect("a next airing");
        assert!((due - (at + 86_400)).abs() < 3600 * 2);
        // The guide ends before it: nothing to say.
        assert_eq!(missing_for(&rule, &[], Some(due), at), None);
        // The guide reaches past it and has nothing: missing.
        assert_eq!(missing_for(&rule, &[], Some(due + 86_400), at), Some(due));
        // An airing a little late is there.
        let late =
            Listed {
                start: due + 1800, stop: due + 5400, title: "МастерШеф".into(), subtitle: None, description: None, category: None
            };
        assert_eq!(missing_for(&rule, &[late], Some(due + 86_400), at), None);
    }
}
