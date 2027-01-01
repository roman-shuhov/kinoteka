//! Dropbox, read as a folder of films.
//!
//! The owner signs in with an app of their own: a key from Dropbox's page for developers, typed into Settings
//! once. No secret goes with it. The sign-in is the one Dropbox has for programs without a page of their own to
//! come back to: its site shows a code, the owner pastes it here, and the server proves with a value only it has
//! (PKCE) that it is the one that asked. What Dropbox hands back is asked for reading only, whatever the app itself
//! may do: the account's name, the listing, and the files.
//!
//! A file is read from `files/download`, which takes the ranges a player or ffmpeg asks for.

use super::{Begun, Connected, Listed, Opened, Remote, Service, Token};
use crate::config::{Config, VERSION};
use crate::error::{AppError, Result};
use crate::util::{net_reason, now, url_encode};
use base64::Engine;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::Duration;

/// All that is asked of an account: who it is, what it holds, and the files themselves.
const SCOPES: &str = "account_info.read files.metadata.read files.content.read";
/// How many entries a page of a listing is asked to hold at most.
const PAGE: u32 = 2000;
/// The most pages of one listing: two million entries, past which something is wrong.
const MOST_PAGES: usize = 1000;

pub struct Dropbox {
    api: String,
    content: String,
    site: String,
}

impl Dropbox {
    pub fn new(cfg: &Config) -> Dropbox {
        let tidy = |s: &str| s.trim_end_matches('/').to_string();
        Dropbox { api: tidy(&cfg.dropbox_api), content: tidy(&cfg.dropbox_content), site: tidy(&cfg.dropbox_site) }
    }

    fn agent(whole: Option<Duration>) -> ureq::Agent {
        let mut builder = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(15))
            .timeout_read(Duration::from_secs(60))
            .user_agent(&format!("Kinoteka/{VERSION}"));
        if let Some(whole) = whole {
            builder = builder.timeout(whole);
        }
        builder.build()
    }

    /// The agent of the calls that take and give JSON: one for all of them, so that the pages of a listing go over
    /// one connection.
    fn asking() -> &'static ureq::Agent {
        static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
        AGENT.get_or_init(|| Self::agent(Some(Duration::from_secs(120))))
    }

    /// One of Dropbox's calls that take and give JSON.
    fn call(&self, token: &str, what: &str, body: &Value) -> Result<Value> {
        let request = Self::asking()
            .post(&format!("{}/2/{what}", self.api))
            .set("Authorization", &format!("Bearer {token}"))
            .set("Content-Type", "application/json");
        match request.send_string(&body.to_string()) {
            Ok(response) => response
                .into_json::<Value>()
                .map_err(|_| AppError::unavailable("Dropbox answered with something that is not its usual answer")),
            Err(ureq::Error::Status(status, response)) => {
                let wait = response.header("Retry-After").map(str::to_string);
                Err(refused(status, &response.into_string().unwrap_or_default(), wait.as_deref()))
            }
            Err(e) => Err(AppError::unavailable(format!("Dropbox could not be reached ({})", net_reason(&e)))),
        }
    }

    /// Asks the sign-in's address for a token: for a code just pasted, or for the refresh token kept.
    fn grant(&self, form: &[(&str, &str)]) -> Result<Value> {
        match Self::asking().post(&format!("{}/oauth2/token", self.api)).send_form(form) {
            Ok(response) => response
                .into_json::<Value>()
                .map_err(|_| AppError::unavailable("Dropbox answered with something that is not its usual answer")),
            Err(ureq::Error::Status(status, response)) => {
                let said: Value = serde_json::from_str(&response.into_string().unwrap_or_default()).unwrap_or(Value::Null);
                let (error, words) = (said["error"].as_str().unwrap_or(""), said["error_description"].as_str().unwrap_or(""));
                let words = if words.is_empty() { error } else { words };
                Err(match error {
                    // The code was wrong or used already; or what was kept is no longer taken.
                    "invalid_grant" => AppError::Forbidden(format!("Dropbox did not take it ({})", brief(words))),
                    "invalid_client" | "unauthorized_client" => {
                        AppError::bad(format!("Dropbox does not know this app key, or the app may not sign in this way ({})", brief(words)))
                    }
                    _ if status >= 500 => AppError::unavailable(format!("Dropbox is having trouble (status {status})")),
                    _ => AppError::bad(format!(
                        "Dropbox refused the sign-in ({})",
                        brief(if words.is_empty() { "no reason given" } else { words })
                    )),
                })
            }
            Err(e) => Err(AppError::unavailable(format!("Dropbox could not be reached ({})", net_reason(&e)))),
        }
    }

    /// A folder as Dropbox takes it: nothing for the whole account, else "/" before every part.
    fn path_of(folder: &str) -> String {
        if folder.is_empty() {
            String::new()
        } else {
            format!("/{folder}")
        }
    }

    /// Every page of a listing, handed to `each` as it comes. Gives the last cursor.
    fn pages(&self, token: &str, folder: &str, recursive: bool, mut each: impl FnMut(&Value)) -> Result<Option<String>> {
        let mut page = self.call(
            token,
            "files/list_folder",
            &json!({ "path": Self::path_of(folder), "recursive": recursive, "limit": PAGE, "include_non_downloadable_files": false }),
        )?;
        for _ in 0..MOST_PAGES {
            for entry in page["entries"].as_array().map(Vec::as_slice).unwrap_or_default() {
                each(entry);
            }
            let cursor = page["cursor"].as_str().map(str::to_string);
            if page["has_more"].as_bool() != Some(true) {
                return Ok(cursor);
            }
            let cursor = cursor.ok_or_else(|| AppError::unavailable("Dropbox said there is more and did not say where"))?;
            page = self.call(token, "files/list_folder/continue", &json!({ "cursor": cursor }))?;
        }
        Err(AppError::unavailable("Dropbox's listing of this folder does not end"))
    }
}

