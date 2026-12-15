//! Accounts, sign-in sessions and the two access switches.
//!
//! * `access.outside`: `off` (connections from outside the home network are
//!   refused), `devices` (only phones and televisions paired at home and
//!   allowed out, over TLS: see `devices`) or `signin` (those devices, and
//!   anyone who signs in). There is no "open" choice.
//! * `access.home`: `open` (anyone at home can do everything, no sign-in),
//!   `watch` (anyone at home can watch; managing needs an admin sign-in) or
//!   `signin` (everybody signs in).
//!
//! Passwords are stored as Argon2id hashes. A session is a random 256-bit
//! token; only its SHA-256 is stored, so a copy of the database cannot be
//! used to sign in.

use crate::access::Seen;
use crate::db::Db;
use crate::error::{AppError, Result};
use crate::util::{now, random_bytes, sha256_hex};
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use base64::Engine;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const COOKIE: &str = "kinoteka_session";
/// A session ends after this long without use.
pub const SESSION_IDLE: i64 = 30 * 24 * 3600;
const MAX_SESSIONS_PER_USER: i64 = 40;
pub const MIN_PASSWORD: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Admin,
    Viewer,
}

impl Role {
    pub fn parse(s: &str) -> Option<Role> {
        match s {
            "admin" => Some(Role::Admin),
            "viewer" => Some(Role::Viewer),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Admin => "admin",
            Role::Viewer => "viewer",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outside {
    Off,
    /// Paired devices only.
    Devices,
    SignIn,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Home {
    Open,
    Watch,
    SignIn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Modes {
    pub outside: Outside,
    pub home: Home,
}

impl Modes {
    pub fn outside_str(&self) -> &'static str {
        match self.outside {
            Outside::Off => "off",
            Outside::Devices => "devices",
            Outside::SignIn => "signin",
        }
    }
    pub fn home_str(&self) -> &'static str {
        match self.home {
            Home::Open => "open",
            Home::Watch => "watch",
            Home::SignIn => "signin",
        }
    }
    /// Unknown or missing values fall back to the safest reading that keeps
    /// the household working: nothing from outside, everything at home.
    pub fn load(db: &Db) -> Modes {
        let outside = match db.setting("access.outside").as_deref() {
            Some("signin") => Outside::SignIn,
            Some("devices") => Outside::Devices,
            _ => Outside::Off,
        };
        let home = match db.setting("access.home").as_deref() {
            Some("watch") => Home::Watch,
            Some("signin") => Home::SignIn,
            _ => Home::Open,
        };
        Modes { outside, home }
    }
    pub fn parse_outside(s: &str) -> Option<Outside> {
        match s {
            "off" => Some(Outside::Off),
            "devices" => Some(Outside::Devices),
            "signin" => Some(Outside::SignIn),
            _ => None,
        }
    }
    pub fn parse_home(s: &str) -> Option<Home> {
        match s {
            "open" => Some(Home::Open),
            "watch" => Some(Home::Watch),
            "signin" => Some(Home::SignIn),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct UserRef {
    pub id: i64,
    pub name: String,
    pub role: Role,
}

/// Who is behind a request. Attached to every request by the guard.
#[derive(Clone, Debug)]
pub struct Who {
    pub seen: Seen,
    /// The signed-in account, if any.
    pub user: Option<UserRef>,
    pub session: Option<i64>,
    /// What this request may do; `None` means it must sign in first.
    pub role: Option<Role>,
    /// The paired app this request comes from, if it is one. Apps only watch, and never see photos.
    pub device: Option<crate::devices::Device>,
    /// For a browser at home with the home network open, while a settings PIN is set: whether it entered the PIN.
    pub gate: Option<crate::settings_pin::Gate>,
}

impl Who {
    pub fn is_admin(&self) -> bool {
        self.role == Some(Role::Admin)
    }
    /// Whether this is a guest's phone, paired by a guest pass: it watches, and adds nothing to the library.
    pub fn is_guest(&self) -> bool {
        self.device.as_ref().is_some_and(|d| d.guest)
    }

    /// Refuses a guest's phone what only the household does: pinning a film, saving one from the provider's library.
    pub fn not_a_guest(&self) -> Result<()> {
        if self.is_guest() {
            return Err(AppError::Forbidden("a guest watches: pinning and saving films are for the household".into()));
        }
        Ok(())
    }

    pub fn require_user(&self) -> Result<&UserRef> {
        self.user.as_ref().ok_or_else(|| AppError::Unauthorized("sign in first".into()))
    }
}

// ───────────────────────────── passwords ─────────────────────────────

pub fn check_name(name: &str) -> Result<String> {
    let name = name.trim();
    let ok =
        (1..=40).contains(&name.chars().count()) && name.chars().all(|c| c.is_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-' | '@'));
    if !ok {
        return Err(AppError::bad("a name is 1–40 letters, digits, spaces or . _ - @"));
    }
    Ok(name.to_string())
}

pub fn check_password(password: &str, name: &str) -> Result<()> {
    if password.chars().count() < MIN_PASSWORD {
        return Err(AppError::bad(format!("a password needs at least {MIN_PASSWORD} characters; a short sentence works well")));
    }
    if password.len() > 512 {
        return Err(AppError::bad("that password is too long"));
    }
    if password.eq_ignore_ascii_case(name) {
        return Err(AppError::bad("the password cannot be the same as the name"));
    }
    Ok(())
}

pub fn hash_password(password: &str) -> anyhow::Result<String> {
    let salt = SaltString::encode_b64(&random_bytes::<16>()?).map_err(|e| anyhow::anyhow!("salt: {e}"))?;
    // Argon2id, 19 MiB, 2 passes: the current OWASP baseline.
    Ok(Argon2::default().hash_password(password.as_bytes(), &salt).map_err(|e| anyhow::anyhow!("hashing failed: {e}"))?.to_string())
}

pub fn verify_password(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|parsed| Argon2::default().verify_password(password.as_bytes(), &parsed).is_ok())
}

// ───────────────────────────── accounts ─────────────────────────────

pub fn user_add(conn: &Connection, name: &str, password: &str, role: Role) -> Result<i64> {
    let name = check_name(name)?;
    check_password(password, &name)?;
    if conn.query_row("SELECT 1 FROM users WHERE name=?1", [&name], |_| Ok(())).optional()?.is_some() {
        return Err(AppError::bad(format!("there is already an account called \"{name}\"")));
    }
    let hash = hash_password(password)?;
    conn.execute(
        "INSERT INTO users(name, password, role, created_at, updated_at) VALUES(?1, ?2, ?3, ?4, ?4)",
        params![name, hash, role.as_str(), now()],
    )?;
    Ok(conn.last_insert_rowid())
}

pub fn user_find(conn: &Connection, name: &str) -> Result<Option<UserRef>> {
    Ok(conn
        .query_row("SELECT id, name, role FROM users WHERE name=?1", [name.trim()], |r| {
            Ok(UserRef { id: r.get(0)?, name: r.get(1)?, role: Role::parse(&r.get::<_, String>(2)?).unwrap_or(Role::Viewer) })
        })
        .optional()?)
}

pub fn user_get(conn: &Connection, id: i64) -> Result<UserRef> {
    conn.query_row("SELECT id, name, role FROM users WHERE id=?1", [id], |r| {
        Ok(UserRef { id: r.get(0)?, name: r.get(1)?, role: Role::parse(&r.get::<_, String>(2)?).unwrap_or(Role::Viewer) })
    })
    .optional()?
    .ok_or_else(|| AppError::not_found("no such account"))
}

/// Sets a new password and signs the account out everywhere except `keep`.
pub fn user_set_password(conn: &Connection, id: i64, password: &str, keep: Option<i64>) -> Result<()> {
    let user = user_get(conn, id)?;
    check_password(password, &user.name)?;
    let hash = hash_password(password)?;
    conn.execute("UPDATE users SET password=?1, updated_at=?2 WHERE id=?3", params![hash, now(), id])?;
    conn.execute("DELETE FROM auth_sessions WHERE user_id=?1 AND id IS NOT ?2", params![id, keep])?;
    Ok(())
}

pub fn count_users(conn: &Connection) -> (i64, i64) {
    conn.query_row("SELECT COUNT(*), COALESCE(SUM(role='admin'), 0) FROM users", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap_or((0, 0))
}

/// Refuses a change that would leave sign-in required with nobody able to manage the server.
pub fn check_modes(conn: &Connection, modes: Modes) -> Result<()> {
    let (users, admins) = count_users(conn);
    if modes.outside == Outside::SignIn && users == 0 {
        return Err(AppError::bad("add an account first: outside connections need one to sign in with"));
    }
    if modes.home != Home::Open && admins == 0 {
        return Err(AppError::bad("add an admin account first, or nobody could change settings any more"));
    }
    Ok(())
}

// ───────────────────────────── throttle ─────────────────────────────

const FAIL_WINDOW: i64 = 600;
const FAIL_LIMIT_PER_ADDRESS: usize = 5;
const FAIL_LIMIT_OUTSIDE: usize = 40;

/// Slows down password guessing: per address, and across all outside addresses.
#[derive(Default)]
pub struct Throttle {
    per_address: HashMap<String, VecDeque<i64>>,
    outside: VecDeque<i64>,
}

/// One bucket per IPv4 address or per IPv6 /64 (one household, typically).
fn bucket(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(a) => a.to_string(),
        IpAddr::V6(a) => {
            let s = a.segments();
            format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
        }
    }
}

impl Throttle {
    fn prune(q: &mut VecDeque<i64>, t: i64) {
        while q.front().is_some_and(|f| t - *f >= FAIL_WINDOW) {
            q.pop_front();
        }
    }

    /// Seconds to wait before this address may try again, if it has to.
    pub fn blocked(&mut self, ip: IpAddr, home: bool, t: i64) -> Option<i64> {
        let key = bucket(ip);
        if let Some(q) = self.per_address.get_mut(&key) {
            Self::prune(q, t);
            if q.len() >= FAIL_LIMIT_PER_ADDRESS {
                return Some(FAIL_WINDOW - (t - q[0]));
            }
            if q.is_empty() {
                self.per_address.remove(&key);
            }
        }
        if !home {
            Self::prune(&mut self.outside, t);
            if self.outside.len() >= FAIL_LIMIT_OUTSIDE {
                return Some(FAIL_WINDOW - (t - self.outside[0]));
            }
        }
        None
    }

    pub fn failed(&mut self, ip: IpAddr, home: bool, t: i64) {
        if self.per_address.len() > 20_000 {
            self.per_address.retain(|_, q| q.back().is_some_and(|b| t - *b < FAIL_WINDOW));
        }
        self.per_address.entry(bucket(ip)).or_default().push_back(t);
        if !home {
            self.outside.push_back(t);
        }
    }

    /// A correct password clears the address, and gives back the slot it took
    /// from the count for all outside addresses.
    pub fn succeeded(&mut self, ip: IpAddr, home: bool) {
        self.per_address.remove(&bucket(ip));
        if !home {
            self.outside.pop_back();
        }
    }

    /// Checks and counts in one step. Every attempt is counted before its
    /// password is even looked at, so a burst of parallel guesses cannot slip
    /// past the limit while the first ones are still being checked.
    pub fn admit(&mut self, ip: IpAddr, home: bool, t: i64) -> Result<()> {
        if let Some(wait) = self.blocked(ip, home, t) {
            return Err(AppError::TooMany(format!("too many wrong attempts; try again in {} minutes", (wait + 59) / 60)));
        }
        self.failed(ip, home, t);
        Ok(())
    }
}

// ───────────────────────────── sessions ─────────────────────────────

struct Cached {
    user: UserRef,
    session: i64,
    checked: Instant,
    touched: i64,
}

pub struct Auth {
    db: Arc<Db>,
    cache: Mutex<HashMap<String, Cached>>,
    throttle: Mutex<Throttle>,
    modes: Mutex<(Instant, Modes)>,
    /// Hashing is deliberately expensive; never run more than two at once.
    gate: tokio::sync::Semaphore,
    /// Verified when the account does not exist, so that case takes just as long.
    decoy: String,
    /// Handed to plugins in their environment; accepted only from this machine itself.
    plugin_token: String,
}

pub fn new_token() -> anyhow::Result<String> {
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random_bytes::<32>()?))
}

fn token_hash(token: &str) -> String {
    sha256_hex(token.as_bytes())
}

/// "Chrome on Android" — enough to recognise a device in the list.
pub fn device_label(user_agent: &str) -> String {
    let ua = user_agent;
    let has = |s: &str| ua.contains(s);
    let os = if has("iPhone") {
        "iPhone"
    } else if has("iPad") {
        "iPad"
    } else if has("Tizen") || has("Web0S") || has("webOS") || has("SMART-TV") || has("SmartTV") || has("AFT") || has("BRAVIA") {
        "TV"
    } else if has("Android") {
        "Android"
    } else if has("CrOS") {
        "ChromeOS"
    } else if has("Mac OS X") || has("Macintosh") {
        "Mac"
    } else if has("Windows") {
        "Windows"
    } else if has("Linux") {
        "Linux"
    } else {
        ""
    };
    let browser = if has("Edg/") {
        "Edge"
    } else if has("OPR/") {
        "Opera"
    } else if has("Firefox/") {
        "Firefox"
    } else if has("Chrome/") || has("CriOS/") {
        "Chrome"
    } else if has("Safari/") {
        "Safari"
    } else {
        ""
    };
    match (browser, os) {
        ("", "") => {
            let short: String = ua.chars().filter(|c| !c.is_control()).take(40).collect();
            if short.is_empty() {
                "Unknown device".into()
            } else {
                short
            }
        }
        (b, "") => b.to_string(),
        ("", o) => o.to_string(),
        (b, o) => format!("{b} on {o}"),
    }
}

impl Auth {
    pub fn new(db: Arc<Db>, plugin_token: String) -> anyhow::Result<Auth> {
        let modes = Modes::load(&db);
        Ok(Auth {
            plugin_token,
            decoy: hash_password(&new_token()?)?,
            cache: Mutex::new(HashMap::new()),
            throttle: Mutex::new(Throttle::default()),
            modes: Mutex::new((Instant::now(), modes)),
            gate: tokio::sync::Semaphore::new(2),
            db,
        })
    }

    /// The access switches. Re-read every few seconds so a change made with
    /// the command line reaches a running server.
    pub fn modes(&self) -> Modes {
        let mut m = self.modes.lock().unwrap();
        if m.0.elapsed() > Duration::from_secs(3) {
            *m = (Instant::now(), Modes::load(&self.db));
        }
        m.1
    }

    pub fn set_modes(&self, modes: Modes) -> Result<()> {
        check_modes(&*self.db.get()?, modes)?;
        self.db.set_setting("access.outside", modes.outside_str())?;
        self.db.set_setting("access.home", modes.home_str())?;
        *self.modes.lock().unwrap() = (Instant::now(), modes);
        Ok(())
    }

    /// Checks a name and password and opens a session. Deliberately slow.
    pub async fn sign_in(&self, name: &str, password: &str, seen: &Seen, label: &str) -> Result<(UserRef, String, i64)> {
        let t = now();
        self.throttle.lock().unwrap().admit(seen.ip, seen.home, t)?;
        let _permit = self.gate.acquire().await.map_err(|_| AppError::unavailable("shutting down"))?;
        let (db, decoy) = (self.db.clone(), self.decoy.clone());
        let (name, password) = (name.trim().to_string(), password.to_string());
        let (label, address) = (label.to_string(), seen.ip.to_string());
        let found = tokio::task::spawn_blocking(move || -> Result<Option<(UserRef, String, i64)>> {
            let c = db.get()?;
            let row: Option<(i64, String)> =
                c.query_row("SELECT id, password FROM users WHERE name=?1", [&name], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
            let user = match row {
                Some((id, hash)) if password.len() <= 512 && verify_password(&password, &hash) => user_get(&c, id)?,
                Some(_) => return Ok(None),
                None => {
                    verify_password(&password, &decoy);
                    return Ok(None);
                }
            };
            let token = new_token()?;
            c.execute(
                "INSERT INTO auth_sessions(user_id, token_hash, label, address, created_at, last_seen, expires_at) VALUES(?1, ?2, ?3, ?4, ?5, ?5, ?6)",
                params![user.id, token_hash(&token), label, address, t, t + SESSION_IDLE],
            )?;
            let session = c.last_insert_rowid();
            c.execute("DELETE FROM auth_sessions WHERE expires_at < ?1", [t])?;
            c.execute(
                "DELETE FROM auth_sessions WHERE user_id=?1 AND id NOT IN (SELECT id FROM auth_sessions WHERE user_id=?1 ORDER BY last_seen DESC, id DESC LIMIT ?2)",
                params![user.id, MAX_SESSIONS_PER_USER],
            )?;
            Ok(Some((user, token, session)))
        })
        .await??;
        match found {
            Some(done) => {
                self.throttle.lock().unwrap().succeeded(seen.ip, seen.home);
                Ok(done)
            }
            // One answer for "no such account" and "wrong password".
            None => Err(AppError::Unauthorized("that name and password do not match".into())),
        }
    }

    /// Counts an attempt at something guessed like a password (a guest pass's key) against the same limits.
    pub fn admit_attempt(&self, seen: &Seen) -> Result<()> {
        self.throttle.lock().unwrap().admit(seen.ip, seen.home, now())
    }

    /// The attempt was right: it is given back, as a correct password's is.
    pub fn attempt_succeeded(&self, seen: &Seen) {
        self.throttle.lock().unwrap().succeeded(seen.ip, seen.home);
    }

    /// Re-checks the password of a signed-in account (before changing it).
    pub async fn confirm_password(&self, user: i64, password: &str, seen: &Seen) -> Result<()> {
        self.throttle.lock().unwrap().admit(seen.ip, seen.home, now())?;
        let _permit = self.gate.acquire().await.map_err(|_| AppError::unavailable("shutting down"))?;
        let (db, password) = (self.db.clone(), password.to_string());
        let ok = tokio::task::spawn_blocking(move || -> Result<bool> {
            let hash: String = db.get()?.query_row("SELECT password FROM users WHERE id=?1", [user], |r| r.get(0))?;
            Ok(password.len() <= 512 && verify_password(&password, &hash))
        })
        .await??;
        if !ok {
            return Err(AppError::Forbidden("the current password is not right".into()));
        }
        self.throttle.lock().unwrap().succeeded(seen.ip, seen.home);
        Ok(())
    }

    /// Resolves a session token. Remembered for two seconds; the database stays
    /// the authority, so a removed account or a password reset from the command
    /// line takes effect on a running server almost at once.
    pub fn session(&self, token: &str, seen: &Seen) -> Option<(UserRef, i64)> {
        if !(40..=64).contains(&token.len()) {
            return None;
        }
        let key = token_hash(token);
        let t = now();
        {
            let cache = self.cache.lock().unwrap();
            if let Some(c) = cache.get(&key) {
                if c.checked.elapsed() < Duration::from_secs(2) && t - c.touched < 300 {
                    return Some((c.user.clone(), c.session));
                }
            }
        }
        let found = crate::api::blocking(|| -> Option<(UserRef, i64)> {
            let c = self.db.get().ok()?;
            let (session, user_id, expires, last_seen): (i64, i64, i64, i64) = c
                .query_row("SELECT id, user_id, expires_at, last_seen FROM auth_sessions WHERE token_hash=?1", [&key], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })
                .optional()
                .ok()??;
            if expires < t {
                let _ = c.execute("DELETE FROM auth_sessions WHERE id=?1", [session]);
                return None;
            }
            let user = user_get(&c, user_id).ok()?;
            if t - last_seen >= 300 {
                let _ = c.execute(
                    "UPDATE auth_sessions SET last_seen=?1, expires_at=?2, address=?3 WHERE id=?4",
                    params![t, t + SESSION_IDLE, seen.ip.to_string(), session],
                );
            }
            Some((user, session))
        });
        let mut cache = self.cache.lock().unwrap();
        match &found {
            Some((user, session)) => {
                if cache.len() > 5000 {
                    cache.clear();
                }
                cache.insert(key, Cached { user: user.clone(), session: *session, checked: Instant::now(), touched: t });
            }
            None => {
                cache.remove(&key);
            }
        }
        found
    }

    /// True for the token plugins are handed. The comparison takes the same
    /// time wherever the first difference is.
    pub fn is_plugin_token(&self, token: &str) -> bool {
        let (a, b) = (token.as_bytes(), self.plugin_token.as_bytes());
        a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
    }

    /// Forget cached sessions after accounts or sessions change.
    pub fn forget(&self) {
        self.cache.lock().unwrap().clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords() {
        let h = hash_password("correct horse battery").unwrap();
        assert!(h.starts_with("$argon2id$"));
        assert!(verify_password("correct horse battery", &h));
        assert!(!verify_password("correct horse batterz", &h));
        assert!(!verify_password("anything", "not a hash"));
        assert_ne!(h, hash_password("correct horse battery").unwrap(), "every hash has its own salt");
        assert!(check_password("short", "roma").is_err());
        assert!(check_password("romaromaroma", "RomaRomaRoma").is_err());
        assert!(check_password("a longer phrase", "roma").is_ok());
        assert!(check_name("  Roma K. ").is_ok() && check_name("").is_err() && check_name("a/b").is_err() && check_name("x\ny").is_err());
    }

    #[test]
    fn guessing_is_slowed_down() {
        let mut t = Throttle::default();
        let ip: IpAddr = "203.0.113.9".parse().unwrap();
        for i in 0..5 {
            assert_eq!(t.blocked(ip, false, 1000 + i), None);
            t.failed(ip, false, 1000 + i);
        }
        assert!(t.blocked(ip, false, 1010).is_some_and(|w| w > 500));
        // Another address is not affected by this one…
        let other: IpAddr = "198.51.100.1".parse().unwrap();
        assert_eq!(t.blocked(other, false, 1010), None);
        // …and the block ends by itself.
        assert_eq!(t.blocked(ip, false, 1000 + FAIL_WINDOW + 5), None);
        // A correct password clears the count.
        t.failed(other, false, 2000);
        t.succeeded(other, false);
        assert!(!t.per_address.contains_key("198.51.100.1"));
    }

    #[test]
    fn spread_out_guessing_pauses_outside_sign_in_only() {
        let mut t = Throttle::default();
        for i in 0..40u32 {
            let ip = IpAddr::V4(std::net::Ipv4Addr::from(0xCB00_7100 + i));
            t.failed(ip, false, 5000);
        }
        let fresh: IpAddr = "192.0.2.200".parse().unwrap();
        assert!(t.blocked(fresh, false, 5001).is_some());
        assert_eq!(t.blocked("192.168.2.34".parse().unwrap(), true, 5001), None, "home sign-in keeps working");
    }

    #[test]
    fn attempts_are_counted_before_they_are_checked() {
        let mut t = Throttle::default();
        let ip: IpAddr = "203.0.113.9".parse().unwrap();
        // Five guesses arrive at once; all five are let in, the sixth is not,
        // although none of them has been answered yet.
        for _ in 0..5 {
            assert!(t.admit(ip, false, 100).is_ok());
        }
        assert!(matches!(t.admit(ip, false, 100), Err(AppError::TooMany(_))));
        // Ordinary use never builds up: each success gives its slot back.
        let mut t = Throttle::default();
        for n in 0..200 {
            assert!(t.admit(ip, false, 100 + n).is_ok());
            t.succeeded(ip, false);
        }
        assert!(t.outside.is_empty() && t.per_address.is_empty());
    }

    #[test]
    fn ipv6_is_counted_per_network() {
        let mut t = Throttle::default();
        for i in 0..5u16 {
            t.failed(format!("2001:db8:1:2::{i}").parse().unwrap(), false, 100);
        }
        assert!(t.blocked("2001:db8:1:2:ffff::1".parse().unwrap(), false, 101).is_some());
        assert_eq!(t.blocked("2001:db8:1:3::1".parse().unwrap(), false, 101), None);
    }

    #[test]
    fn devices() {
        assert_eq!(
            device_label(
                "Mozilla/5.0 (Linux; Android 15; Pixel 9) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Mobile Safari/537.36"
            ),
            "Chrome on Android"
        );
        assert_eq!(
            device_label("Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Mobile/15E148 Safari/604.1"),
            "Safari on iPhone"
        );
        assert_eq!(device_label("curl/8.5.0"), "curl/8.5.0");
        assert_eq!(device_label(""), "Unknown device");
    }

    #[test]
    fn tokens() {
        let a = new_token().unwrap();
        assert_eq!(a.len(), 43);
        assert_ne!(a, new_token().unwrap());
    }
}
