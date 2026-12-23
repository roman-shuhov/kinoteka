//! Phones and televisions paired with the server at home.
//!
//! An app on the home network pairs once and gets a token of its own: a random 256-bit secret, kept only as its
//! SHA-256, so a copy of the database pairs nobody. The token lets the app watch (never manage) at home, and from
//! outside too once the owner allows that device; the first device paired is allowed by itself, being the owner's.
//! From outside, a device talks to the server over TLS with the server's own certificate, whose fingerprint it
//! learnt while pairing at home: no certificate authority, nothing on the internet but the server itself.
//!
//! Apps only watch: photos stay on the web client at home. Every film a device starts is written down, so the owner
//! sees which device watched what, and from where.

use crate::access::Seen;
use crate::auth::{user_get, UserRef};
use crate::db::Db;
use crate::error::{AppError, Result};
use crate::util::{now, random_bytes, sha256_hex};
use base64::Engine;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What a device token starts with, so the guard knows it from a sign-in session without asking the database twice.
pub const PREFIX: &str = "kd_";
/// Entries kept in each device's log.
const LOG_KEEP: i64 = 500;

/// A paired device, as a request carries it.
#[derive(Clone, Debug)]
pub struct Device {
    pub id: i64,
    pub name: String,
    /// The account it was paired under, if somebody was signed in.
    pub user: Option<UserRef>,
    /// May connect from outside the home network.
    pub outside: bool,
    /// Paired by a guest pass (see `passes`): it watches until `ends_at`, and its token stops working then.
    pub guest: bool,
    pub ends_at: Option<i64>,
    /// May hand out guest passes, as the owner allowed.
    pub share: bool,
}

struct Cached {
    device: Device,
    checked: Instant,
    touched: i64,
}

pub struct Devices {
    db: Arc<Db>,
    cache: Mutex<HashMap<String, Cached>>,
}

fn token_hash(token: &str) -> String {
    sha256_hex(token.as_bytes())
}

/// A name for a device that did not say what it is called.
fn clean_name(name: &str, platform: &str) -> String {
    let name: String = name.trim().chars().filter(|c| !c.is_control()).take(60).collect();
    if !name.is_empty() {
        return name;
    }
    match platform {
        "ios" => "iPhone",
        "ipados" => "iPad",
        "macos" => "Mac",
        "windows" => "Windows PC",
        "linux" => "Linux PC",
        "tvos" => "Apple TV",
        "android" => "Android phone",
        "androidtv" => "Android TV",
        "quest" => "Meta Quest",
        "roku" => "Roku",
        "webos" => "LG TV",
        "tizen" => "Samsung TV",
        "tv" | "dlna" => "Television",
        _ => "Device",
    }
    .to_string()
}

/// Whether a device of this platform is a television: something that stays where it was paired.
fn stays_home(platform: &str) -> bool {
    matches!(platform, "tvos" | "androidtv" | "roku" | "webos" | "tizen" | "tv" | "dlna")
}

impl Devices {
    pub fn new(db: Arc<Db>) -> Devices {
        Devices { db, cache: Mutex::new(HashMap::new()) }
    }