/// A few words of what the other side said, fit to show: one line, not long.
fn brief(words: &str) -> String {
    let line: String = words.chars().map(|c| if c.is_control() { ' ' } else { c }).take(160).collect();
    line.trim().to_string()
}

/// What a refusal of Dropbox's means here.
fn refused(status: u16, body: &str, wait: Option<&str>) -> AppError {
    let said: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let summary = brief(said["error_summary"].as_str().unwrap_or(""));
    match status {
        // The token lacks a permission (Dropbox says so with 401, as it does for a token grown old): the app had
        // not been given it when the account was connected, and no new token will have it.
        400 | 401 | 403 if summary.contains("missing_scope") || body.contains("required_scope") => {
            AppError::Forbidden("the Dropbox app may not read files: give it files.metadata.read and files.content.read on its Permissions page, and connect again".into())
        }
        401 => AppError::Unauthorized("Dropbox no longer takes the server's token".into()),
        409 if summary.contains("not_found") => AppError::not_found("Dropbox has no such folder or file (it may have been moved or renamed)"),
        409 if summary.starts_with("reset") => AppError::bad("Dropbox has forgotten where this listing ended"),
        409 => AppError::unavailable(format!("Dropbox refused ({})", if summary.is_empty() { "no reason given".into() } else { summary })),
        429 => AppError::TooMany(match wait.and_then(|w| w.trim().parse::<u64>().ok()) {
            Some(seconds) => format!("Dropbox asks the server to wait {seconds} seconds: too much was asked of it at once"),
            None => "Dropbox asks the server to wait: too much was asked of it at once".into(),
        }),
        500.. => AppError::unavailable(format!("Dropbox is having trouble (status {status})")),
        _ => AppError::unavailable(format!("Dropbox refused (status {status}{})", if summary.is_empty() { String::new() } else { format!(", {summary}") })),
    }
}

/// An entry of a listing under a folder of `depth` parts, or nothing for what is not a file or a folder inside it.
fn remote(entry: &Value, depth: usize) -> Option<Remote> {
    let dir = match entry[".tag"].as_str()? {
        "folder" => true,
        "file" => false,
        _ => return None,
    };
    let lower = entry["path_lower"].as_str()?;
    let parts: Vec<&str> = lower.split('/').filter(|p| !p.is_empty()).collect();
    // The folder that was listed is among what a listing of everything under it gives.
    if parts.len() <= depth {
        return None;
    }
    let inside = &parts[depth..];
    Some(Remote {
        parent: inside[..inside.len() - 1].join("/"),
        key: inside.join("/"),
        name: entry["name"].as_str()?.to_string(),
        dir,
        id: entry["id"].as_str().unwrap_or(lower).to_string(),
        size: entry["size"].as_u64().unwrap_or(0),
        mtime: entry["server_modified"].as_str().and_then(crate::util::parse_datetime).unwrap_or(0),
    })
}

impl Service for Dropbox {
    fn begin(&self, app_key: &str) -> Result<Begun> {
        let verifier = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(crate::util::random_bytes::<48>()?);
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let url = format!(
            "{}/oauth2/authorize?client_id={}&response_type=code&token_access_type=offline&code_challenge={challenge}\
             &code_challenge_method=S256&scope={}",
            self.site,
            url_encode(app_key),
            url_encode(SCOPES),
        );
        Ok(Begun { url, kept: json!({ "verifier": verifier }) })
    }

