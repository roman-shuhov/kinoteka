//! The adult PIN: a number the owner chooses, and an age. While it is set, a title rated for anyone older than that
//! age, and any title marked by hand, asks for the PIN before it plays, goes to a television or is kept on a phone.
//! The PIN unlocks one title, for whoever entered it (a paired app, a signed-in browser, or one address at home), for
//! a few hours: long enough for a film with pauses, a change of sound or a television, not for the next evening.
//!
//! The ages come from the title's rating as fetched or written in its NFO: the American system (G, PG, PG-13, R, the
//! TV-ratings) and the numbers most countries use (12, 16+, FSK 16, 12A, MA15+, R18+). A title with no rating the
//! server knows, or one it cannot read, is not locked unless marked. An episode or a season is judged by its show.
//!
//! Settings: `pin.hash` (Argon2 of the PIN; set means on) and `pin.age`. Neither is among the settings any client
//! reads or writes: the PIN has its own requests, and turning it off or changing it takes the PIN itself. A forgotten
//! PIN is taken off on the server's machine with `kinoteka pin --off`.

use crate::api::AppState;
use crate::auth::Who;
use crate::db::Db;
use crate::error::{AppError, Result};
use rusqlite::{Connection, OptionalExtension};
use std::collections::HashMap;
use std::sync::{Mutex, RwLock};

/// How long a title stays open for whoever entered the PIN for it.
pub const UNLOCKED_FOR: i64 = 4 * 3600;
/// Wrong PINs in a row before the next try has to wait; each further one doubles the wait, up to an hour.
const FREE_TRIES: u32 = 5;
const FIRST_WAIT: i64 = 30;
const LONGEST_WAIT: i64 = 3600;

/// The age above which titles are locked; `None` while there is no PIN. Read by the SQL function `pin_locked`, which
/// cannot ask the database itself, so it is kept here and read again every few seconds (see `reload`).
static LIMIT: RwLock<Option<u8>> = RwLock::new(None);

pub fn limit() -> Option<u8> {
    *LIMIT.read().unwrap()
}

/// Reads the PIN's settings again: after a change here, and every few seconds for one made on the command line.
pub fn reload(db: &Db) {
    let on = db.setting("pin.hash").is_some_and(|h| !h.is_empty());
    let age = db.setting("pin.age").and_then(|a| a.trim().parse::<u8>().ok()).unwrap_or(DEFAULT_AGE);
    *LIMIT.write().unwrap() = on.then_some(age);
}

pub const DEFAULT_AGE: u8 = 12;
pub const OLDEST_AGE: u8 = 21;

/// A PIN is four to eight digits.
pub fn check_code(code: &str) -> Result<()> {
    if (4..=8).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_digit()) {
        Ok(())
    } else {
        Err(AppError::bad("a PIN is 4 to 8 digits"))
    }
}

/// The youngest age a rating is meant for, as far as it says: "PG-13" 13, "R" 17, "TV-MA" 17, "16+" 16, "FSK 16" 16,
/// "12A" 12, "MA15+" 15. A Kodi NFO may name several countries ("US:PG-13 / DE:12"): the oldest of them counts.
/// `None` for no rating, "NR", "Unrated", or anything not understood.
pub fn age_of(rating: &str) -> Option<u8> {
    rating
        .split(['/', ',', ';', '|'])
        .filter_map(|part| {
            let part = part.trim();
            // "US:PG-13" → "PG-13"; "Rated R" → "R".
            let part = part.rsplit_once(':').map(|(_, r)| r).unwrap_or(part).trim();
            let lower = part.to_ascii_lowercase();
            let part = if lower.starts_with("rated ") { &part[6..] } else { part };
            one_age(part)
        })
        .max()
}

fn one_age(rating: &str) -> Option<u8> {
    let up: String = rating.trim().to_ascii_uppercase().chars().filter(|c| !c.is_whitespace()).collect();
    let named = match up.as_str() {
        "" | "NR" | "NOTRATED" | "UNRATED" | "N/A" | "NA" | "UR" | "-" => return None,
        // For everyone.
        "G" | "U" | "UC" | "E" | "TV-Y" | "TV-G" | "TP" | "AL" | "L" | "ATP" | "ALL" => Some(0),
        "TV-Y7" | "TV-Y7-FV" => Some(7),
        // Parental guidance: the American convention of ten.
        "PG" | "TV-PG" | "M/PG" => Some(10),
        "PG-13" | "PG13" => Some(13),
        "TV-14" => Some(14),
        // Australia and New Zealand: M is recommended for fifteen and over.
        "M" | "MA" => Some(15),
        "R" | "TV-MA" => Some(17),
        "NC-17" | "NC17" | "X" | "XXX" | "RC" | "R18" | "R18+" | "X18" | "X18+" | "ADULT" | "ADULTS" => Some(18),
        _ => None,
    };
    if named.is_some() {
        return named;
    }
    // Anything else counts by its number: "16+", "FSK16", "12A", "MA15+", "-12", "K-12", "R16", "BBFC 15".
    let digits: String = up.chars().skip_while(|c| !c.is_ascii_digit()).take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<u8>().ok().filter(|age| *age <= OLDEST_AGE)
}