    /// Pairs a device seen at home. The first phone or tablet is allowed outside by itself: the owner's own, as a
    /// rule, paired before there is anybody to ask. A television never leaves home, so it does not use that up.
    pub fn pair(&self, name: &str, platform: &str, user: Option<&UserRef>, seen: &Seen) -> Result<(Device, String)> {
        let token = format!("{PREFIX}{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random_bytes::<32>()?));
        let platform: String = platform.trim().to_ascii_lowercase().chars().filter(|c| c.is_ascii_alphanumeric()).take(20).collect();
        let name = clean_name(name, &platform);
        let t = now();
        let c = self.db.get()?;
        let first: bool =
            !stays_home(&platform) && c.query_row("SELECT NOT EXISTS(SELECT 1 FROM devices WHERE outside=1)", [], |r| r.get(0))?;
        c.execute(
            "INSERT INTO devices(name, platform, token_hash, user_id, outside, created_at, last_seen, address) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7)",
            params![name, platform, token_hash(&token), user.map(|u| u.id), first, t, seen.ip.to_string()],
        )?;
        let device =
            Device { id: c.last_insert_rowid(), name, user: user.cloned(), outside: first, guest: false, ends_at: None, share: false };
        Ok((device, token))
    }

    /// Pairs a guest's phone by its pass (see `passes::redeem`), wherever it is: it may come in from outside, and
    /// watches until `ends_at`.
    pub fn pair_guest(&self, c: &Connection, name: &str, platform: &str, ends_at: Option<i64>, seen: &Seen) -> Result<(Device, String)> {
        let token = format!("{PREFIX}{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random_bytes::<32>()?));
        let platform: String = platform.trim().to_ascii_lowercase().chars().filter(|c| c.is_ascii_alphanumeric()).take(20).collect();
        let name = clean_name(name, &platform);
        let t = now();
        c.execute(
            "INSERT INTO devices(name, platform, token_hash, user_id, outside, created_at, last_seen, address, guest, ends_at)
             VALUES(?1, ?2, ?3, NULL, 1, ?4, ?4, ?5, 1, ?6)",
            params![name, platform, token_hash(&token), t, seen.ip.to_string(), ends_at],
        )?;
        let device = Device { id: c.last_insert_rowid(), name, user: None, outside: true, guest: true, ends_at, share: false };
        Ok((device, token))
    }

    /// The device a token belongs to. Remembered for a few seconds; the database stays the authority, so a device
    /// removed or no longer allowed outside is cut off at once.
    pub fn resolve(&self, token: &str, seen: &Seen) -> Option<Device> {
        if !token.starts_with(PREFIX) || token.len() > 80 {
            return None;
        }
        let key = token_hash(token);
        let t = now();
        {
            let cache = self.cache.lock().unwrap();
            if let Some(c) = cache.get(&key) {
                if c.checked.elapsed() < Duration::from_secs(2) && t - c.touched < 300 && !c.device.ends_at.is_some_and(|end| end <= t) {
                    return Some(c.device.clone());
                }
            }
        }
        let found = crate::api::blocking(|| -> Option<Device> {
            let c = self.db.get().ok()?;
            type Row = (i64, String, Option<i64>, bool, i64, bool, Option<i64>, bool);
            let (id, name, user_id, outside, last_seen, guest, ends_at, share): Row = c
                .query_row(
                    "SELECT id, name, user_id, outside, last_seen, guest, ends_at, share FROM devices WHERE token_hash=?1",
                    [&key],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)),
                )
                .optional()
                .ok()??;
            // A guest whose pass has ended is nobody now.
            if ends_at.is_some_and(|end| end <= t) {
                return None;
            }
            let user = match user_id {
                Some(u) => Some(user_get(&c, u).ok()?),
                None => None,
            };
            if t - last_seen >= 60 || !seen.home {
                let _ = c.execute(
                    "UPDATE devices SET last_seen=?1, address=?2, outside_seen=CASE WHEN ?3 THEN ?1 ELSE outside_seen END WHERE id=?4",
                    params![t, seen.ip.to_string(), !seen.home, id],
                );
            }
            Some(Device { id, name, user, outside, guest, ends_at, share })
        });
        let mut cache = self.cache.lock().unwrap();
        match &found {
            Some(device) => {
                if cache.len() > 2000 {
                    cache.clear();
                }
                cache.insert(key, Cached { device: device.clone(), checked: Instant::now(), touched: t });
            }
            None => {
                cache.remove(&key);
            }
        }
        found
    }

    /// Forget what was remembered after devices change.
    pub fn forget(&self) {
        self.cache.lock().unwrap().clear();
    }
}