    fn finish(&self, app_key: &str, kept: &Value, code: &str) -> Result<Connected> {
        let verifier = kept["verifier"].as_str().unwrap_or_default();
        let said = self
            .grant(&[("grant_type", "authorization_code"), ("code", code), ("client_id", app_key), ("code_verifier", verifier)])
            .map_err(|e| match e {
                AppError::Forbidden(m) => {
                    AppError::bad(format!("{m}: a code is good once, and for a few minutes; open Dropbox again for a new one"))
                }
                other => other,
            })?;
        let refresh = said["refresh_token"].as_str().filter(|t| !t.is_empty());
        let access = said["access_token"].as_str().filter(|t| !t.is_empty());
        let (Some(refresh), Some(access)) = (refresh, access) else {
            return Err(AppError::unavailable("Dropbox signed the app in without what reading later takes: begin again"));
        };
        // Whose account it is: for the owner's page, and to know the same account again.
        let who = self.call(access, "users/get_current_account", &Value::Null).unwrap_or(Value::Null);
        let account = who["email"].as_str().or(said["account_id"].as_str()).map(str::to_string);
        let name = who["name"]["display_name"].as_str().or(who["email"].as_str()).unwrap_or("Dropbox").to_string();
        Ok(Connected { auth: json!({ "refresh": refresh }), account, name })
    }

    fn token(&self, auth: &Value) -> Result<Token> {
        let (Some(refresh), Some(app_key)) = (auth["refresh"].as_str(), auth["app_key"].as_str()) else {
            return Err(AppError::Forbidden("what reading this Dropbox takes was lost: connect it again in Settings".into()));
        };
        let said =
            self.grant(&[("grant_type", "refresh_token"), ("refresh_token", refresh), ("client_id", app_key)]).map_err(|e| match e {
                AppError::Forbidden(_) | AppError::BadRequest(_) => AppError::Forbidden(
                    "Dropbox no longer lets the server in (its access was taken back, or the app removed): connect it again in Settings"
                        .into(),
                ),
                other => other,
            })?;
        let access =
            said["access_token"].as_str().filter(|t| !t.is_empty()).ok_or_else(|| AppError::unavailable("Dropbox gave no token"))?;
        Ok(Token { access: access.to_string(), until: now() + said["expires_in"].as_i64().unwrap_or(3600).clamp(60, 86400) })
    }

    fn list(&self, token: &str, folder: &str) -> Result<Listed> {
        let depth = folder.split('/').filter(|p| !p.is_empty()).count();
        let mut entries = Vec::new();
        let cursor = self.pages(token, folder, true, |entry| {
            if let Some(found) = remote(entry, depth) {
                entries.push(found);
            }
        })?;
        Ok(Listed { entries, cursor })
    }

    fn changed(&self, token: &str, cursor: &str) -> Result<bool> {
        let mut cursor = cursor.to_string();
        // A page may come empty with more behind it.
        for _ in 0..20 {
            let page = match self.call(token, "files/list_folder/continue", &json!({ "cursor": cursor })) {
                Ok(page) => page,
                // A listing too old to go on from is listed anew.
                Err(AppError::BadRequest(_)) => return Ok(true),
                Err(e) => return Err(e),
            };
            if page["entries"].as_array().is_some_and(|e| !e.is_empty()) {
                return Ok(true);
            }
            match (page["has_more"].as_bool(), page["cursor"].as_str()) {
                (Some(true), Some(next)) => cursor = next.to_string(),
                _ => return Ok(false),
            }
        }
        Ok(true)
    }

    fn folders(&self, token: &str, folder: &str) -> Result<Vec<String>> {
        let mut names = Vec::new();
        self.pages(token, folder, false, |entry| {
            if entry[".tag"].as_str() == Some("folder") {
                if let Some(name) = entry["name"].as_str() {
                    names.push(name.to_string());
                }
            }
        })?;
        Ok(names)
    }

    fn open(&self, token: &str, id: &str, range: Option<&str>) -> Result<Opened> {
        // Only a pause in what comes ends a read: a film takes as long as it takes.
        let mut request = Self::agent(None)
            .get(&format!("{}/2/files/download", self.content))
            .set("Authorization", &format!("Bearer {token}"))
            .set("Dropbox-API-Arg", &header_json(&json!({ "path": id })));
        if let Some(range) = range {
            request = request.set("Range", range);
        }
        let response = match request.call() {
            Ok(response) => response,
            Err(ureq::Error::Status(416, response)) => response,
            Err(ureq::Error::Status(status, response)) => {
                let wait = response.header("Retry-After").map(str::to_string);
                return Err(refused(status, &response.into_string().unwrap_or_default(), wait.as_deref()));
            }
            Err(e) => return Err(AppError::unavailable(format!("Dropbox could not be reached ({})", net_reason(&e)))),
        };
        Ok(Opened {
            status: response.status(),
            length: response.header("Content-Length").and_then(|n| n.trim().parse().ok()),
            range: response.header("Content-Range").map(str::to_string),
            reader: response.into_reader(),
        })
    }
}