/// Whether a title asks for the PIN under a limit: marked by hand (itself or its show), or rated for anyone older than
/// the limit (by its own rating or its show's).
pub fn locks(limit: u8, own: Option<&str>, own_marked: bool, root: Option<&str>, root_marked: bool) -> bool {
    own_marked || root_marked || [own, root].into_iter().flatten().filter_map(age_of).any(|age| age > limit)
}

/// SQL for whether the title `i` asks for the PIN as things stand, for queries without the show joined as `r`.
pub const LOCKED_SQL: &str = "pin_locked(i.content_rating, i.pin, \
     (SELECT o.content_rating FROM items o WHERE o.id=i.root_id), (SELECT o.pin FROM items o WHERE o.id=i.root_id))";

/// `pin_locked(rating, marked, show's rating, show marked)`: 1 where a title asks for the PIN, as things stand.
pub fn add_function(c: &Connection) -> rusqlite::Result<()> {
    use rusqlite::functions::FunctionFlags;
    // Not deterministic: it follows the PIN's settings.
    c.create_scalar_function("pin_locked", 4, FunctionFlags::SQLITE_UTF8, |ctx| {
        let Some(limit) = limit() else { return Ok(0i64) };
        let own: Option<String> = ctx.get(0)?;
        let own_marked: Option<i64> = ctx.get(1)?;
        let root: Option<String> = ctx.get(2)?;
        let root_marked: Option<i64> = ctx.get(3)?;
        Ok(locks(limit, own.as_deref(), own_marked.unwrap_or(0) != 0, root.as_deref(), root_marked.unwrap_or(0) != 0) as i64)
    })
}

/// What a title is locked as: the show of an episode or season, the title itself otherwise. `None` when it plays
/// without the PIN.
pub fn locked_title(c: &Connection, item: i64) -> Result<Option<i64>> {
    if limit().is_none() {
        return Ok(None);
    }
    let row: Option<(i64, bool)> = c
        .query_row(
            "SELECT COALESCE(i.root_id, i.id), pin_locked(i.content_rating, i.pin, r.content_rating, r.pin)
             FROM items i LEFT JOIN items r ON r.id=i.root_id WHERE i.id=?1",
            [item],
            |r| Ok((r.get(0)?, r.get::<_, i64>(1)? != 0)),
        )
        .optional()?;
    Ok(row.filter(|(_, locked)| *locked).map(|(title, _)| title))
}

/// What a file is locked as, as `locked_title` says for its title. Music (a theme, a soundtrack) is never locked.
pub fn locked_file(c: &Connection, file: i64) -> Result<Option<i64>> {
    if limit().is_none() {
        return Ok(None);
    }
    let row: Option<(i64, bool)> = c
        .query_row(
            // A file not looked into yet counts as a picture.
            "SELECT item_id, CASE WHEN json_valid(probe) THEN json_extract(probe, '$.video') IS NOT NULL ELSE 1 END
             FROM files WHERE id=?1",
            [file],
            |r| Ok((r.get(0)?, r.get::<_, i64>(1)? != 0)),
        )
        .optional()?;
    match row {
        Some((item, true)) => locked_title(c, item),
        _ => Ok(None),
    }
}

/// Who entered a PIN, so that the title opens for them alone: a paired app by its pairing, a signed-in browser by its
/// session, anyone else by their address.
pub fn who_key(who: &Who) -> String {
    match (&who.device, who.session) {
        (Some(d), _) => format!("device {}", d.id),
        (None, Some(s)) => format!("session {s}"),
        (None, None) => format!("address {}", who.seen.ip),
    }
}

#[derive(Default)]
struct Tries {
    wrong: u32,
    wait_until: i64,
}

/// The titles opened with the PIN, and how many wrong PINs came in a row.
#[derive(Default)]
pub struct Pins {
    open: Mutex<HashMap<(String, i64), i64>>,
    tries: Mutex<Tries>,
}

impl Pins {
    pub fn is_open(&self, who: &str, title: i64, now: i64) -> bool {
        self.open.lock().unwrap().get(&(who.to_string(), title)).is_some_and(|until| *until > now)
    }

    pub fn open(&self, who: &str, title: i64, now: i64) {
        let mut open = self.open.lock().unwrap();
        open.retain(|_, until| *until > now);
        open.insert((who.to_string(), title), now + UNLOCKED_FOR);
    }

    /// Forgets every title opened: the PIN changed or went.
    pub fn close_all(&self) {
        self.open.lock().unwrap().clear();
    }

    /// Forgets the wrong PINs: they were guesses at another one.
    pub fn forget_tries(&self) {
        *self.tries.lock().unwrap() = Tries::default();
    }

