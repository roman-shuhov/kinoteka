//! Guest passes: watching handed to somebody else's phone for an hour, a day, a week, or until it is taken back.
//!
//! An admin, or a phone the owner lets share, makes a pass. It is a one-time key (`kp_…`, 256 random bits, kept only
//! as its SHA-256), handed over as a link or the same link in a QR code: `https://kinotk.com/join#…`. What follows `#`
//! never leaves the phones (a browser does not send it): which server this is, how to reach it from outside, and the
//! key. The page there opens the app with it, or the app's store page where the app is not installed yet.
//!
//! The phone that redeems the key is paired as a guest, from wherever it is (from outside over the server's own TLS,
//! as any paired phone comes in): it watches as a paired phone does (films and shows, live television, the
//! provider's library, films kept on it) until the pass ends, and then its token stops working. A key pairs one
//! phone, once; a key nobody redeemed stops pairing a week after it was made, or when its pass ends if that is
//! sooner. Taking a pass back unpairs its guest at once.

use crate::access::Seen;
use crate::devices::{Device, Devices};
use crate::error::{AppError, Result};
use crate::util::{now, random_bytes, sha256_hex};
use base64::Engine;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

/// What a pass's key starts with.
pub const PREFIX: &str = "kp_";
/// How long a key may wait to be redeemed, at most.
const REDEEM_WITHIN: i64 = 7 * 24 * 3600;
/// Where a pass's link opens: the project's page, which opens the app (or its store page) with what follows `#`.
pub const JOIN_PAGE: &str = "https://kinotk.com/join";

/// How long a pass lasts, by its word: seconds, or `None` until it is taken back.
pub fn lasts(word: &str) -> Result<Option<i64>> {
    match word {
        "hour" => Ok(Some(3600)),
        "day" => Ok(Some(24 * 3600)),
        "week" => Ok(Some(7 * 24 * 3600)),
        "always" => Ok(None),
        _ => Err(AppError::bad("a pass lasts an hour, a day, a week, or until it is taken back: hour, day, week or always")),
    }
}

/// A pass just made: its key is told this once.
pub struct Made {
    pub id: i64,
    pub key: String,
    pub ends_at: Option<i64>,
    pub redeem_by: i64,
}

/// Makes a pass that lasts `word` (see `lasts`), for whom `label` says.
pub fn make(c: &Connection, word: &str, label: &str, made_by: &str, by_device: Option<i64>) -> Result<Made> {
    let span = lasts(word)?;
    let label: String = label.trim().chars().filter(|c| !c.is_control()).take(60).collect();
    let key = format!("{PREFIX}{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random_bytes::<32>()?));
    let t = now();
    let ends_at = span.map(|s| t + s);
    let redeem_by = ends_at.map_or(t + REDEEM_WITHIN, |end| end.min(t + REDEEM_WITHIN));
    c.execute(
        "INSERT INTO guest_passes(key_hash, label, lasts, made_at, made_by, ends_at, redeem_by, made_by_device)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![sha256_hex(key.as_bytes()), label, word, t, made_by, ends_at, redeem_by, by_device],
    )?;
    Ok(Made { id: c.last_insert_rowid(), key, ends_at, redeem_by })
}

/// Where a pass stands: `waiting` to be redeemed, `in_use` by the phone it paired, `ended`, `lapsed` (its key ran
/// out unredeemed), or `unpaired` (its phone was removed).
fn state(t: i64, ends_at: Option<i64>, redeem_by: i64, device: Option<i64>, redeemed_at: Option<i64>) -> &'static str {
    if ends_at.is_some_and(|end| end <= t) {
        "ended"
    } else if redeemed_at.is_some() {
        if device.is_some() {
            "in_use"
        } else {
            "unpaired"
        }
    } else if redeem_by <= t {
        "lapsed"
    } else {
        "waiting"
    }
}

