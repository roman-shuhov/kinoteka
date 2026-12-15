//! The settings PIN: at home, with the home network allowed to manage, managing the server asks for a number the owner
//! chose. Everyone at home still watches without it; changing the libraries, access or settings, handing out guest
//! passes, or a phone letting itself hand them out, takes it. So a guest on the household's Wi-Fi watches, and changes
//! nothing. A browser that entered it manages until it locks again or is closed, or after twelve hours without a
//! request; a phone gives it to let itself hand out passes. Signed-in admins are not asked for it.
//!
//! Setting: `settings_pin.hash` (Argon2 of the PIN; set means on), among no settings a client reads or writes. Read
//! again every few seconds, so a PIN taken off on the server's machine (`kinoteka settings-pin --off`) goes at once.

use crate::db::Db;
use crate::error::Result;
use crate::util::{now, random_bytes, sha256_hex};
use axum::http::{header, HeaderMap};
use base64::Engine;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// Where the PIN's hash is kept.
pub const SETTING: &str = "settings_pin.hash";
/// The cookie a browser keeps an entered PIN in, until it is closed.
pub const COOKIE: &str = "kinoteka_settings";
/// How long an entered PIN lasts without a request, in seconds.
const QUIET_FOR: i64 = 12 * 3600;

/// What the settings PIN means for one request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Gate {
    /// A browser at home that has not entered it: it watches.
    Locked,
    /// A browser at home that entered it lately: it manages.
    Entered,
}

#[derive(Default)]
pub struct SettingsPin {
    /// Whether a PIN is set: kept here for the guard, which asks on every request.
    on: AtomicBool,
    /// The browsers that entered it: their cookie's SHA-256, and when each last asked anything.
    entered: Mutex<HashMap<String, i64>>,
    /// Wrong PINs in a row, counted apart from the adult PIN's.
    tries: crate::pin::Pins,
}

impl SettingsPin {
    /// Whether a settings PIN is set.
    pub fn is_set(&self) -> bool {
        self.on.load(Ordering::Relaxed)
    }

    /// Reads the setting again: after a change here, and every few seconds for one made on the command line.
    pub fn reload(&self, db: &Db) {
        let on = db.setting(SETTING).is_some_and(|h| !h.is_empty());
        if !self.on.swap(on, Ordering::Relaxed) && on {
            // Set where there was none: nobody entered this one yet.
            self.entered.lock().unwrap().clear();
        }
    }

    /// Whether this request comes from a browser that entered the PIN lately; each request it makes keeps it so.
    pub fn entered(&self, headers: &HeaderMap) -> bool {
        let Some(token) = cookie(headers) else { return false };
        let key = sha256_hex(token.as_bytes());
        let t = now();
        let mut entered = self.entered.lock().unwrap();
        match entered.get_mut(&key) {
            Some(seen) if t - *seen < QUIET_FOR => {
                *seen = t;
                true
            }
            Some(_) => {
                entered.remove(&key);
                false
            }
            None => false,
        }
    }

    /// Checks a PIN against the one set; wrong ones in a row make the next try wait, whoever makes it. Blocking.
    pub fn check(&self, db: &Db, code: &str) -> Result<()> {
        self.tries.check_setting(db, SETTING, code, now())
    }

    /// The PIN was entered in a browser: a new token for its cookie.
    pub fn enter(&self) -> Result<String> {
        let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random_bytes::<32>()?);
        let t = now();
        let mut entered = self.entered.lock().unwrap();
        entered.retain(|_, seen| t - *seen < QUIET_FOR);
        entered.insert(sha256_hex(token.as_bytes()), t);
        Ok(token)
    }

    /// This browser locks the settings again.
    pub fn leave(&self, headers: &HeaderMap) {
        if let Some(token) = cookie(headers) {
            self.entered.lock().unwrap().remove(&sha256_hex(token.as_bytes()));
        }
    }

    /// The PIN was set, changed or taken off here: every browser enters the new one, and earlier wrong guesses count
    /// for nothing.
    pub fn changed(&self, db: &Db) {
        self.entered.lock().unwrap().clear();
        self.tries.forget_tries();
        self.reload(db);
    }
}

fn cookie(headers: &HeaderMap) -> Option<String> {
    for value in headers.get_all(header::COOKIE) {
        for part in value.to_str().unwrap_or("").split(';') {
            if let Some((k, v)) = part.trim().split_once('=') {
                if k == COOKIE && !v.is_empty() {
                    return Some(v.to_string());
                }
            }
        }
    }
    None
}

/// The cookie that keeps an entered PIN in this browser until it is closed.
pub fn set_cookie(token: &str, https: bool) -> String {
    format!("{COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict{}", if https { "; Secure" } else { "" })
}

/// The cookie taken away again.
pub fn clear_cookie() -> String {
    format!("{COOKIE}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0")
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn a_browser_that_entered_the_pin_is_known_by_its_cookie_until_it_leaves_or_the_pin_changes() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("k.db")).unwrap();
        let pin = SettingsPin::default();
        pin.reload(&db);
        assert!(!pin.is_set());
        db.set_setting(SETTING, &crate::auth::hash_password("2468").unwrap()).unwrap();
        pin.changed(&db);
        assert!(pin.is_set());
        assert!(pin.check(&db, "1357").is_err());
        pin.check(&db, "2468").unwrap();
        let token = pin.enter().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, HeaderValue::from_str(&format!("other=1; {COOKIE}={token}")).unwrap());
        assert!(pin.entered(&headers));
        assert!(!pin.entered(&HeaderMap::new()));
        pin.leave(&headers);
        assert!(!pin.entered(&headers));
        let again = pin.enter().unwrap();
        headers.insert(header::COOKIE, HeaderValue::from_str(&format!("{COOKIE}={again}")).unwrap());
        assert!(pin.entered(&headers));
        pin.changed(&db);
        assert!(!pin.entered(&headers));
        // Taken off on the command line: read again, and nothing is asked any more.
        db.set_setting(SETTING, "").unwrap();
        pin.reload(&db);
        assert!(!pin.is_set());
        assert!(set_cookie("t", true).ends_with("; Secure") && !set_cookie("t", false).contains("Secure"));
    }
}