    /// Checks a PIN against the one set. Wrong ones in a row make the next try wait, whoever makes it: a household's
    /// phones, tablets and televisions are one guesser.
    pub fn check(&self, db: &Db, code: &str, now: i64) -> Result<()> {
        self.check_setting(db, "pin.hash", code, now)
    }

    /// As `check`, against the PIN kept in another setting (the settings PIN's, see `owner`), with these tries' own
    /// count.
    pub fn check_setting(&self, db: &Db, setting: &str, code: &str, now: i64) -> Result<()> {
        {
            let tries = self.tries.lock().unwrap();
            if now < tries.wait_until {
                let wait = tries.wait_until - now;
                return Err(AppError::TooMany(if wait < 60 {
                    format!("too many wrong PINs; try again in {wait} seconds")
                } else {
                    format!("too many wrong PINs; try again in {} minutes", (wait + 59) / 60)
                }));
            }
        }
        let hash = db.setting(setting).filter(|h| !h.is_empty()).ok_or_else(|| AppError::bad("there is no PIN"))?;
        if crate::auth::verify_password(code.trim(), &hash) {
            *self.tries.lock().unwrap() = Tries::default();
            return Ok(());
        }
        let mut tries = self.tries.lock().unwrap();
        tries.wrong += 1;
        if tries.wrong >= FREE_TRIES {
            let doubled = FIRST_WAIT.saturating_mul(1i64 << (tries.wrong - FREE_TRIES).min(10));
            tries.wait_until = now + doubled.min(LONGEST_WAIT);
        }
        Err(AppError::Forbidden("that is not the PIN".into()))
    }
}

/// Refuses a file of a title that asks for the PIN, unless whoever asks has entered it for that title lately.
/// Blocking.
pub fn guard_file(app: &AppState, who: &Who, file: i64) -> Result<()> {
    let c = app.db.get()?;
    let title = locked_file(&c, file)?;
    refuse_unless_open(app, who, title)
}

fn refuse_unless_open(app: &AppState, who: &Who, title: Option<i64>) -> Result<()> {
    match title {
        Some(title) if !app.pins.is_open(&who_key(who), title, crate::util::now()) => {
            Err(AppError::Pin("this title asks for the PIN".into(), title))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ratings_say_the_youngest_age_they_are_meant_for() {
        for (rating, age) in [
            ("G", Some(0)),
            ("PG", Some(10)),
            ("PG-13", Some(13)),
            ("R", Some(17)),
            ("NC-17", Some(18)),
            ("TV-Y7", Some(7)),
            ("TV-14", Some(14)),
            ("TV-MA", Some(17)),
            ("Rated R", Some(17)),
            ("US:PG-13", Some(13)),
            ("US:PG-13 / DE:16", Some(16)),
            ("16+", Some(16)),
            ("0+", Some(0)),
            ("18+", Some(18)),
            ("FSK 16", Some(16)),
            ("12A", Some(12)),
            ("15", Some(15)),
            ("MA15+", Some(15)),
            ("R18+", Some(18)),
            ("M", Some(15)),
            ("-12", Some(12)),
            ("K-12", Some(12)),
            ("U", Some(0)),
            ("NR", None),
            ("Unrated", None),
            ("", None),
            ("Approved", None),
            ("99", None),
        ] {
            assert_eq!(age_of(rating), age, "{rating}");
        }
    }

    #[test]
    fn a_title_locks_above_the_age_or_when_marked_and_an_episode_by_its_show() {
        assert!(locks(12, Some("R"), false, None, false));
        assert!(locks(12, Some("PG-13"), false, None, false), "13 is above 12");
        assert!(!locks(12, Some("12+"), false, None, false), "12 is not above 12");
        assert!(!locks(12, Some("PG"), false, None, false));
        assert!(!locks(12, None, false, None, false), "no rating, nothing to go by");
        assert!(locks(18, Some("G"), true, None, false), "marked by hand");
        assert!(locks(12, None, false, Some("TV-MA"), false), "an episode by its show's rating");
        assert!(locks(12, None, false, Some("TV-G"), true), "an episode of a marked show");
        assert!(!locks(17, Some("R"), false, None, false));
    }

    #[test]
    fn a_pin_is_four_to_eight_digits() {
        assert!(check_code("1234").is_ok() && check_code("12345678").is_ok());
        assert!(check_code("123").is_err() && check_code("123456789").is_err() && check_code("12a4").is_err() && check_code("").is_err());
    }

    #[test]
    fn a_title_opens_for_whoever_entered_the_pin_and_only_for_a_while() {
        let pins = Pins::default();
        pins.open("device 1", 7, 1000);
        assert!(pins.is_open("device 1", 7, 1000 + UNLOCKED_FOR - 1));
        assert!(!pins.is_open("device 1", 7, 1000 + UNLOCKED_FOR), "only for a while");
        assert!(!pins.is_open("device 2", 7, 1001), "not for another device");
        assert!(!pins.is_open("device 1", 8, 1001), "not for another title");
        pins.close_all();
        assert!(!pins.is_open("device 1", 7, 1001));
    }
}