/// JSON as Dropbox takes it in a header: every letter outside ASCII written as `\uXXXX`.
fn header_json(value: &Value) -> String {
    let mut out = String::new();
    for c in value.to_string().chars() {
        if c.is_ascii() && c != '\x7f' {
            out.push(c);
        } else {
            let mut units = [0u16; 2];
            for unit in c.encode_utf16(&mut units) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_of_a_listing_hang_under_the_folder_listed() {
        let file = json!({ ".tag": "file", "name": "Solaris.mkv", "path_lower": "/films/old/solaris (1972)/solaris.mkv",
            "path_display": "/Films/old/Solaris (1972)/Solaris.mkv", "id": "id:abc", "size": 4096, "server_modified": "2024-05-17T14:03:22Z" });
        let found = remote(&file, 2).unwrap();
        assert_eq!(
            (found.parent.as_str(), found.key.as_str(), found.name.as_str()),
            ("solaris (1972)", "solaris (1972)/solaris.mkv", "Solaris.mkv")
        );
        assert_eq!((found.dir, found.id.as_str(), found.size, found.mtime), (false, "id:abc", 4096, 1715954602));
        // Of the whole account, and right under the folder listed.
        assert_eq!(remote(&file, 0).unwrap().parent, "films/old/solaris (1972)");
        assert_eq!(remote(&file, 3).unwrap().parent, "");
        let folder = json!({ ".tag": "folder", "name": "Old", "path_lower": "/films/old", "id": "id:dir" });
        assert!(remote(&folder, 1).unwrap().dir);
        // The folder itself, what was deleted, and what has no place are not entries.
        assert_eq!(remote(&folder, 2), None);
        assert_eq!(remote(&json!({ ".tag": "deleted", "name": "x", "path_lower": "/films/old/x" }), 2), None);
        assert_eq!(remote(&json!({ ".tag": "file", "name": "x" }), 0), None);
    }

    #[test]
    fn what_dropbox_refuses_is_said_in_words() {
        assert!(matches!(refused(401, r#"{"error_summary": "expired_access_token/.."}"#, None), AppError::Unauthorized(_)));
        assert!(matches!(refused(409, r#"{"error_summary": "path/not_found/..."}"#, None), AppError::NotFound(_)));
        assert!(matches!(refused(409, r#"{"error_summary": "reset/.."}"#, None), AppError::BadRequest(_)));
        assert!(refused(429, "", Some("12")).message().contains("12 seconds"));
        assert!(matches!(refused(503, "<html>", None), AppError::Unavailable(_)));
        // A permission the app lacks comes as a token refused: it is not mistaken for one grown old, which would
        // be asked for again to no end.
        let lacking = refused(
            401,
            r#"{"error_summary": "missing_scope/..", "error": {".tag": "missing_scope", "required_scope": "files.content.read"}}"#,
            None,
        );
        assert!(matches!(lacking, AppError::Forbidden(_)) && lacking.message().contains("files.content.read"));
        assert!(refused(400, r#"{"error_summary": "missing_scope/.."}"#, None).message().contains("files.content.read"));
    }

    #[test]
    fn the_sign_in_is_asked_for_reading_only() {
        let cfg_site =
            Dropbox { api: "https://api.example".into(), content: "https://content.example".into(), site: "https://www.example".into() };
        let begun = cfg_site.begin("abc123").unwrap();
        assert!(begun.url.starts_with(
            "https://www.example/oauth2/authorize?client_id=abc123&response_type=code&token_access_type=offline&code_challenge="
        ));
        assert!(begun.url.ends_with("&code_challenge_method=S256&scope=account_info.read%20files.metadata.read%20files.content.read"));
        // The page is sent what only proves the value kept here: the value itself stays.
        let verifier = begun.kept["verifier"].as_str().unwrap();
        assert!(verifier.len() >= 43 && !begun.url.contains(verifier));
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        assert!(begun.url.contains(&format!("code_challenge={challenge}&")));
    }

    #[test]
    fn json_in_a_header_is_plain_ascii() {
        assert_eq!(header_json(&json!({ "path": "/Фильмы/a.mkv" })), r#"{"path":"/\u0424\u0438\u043b\u044c\u043c\u044b/a.mkv"}"#);
        assert_eq!(header_json(&json!({ "path": "id:abc" })), r#"{"path":"id:abc"}"#);
        assert_eq!(header_json(&json!({ "path": "/😀" })), r#"{"path":"/\ud83d\ude00"}"#);
    }
}