/// Every pass, newest first, with the phone it paired; `by_device` keeps the ones that device made.
pub fn list(c: &Connection, by_device: Option<i64>) -> Result<Vec<Value>> {
    let t = now();
    let mut stmt = c.prepare(
        "SELECT p.id, p.label, p.lasts, p.made_at, p.made_by, p.ends_at, p.redeem_by, p.device_id, p.redeemed_at, d.name, d.last_seen, d.platform
         FROM guest_passes p LEFT JOIN devices d ON d.id=p.device_id
         WHERE ?1 IS NULL OR p.made_by_device=?1 ORDER BY p.id DESC",
    )?;
    let rows = stmt.query_map(params![by_device], |r| {
        let (ends_at, redeem_by, device, redeemed_at): (Option<i64>, i64, Option<i64>, Option<i64>) =
            (r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?);
        Ok(json!({
            "id": r.get::<_, i64>(0)?,
            "label": r.get::<_, String>(1)?,
            "lasts": r.get::<_, String>(2)?,
            "made_at": r.get::<_, i64>(3)?,
            "made_by": r.get::<_, String>(4)?,
            "ends_at": ends_at,
            "redeem_by": redeem_by,
            "redeemed_at": redeemed_at,
            "state": state(t, ends_at, redeem_by, device, redeemed_at),
            "device": device.map(|id| json!({
                "id": id,
                "name": r.get::<_, Option<String>>(9).ok().flatten(),
                "last_seen": r.get::<_, Option<i64>>(10).ok().flatten(),
                "platform": r.get::<_, Option<String>>(11).ok().flatten(),
            })),
        }))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Takes a pass back, and unpairs the phone it paired. `by_device`: only a pass that device made. Whether a phone
/// was unpaired.
pub fn take_back(c: &Connection, id: i64, by_device: Option<i64>) -> Result<bool> {
    let found: Option<(Option<i64>, Option<i64>)> =
        c.query_row("SELECT device_id, made_by_device FROM guest_passes WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    let Some((device, maker)) = found else { return Err(AppError::not_found("no such guest pass")) };
    if by_device.is_some() && maker != by_device {
        return Err(AppError::Forbidden("a phone takes back only the passes it handed out".into()));
    }
    let unpaired = match device {
        Some(device) => c.execute("DELETE FROM devices WHERE id=?1 AND guest=1", [device])? > 0,
        None => false,
    };
    c.execute("DELETE FROM guest_passes WHERE id=?1", [id])?;
    Ok(unpaired)
}

/// Redeems a key: the phone that asks is paired as a guest until the pass ends, and told its token (once). A key
/// pairs one phone.
pub fn redeem(c: &Connection, devices: &Devices, key: &str, name: &str, platform: &str, seen: &Seen) -> Result<(Device, String)> {
    let key = key.trim();
    let refused = || AppError::Forbidden("this guest pass is not one of this server's".into());
    if !key.starts_with(PREFIX) || key.len() > 80 {
        return Err(refused());
    }
    let t = now();
    let found: Option<(i64, Option<i64>, i64, Option<i64>)> = c
        .query_row("SELECT id, ends_at, redeem_by, redeemed_at FROM guest_passes WHERE key_hash=?1", [sha256_hex(key.as_bytes())], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .optional()?;
    let Some((id, ends_at, redeem_by, redeemed_at)) = found else { return Err(refused()) };
    if redeemed_at.is_some() {
        return Err(AppError::Forbidden("this guest pass was used already: ask for a new one".into()));
    }
    if ends_at.is_some_and(|end| end <= t) || redeem_by <= t {
        return Err(AppError::Forbidden("this guest pass has run out: ask for a new one".into()));
    }
    // Claimed before the phone is paired, so that two phones redeeming at once cannot both get in.
    if c.execute("UPDATE guest_passes SET redeemed_at=?1 WHERE id=?2 AND redeemed_at IS NULL", params![t, id])? == 0 {
        return Err(AppError::Forbidden("this guest pass was used already: ask for a new one".into()));
    }
    let (device, token) = devices.pair_guest(c, name, platform, ends_at, seen)?;
    c.execute("UPDATE guest_passes SET device_id=?1 WHERE id=?2", params![device.id, id])?;
    Ok((device, token))
}

/// The link a pass is handed over as: the join page, and after `#` what the phone needs, as base64url JSON:
/// `{"v": 1, "server": {"id", "name"}, "key", "until", "outside": {"enabled", "addresses", "port", "certificate"},
/// "home"}`, `home` being the address the pass was made at on the home network, if it was.
pub fn link(server: &Value, key: &str, until: Option<i64>, home: Option<&str>, outside: &Value) -> String {
    let mut payload = json!({ "v": 1, "server": server, "key": key, "until": until, "outside": outside });
    if let Some(home) = home {
        payload["home"] = json!(home);
    }
    format!("{JOIN_PAGE}#{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(payload.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pass_lasts_an_hour_a_day_a_week_or_until_taken_back() {
        assert_eq!(lasts("hour").unwrap(), Some(3600));
        assert_eq!(lasts("day").unwrap(), Some(86_400));
        assert_eq!(lasts("week").unwrap(), Some(604_800));
        assert_eq!(lasts("always").unwrap(), None);
        assert!(lasts("year").is_err());
    }

    #[test]
    fn where_a_pass_stands() {
        let t = 1_000_000;
        assert_eq!(state(t, Some(t + 10), t + 10, None, None), "waiting");
        assert_eq!(state(t, Some(t - 1), t - 1, None, None), "ended");
        assert_eq!(state(t, None, t - 1, None, None), "lapsed");
        assert_eq!(state(t, None, t + 10, Some(3), Some(t - 5)), "in_use");
        assert_eq!(state(t, None, t + 10, None, Some(t - 5)), "unpaired");
    }

    #[test]
    fn the_link_carries_the_pass_after_the_hash() {
        let link =
            link(&json!({ "id": "abc", "name": "Home" }), "kp_key", Some(5), Some("http://192.168.1.2:8080"), &json!({ "enabled": false }));
        let (page, rest) = link.split_once('#').unwrap();
        assert_eq!(page, JOIN_PAGE);
        let decoded: Value = serde_json::from_slice(&base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(rest).unwrap()).unwrap();
        assert_eq!(decoded["key"], "kp_key");
        assert_eq!(decoded["server"]["name"], "Home");
        assert_eq!(decoded["until"], 5);
        assert_eq!(decoded["home"], "http://192.168.1.2:8080");
    }
}