/// Writes down what a device did: started a film here or on a television, or took one along to watch later.
pub fn log(c: &Connection, device: i64, what: &str, item: Option<i64>, file: Option<i64>, seen: &Seen) -> Result<()> {
    let title: String = match item {
        Some(id) => c
            .query_row(
                "SELECT CASE WHEN i.kind='episode' AND r.title IS NOT NULL
                             THEN r.title || ' · S' || COALESCE(i.season_number, 0) || ' E' || COALESCE(i.index_number, 0) || ' · ' || i.title
                             ELSE i.title END
                 FROM items i LEFT JOIN items r ON r.id=i.root_id WHERE i.id=?1",
                [id],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_default(),
        None => String::new(),
    };
    c.execute(
        "INSERT INTO device_log(device_id, at, what, item_id, file_id, title, address, outside) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![device, now(), what, item, file, title, seen.ip.to_string(), !seen.home],
    )?;
    c.execute(
        "DELETE FROM device_log WHERE device_id=?1 AND id NOT IN (SELECT id FROM device_log WHERE device_id=?1 ORDER BY id DESC LIMIT ?2)",
        params![device, LOG_KEEP],
    )?;
    Ok(())
}

/// Whether the device started this title this way (`play` on itself, `television`, `dlna`, or `kept` to watch
/// later) from the same side, home or outside, in the last few minutes: it is asking again, for another sound
/// track or quality, or to go on fetching.
pub fn started_lately(c: &Connection, device: i64, item: i64, what: &str, seen: &Seen) -> bool {
    c.query_row(
        "SELECT EXISTS(SELECT 1 FROM device_log WHERE device_id=?1 AND item_id=?2 AND what=?3 AND outside=?4 AND at > ?5)",
        params![device, item, what, !seen.home, now() - 300],
        |r| r.get(0),
    )
    .unwrap_or(false)
}

/// Every paired device, newest first, with its owner and what it watched last.
pub fn list(c: &Connection, recent: i64) -> Result<Vec<Value>> {
    let mut stmt = c.prepare(
        "SELECT d.id, d.name, d.platform, d.user_id, u.name, d.outside, d.created_at, d.last_seen, d.address, d.outside_seen,
                (SELECT COUNT(*) FROM device_log l WHERE l.device_id=d.id AND l.what<>'kept'), d.guest, d.ends_at, d.share
         FROM devices d LEFT JOIN users u ON u.id=d.user_id ORDER BY d.last_seen DESC, d.id DESC",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(json!({
            "id": r.get::<_, i64>(0)?,
            "name": r.get::<_, String>(1)?,
            "platform": r.get::<_, String>(2)?,
            "user": r.get::<_, Option<i64>>(3)?.map(|id| json!({ "id": id, "name": r.get::<_, Option<String>>(4).ok().flatten() })),
            "outside": r.get::<_, bool>(5)?,
            "created_at": r.get::<_, i64>(6)?,
            "last_seen": r.get::<_, i64>(7)?,
            "address": r.get::<_, String>(8)?,
            "outside_seen": r.get::<_, Option<i64>>(9)?,
            "played": r.get::<_, i64>(10)?,
            "guest": r.get::<_, bool>(11)?,
            "ends_at": r.get::<_, Option<i64>>(12)?,
            "share": r.get::<_, bool>(13)?,
        }))
    })?;
    let mut out: Vec<Value> = rows.collect::<rusqlite::Result<_>>()?;
    for device in &mut out {
        let id = device["id"].as_i64().unwrap_or(0);
        device["recent"] = json!(log_of(c, id, recent, 0)?);
    }
    Ok(out)
}

/// A device's log, newest first.
pub fn log_of(c: &Connection, device: i64, limit: i64, offset: i64) -> Result<Vec<Value>> {
    let mut stmt = c.prepare(
        "SELECT at, what, item_id, file_id, title, address, outside FROM device_log WHERE device_id=?1 ORDER BY id DESC LIMIT ?2 OFFSET ?3",
    )?;
    let rows = stmt.query_map(params![device, limit, offset], |r| {
        Ok(json!({
            "at": r.get::<_, i64>(0)?,
            "what": r.get::<_, String>(1)?,
            "item": r.get::<_, Option<i64>>(2)?,
            "file": r.get::<_, Option<i64>>(3)?,
            "title": r.get::<_, String>(4)?,
            "address": r.get::<_, String>(5)?,
            "outside": r.get::<_, bool>(6)?,
        }))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn update(c: &Connection, id: i64, name: Option<&str>, outside: Option<bool>, share: Option<bool>) -> Result<()> {
    let (platform, guest): (String, bool) = c
        .query_row("SELECT platform, guest FROM devices WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?
        .ok_or_else(|| AppError::not_found("no such device"))?;
    if let Some(share) = share {
        if share && (guest || stays_home(&platform)) {
            // Passing access on is for the household's own phones.
            return Err(AppError::bad("only the household's own phones and tablets hand out guest passes"));
        }
        c.execute("UPDATE devices SET share=?1 WHERE id=?2", params![share, id])?;
    }
    if let Some(name) = name {
        c.execute("UPDATE devices SET name=?1 WHERE id=?2", params![clean_name(name, &platform), id])?;
    }
    if let Some(outside) = outside {
        if outside && platform == "dlna" {
            // It never signs in or pairs: what finds the library by DLNA plays at home only.
            return Err(AppError::bad("a television without the app plays at home only"));
        }
        c.execute("UPDATE devices SET outside=?1 WHERE id=?2", params![outside, id])?;
    }
    Ok(())
}

pub fn remove(c: &Connection, id: i64) -> Result<()> {
    if c.execute("DELETE FROM devices WHERE id=?1", [id])? == 0 {
        return Err(AppError::not_found("no such device"));
    }
    Ok(())
}

/// Whether an item belongs in an app: anything but what is in a library of photos.
pub fn item_is_media(c: &Connection, item: i64) -> bool {
    c.query_row("SELECT l.kind FROM items i JOIN libraries l ON l.id=i.library_id WHERE i.id=?1", [item], |r| r.get::<_, String>(0))
        .map(|kind| kind != "photos")
        .unwrap_or(true)
}

/// The same for a file.
pub fn file_is_media(c: &Connection, file: i64) -> bool {
    c.query_row("SELECT item_id FROM files WHERE id=?1", [file], |r| r.get::<_, i64>(0)).map(|item| item_is_media(c, item)).unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::access::Reason;
    use std::net::IpAddr;

    fn seen(ip: &str, home: bool) -> Seen {
        Seen { ip: ip.parse::<IpAddr>().unwrap(), home, reason: Reason::HomeRange, https: !home, via_proxy: false }
    }

    fn db() -> (tempfile::TempDir, Arc<Db>) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("k.db")).unwrap();
        (dir, db)
    }

    #[test]
    fn the_first_device_may_watch_from_outside_and_the_next_must_be_allowed() {
        let (_dir, db) = db();
        let devices = Devices::new(db.clone());
        let (first, token) = devices.pair("Roma's iPhone", "ios", None, &seen("192.168.1.20", true)).unwrap();
        assert!(first.outside);
        assert!(token.starts_with(PREFIX));
        let (second, token2) = devices.pair("", "roku", None, &seen("192.168.1.30", true)).unwrap();
        assert!(!second.outside);
        assert_eq!(second.name, "Roku");
        assert_eq!(devices.resolve(&token, &seen("203.0.113.9", false)).map(|d| d.id), Some(first.id));
        assert_eq!(devices.resolve(&token2, &seen("192.168.1.30", true)).map(|d| d.outside), Some(false));
        // Seen from outside: that is noted.
        let c = db.get().unwrap();
        let (address, outside_seen): (String, Option<i64>) =
            c.query_row("SELECT address, outside_seen FROM devices WHERE id=?1", [first.id], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(address, "203.0.113.9");
        assert!(outside_seen.is_some());
        // Allowed, renamed, removed: the change is seen at once.
        update(&c, second.id, Some("Living room"), Some(true), None).unwrap();
        devices.forget();
        let again = devices.resolve(&token2, &seen("192.168.1.30", true)).unwrap();
        assert!(again.outside);
        assert_eq!(again.name, "Living room");
        remove(&c, second.id).unwrap();
        devices.forget();
        assert!(devices.resolve(&token2, &seen("192.168.1.30", true)).is_none());
        assert!(devices.resolve("kd_not-a-token", &seen("192.168.1.30", true)).is_none());
        assert!(devices.resolve(&token[PREFIX.len()..], &seen("192.168.1.30", true)).is_none());
    }

    #[test]
    fn a_television_paired_first_leaves_the_way_out_to_the_first_phone() {
        let (_dir, db) = db();
        let devices = Devices::new(db);
        for (platform, name) in
            [("webos", "LG TV"), ("tizen", "Samsung TV"), ("tv", "Television"), ("roku", "Roku"), ("androidtv", "Android TV")]
        {
            let (tv, _) = devices.pair("", platform, None, &seen("192.168.1.40", true)).unwrap();
            assert!(!tv.outside, "{platform} stays at home");
            assert_eq!(tv.name, name);
        }
        let (phone, _) = devices.pair("", "android", None, &seen("192.168.1.21", true)).unwrap();
        assert!(phone.outside);
        let (tablet, _) = devices.pair("", "ipados", None, &seen("192.168.1.22", true)).unwrap();
        assert!(!tablet.outside);
        // The owner may still let a television out by hand.
        let c = devices.db.get().unwrap();
        let id: i64 = c.query_row("SELECT id FROM devices WHERE platform='androidtv'", [], |r| r.get(0)).unwrap();
        update(&c, id, None, Some(true), None).unwrap();
        // A television does not hand out guest passes.
        assert!(update(&c, id, None, None, Some(true)).is_err());
    }

    #[test]
    fn a_guest_pass_pairs_one_phone_once_from_outside_until_it_ends_and_taking_it_back_unpairs_it() {
        let (_dir, db) = db();
        let devices = Devices::new(db.clone());
        let c = db.get().unwrap();
        let away = seen("203.0.113.50", false);
        let made = crate::passes::make(&c, "hour", "Anna", "Roma", None).unwrap();
        assert!(made.key.starts_with(crate::passes::PREFIX));
        assert!(made.ends_at.is_some_and(|end| end > now() + 3500));
        assert_eq!(crate::passes::list(&c, None).unwrap()[0]["state"], "waiting");
        // A wrong key pairs nobody; the right one pairs a guest who may come in from outside, once.
        assert!(crate::passes::redeem(&c, &devices, "kp_wrong", "Anna's phone", "android", &away).is_err());
        let (guest, token) = crate::passes::redeem(&c, &devices, &made.key, "Anna's phone", "android", &away).unwrap();
        assert!(guest.guest && guest.outside && !guest.share);
        assert_eq!(guest.ends_at, made.ends_at);
        assert!(crate::passes::redeem(&c, &devices, &made.key, "Someone else", "ios", &away).is_err());
        assert_eq!(devices.resolve(&token, &away).map(|d| d.id), Some(guest.id));
        let listed = crate::passes::list(&c, None).unwrap();
        assert_eq!(listed[0]["state"], "in_use");
        assert_eq!(listed[0]["device"]["name"], "Anna's phone");
        // A guest does not pass access on.
        assert!(update(&c, guest.id, None, None, Some(true)).is_err());
        // Its pass ends: its token stops working at once.
        c.execute("UPDATE devices SET ends_at=?1 WHERE id=?2", params![now() - 1, guest.id]).unwrap();
        devices.forget();
        assert!(devices.resolve(&token, &away).is_none());
        // Another pass, taken back once used: its phone is unpaired.
        let second = crate::passes::make(&c, "always", "", "Roma", None).unwrap();
        assert!(second.ends_at.is_none());
        let (other, token2) = crate::passes::redeem(&c, &devices, &second.key, "", "ios", &away).unwrap();
        assert_eq!(other.name, "iPhone");
        assert!(crate::passes::take_back(&c, second.id, None).unwrap());
        devices.forget();
        assert!(devices.resolve(&token2, &away).is_none());
        // A phone takes back only what it handed out.
        let (owner, _) = devices.pair("Roma's iPhone", "ios", None, &seen("192.168.1.20", true)).unwrap();
        let mine = crate::passes::make(&c, "day", "", "Roma's iPhone", Some(owner.id)).unwrap();
        assert_eq!(crate::passes::list(&c, Some(owner.id)).unwrap().len(), 1);
        assert!(crate::passes::take_back(&c, made.id, Some(owner.id)).is_err());
        assert!(!crate::passes::take_back(&c, mine.id, Some(owner.id)).unwrap());
    }

    #[test]
    fn what_a_device_played_is_written_down_and_kept_short() {
        let (_dir, db) = db();
        let devices = Devices::new(db.clone());
        let (device, _) = devices.pair("TV", "androidtv", None, &seen("192.168.1.40", true)).unwrap();
        let c = db.get().unwrap();
        for _ in 0..(LOG_KEEP + 5) {
            log(&c, device.id, "play", None, None, &seen("203.0.113.9", false)).unwrap();
        }
        let count: i64 = c.query_row("SELECT COUNT(*) FROM device_log WHERE device_id=?1", [device.id], |r| r.get(0)).unwrap();
        assert_eq!(count, LOG_KEEP);
        let listed = list(&c, 3).unwrap();
        assert_eq!(listed[0]["recent"].as_array().map(Vec::len), Some(3));
        assert_eq!(listed[0]["recent"][0]["outside"], true);
        assert_eq!(listed[0]["played"], LOG_KEEP);
    }

    #[test]
    fn asking_again_is_told_from_starting_anew() {
        let (_dir, db) = db();
        let devices = Devices::new(db.clone());
        let (device, _) = devices.pair("Phone", "ios", None, &seen("192.168.1.20", true)).unwrap();
        let c = db.get().unwrap();
        let item = 7;
        let (home, away) = (seen("192.168.1.20", true), seen("203.0.113.9", false));
        assert!(!started_lately(&c, device.id, item, "television", &home));
        log(&c, device.id, "television", Some(item), None, &home).unwrap();
        // The same film on a television again, from the same side: another quality, not another evening.
        assert!(started_lately(&c, device.id, item, "television", &home));
        // On the phone itself, from outside, or another film: each is news.
        assert!(!started_lately(&c, device.id, item, "play", &home));
        assert!(!started_lately(&c, device.id, item, "television", &away));
        assert!(!started_lately(&c, device.id, item + 1, "television", &home));
        // Long enough ago, it is a new start.
        c.execute("UPDATE device_log SET at = at - 301", []).unwrap();
        assert!(!started_lately(&c, device.id, item, "television", &home));
        // A film taken along is written down, and is not a film watched.
        log(&c, device.id, "kept", Some(item), None, &home).unwrap();
        let listed = list(&c, 5).unwrap();
        assert_eq!((listed[0]["played"].as_i64(), listed[0]["recent"][0]["what"].as_str()), (Some(1), Some("kept")));
    }
}
