//! A provider's library of films and series, to watch when one likes: Edem's VPortal, or any portal that speaks
//! its language. It comes as one line from the provider's own pages,
//!
//! ```text
//! portal::[key:<the subscription's key>]http://<the portal>/api/v1/
//! ```
//!
//! The portal is asked in JSON, always by POST, with the key in the body. Asked nothing in particular it answers
//! with its sections and its filters (genres, years) and says whether it can search. Every folder, film and series
//! it lists comes with the request that opens it, which is sent back as it came: a folder opens to a page of films
//! (and the request for the next page), a film to where it is streamed from (sometimes in several qualities), a
//! series to its seasons and episodes. That is all that is written down about it, in the two open-source players
//! that speak it (EdemPlayer and OTT-Play), and what is here follows them.
//!
//! Nothing of it reaches a client as it came. The key stays on the server, and so do the requests and addresses:
//! a client is given numbers for them (`portal_refs`). Pictures are fetched here, made smaller and kept. A film
//! is played through the server (`relay`).

pub mod matches;
pub mod relay;
pub mod save;

use crate::api::App;
use crate::db::Db;
use crate::error::{AppError, Result};
use crate::util::{now, sha256_hex};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Where the line is kept. It holds the key, so it is not one of the settings a client may read.
pub const LINK: &str = "portal.link";
/// The way of asking the portal that it answered (`BODIES`), once one has.
const BODY: &str = "portal.body";
/// Whether what the portal marks as for adults is listed (`on`), or left out (`off`, as it starts).
pub const ADULT: &str = "portal.adult";
/// How many things one page of a list asks for.
const PAGE: i64 = 100;
/// The most an answer of the portal may be.
const ANSWER_BYTES: u64 = 16 * 1024 * 1024;
/// The most a picture may be, and how wide it is kept.
const PICTURE_BYTES: u64 = 8 * 1024 * 1024;
const PICTURE_WIDTH: u32 = 480;
/// A picture that could not be had is asked for again after this long.
const NO_PICTURE_FOR: i64 = 6 * 3600;
/// How long a page of a list is kept before the portal is asked again.
const KEEP_ANSWERS: i64 = 20 * 60;
const MOST_ANSWERS: usize = 400;
/// What the portal listed and nobody has seen for this long is forgotten (unless it was watched).
const FORGET_AFTER: i64 = 180 * 86_400;
/// The most room the kept pictures may take.
const PICTURES_MOST: u64 = 400 * 1024 * 1024;

/// What the server holds of the portal while it runs.
pub struct Portal {
    /// Answers of the portal by what was asked, and when.
    answers: Mutex<HashMap<String, (i64, Value)>>,
    picture_slots: tokio::sync::Semaphore,
    no_picture: Mutex<HashMap<i64, i64>>,
    pub relays: relay::Relays,
    /// Films being saved into a library of films, one at a time.
    pub saver: save::Saver,
}

impl Default for Portal {
    fn default() -> Self {
        Portal {
            answers: Mutex::default(),
            picture_slots: tokio::sync::Semaphore::new(6),
            no_picture: Mutex::default(),
            relays: relay::Relays::default(),
            saver: save::Saver::default(),
        }
    }
}

impl Portal {
    /// Forgets what the portal said: another portal, or another key, says other things.
    fn forget(&self) {
        self.answers.lock().unwrap().clear();
        self.no_picture.lock().unwrap().clear();
    }
}

/// The portal reaches out of the house for everything it does: an offline server has none.
pub fn check_online(cfg: &crate::config::Config) -> Result<()> {
    if cfg.offline {
        return Err(AppError::Forbidden("the server runs in offline mode, so no film is fetched from the internet".into()));
    }
    Ok(())
}

// ───────────────────────────── the line ─────────────────────────────

/// The portal's address and the key that opens it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub key: String,
    pub url: String,
}

fn strip_prefix_ignoring_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then(|| &text[prefix.len()..])
}

/// Reads `portal::[key:…]http://…`, the brackets also as `%5b` and `%5d`, as the line is pasted from a provider's
/// pages. The key is whatever stands in the brackets, untouched; the address has to be a web address, with no
/// name and password in it and nothing after a `#`.
pub fn parse_link(text: &str) -> Option<Link> {
    let line = text.trim();
    let rest = strip_prefix_ignoring_case(line, "portal::")?;
    let rest = rest.strip_prefix('[').or_else(|| strip_prefix_ignoring_case(rest, "%5b"))?;
    let rest = strip_prefix_ignoring_case(rest, "key:")?;
    let close = rest.find(']').into_iter().chain(rest.to_ascii_lowercase().find("%5d")).min()?;
    let key = rest[..close].trim();
    let after = if rest[close..].starts_with(']') { &rest[close + 1..] } else { &rest[close + 3..] };
    let url = after.trim();
    let bad = |c: char| c.is_whitespace() || c.is_control() || matches!(c, '[' | ']' | '<' | '>' | '"' | '\\');
    if key.is_empty() || key.chars().count() > 1024 || key.chars().any(bad) {
        return None;
    }
    if url.len() > 2048 || url.chars().any(|c| c.is_whitespace() || c.is_control()) || url.contains('#') {
        return None;
    }
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return None;
    }
    let authority = url.split_once("://")?.1.split(['/', '?']).next().unwrap_or("");
    if authority.contains('@') || crate::live::host_of(url).is_none() {
        return None;
    }
    Some(Link { key: key.to_string(), url: url.to_string() })
}

/// Whether films and series the portal marks as for adults are listed: not unless the owner says so.
pub fn adult_shown(db: &Db) -> bool {
    db.setting_or(ADULT, "off") == "on"
}

/// The line the owner gave, if it is one.
pub fn link(db: &Db) -> Option<Link> {
    db.setting(LINK).and_then(|line| parse_link(&line))
}

pub fn host(link: &Link) -> String {
    crate::live::host_of(&link.url).map(|(host, _)| host).unwrap_or_default()
}

/// Keeps the line, and forgets what was said under another.
pub fn set_link(app: &App, line: &str) -> Result<Value> {
    let link = parse_link(line)
        .ok_or_else(|| AppError::bad("this is not a link to a provider's library: it looks like portal::[key:…]http://…/api/v1/"))?;
    let before = self::link(&app.db);
    if before.as_ref() != Some(&link) {
        app.db.set_setting(LINK, &format!("portal::[key:{}]{}", link.key, link.url))?;
        // Another key for the same portal is asked the way it answered before; another portal, every way again.
        if before.is_none_or(|b| b.url != link.url) {
            app.db.set_setting(BODY, "")?;
        }
        app.portal.forget();
    }
    tracing::info!("portal: the library at {} was set", host(&link));
    Ok(json!({ "ok": true, "host": host(&link) }))
}

pub fn remove_link(app: &App) -> Result<()> {
    app.db.set_setting(LINK, "")?;
    app.db.set_setting(BODY, "")?;
    app.portal.forget();
    Ok(())
}

/// What may be said of an answer or a failure: without the key, and without the addresses it names (they can hold
/// the key too, or a ticket for one film).
pub fn clean(text: &str, key: &str) -> String {
    let mut text = text.to_string();
    if !key.is_empty() {
        text = text.replace(key, "***");
        let escaped: String = key
            .bytes()
            .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
            .collect();
        if escaped != key {
            text = text.replace(&escaped, "***");
        }
    }
    crate::live::addresses_as(&text, "an address")
}

// ───────────────────────────── asking the portal ─────────────────────────────

/// The ways the portal is asked, in the order they are tried until it answers: JSON with the key, a device's
/// address and the program's name (as the players that speak it send); JSON with the key alone; and a form.
/// The key also goes as `X-Api-Key`. The one it answered is remembered.
const BODIES: [&str; 3] = ["json", "json, key alone", "form"];

/// Why the portal did not answer as asked.
#[derive(Debug)]
enum Fail {
    /// It could not be reached at all: another way of asking will not help.
    Net(String),
    Status(u16),
    NotJson(String),
    Said(String),
}

impl Fail {
    fn told(&self) -> String {
        match self {
            Fail::Net(why) => format!("the library could not be reached ({why})"),
            Fail::Status(401 | 403) => "the library refused the key: it may have expired, or be another subscription's".into(),
            Fail::Status(code) => format!("the library answered with status {code}"),
            Fail::NotJson(start) => format!("the library answered with something that is not JSON: {start}"),
            Fail::Said(said) => format!("the library says: {said}"),
        }
    }
}

fn agent(whole: Duration) -> ureq::Agent {
    ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(15)).timeout(whole).redirects(0).build()
}

/// The body of one way of asking.
fn body_for(way: &str, link: &Link, params: &Map<String, Value>) -> (Map<String, Value>, bool) {
    let mut body = params.clone();
    body.insert("key".into(), json!(link.key));
    if way != "json, key alone" {
        body.insert("mac".into(), json!("000000000000"));
        body.insert("app".into(), json!("kinoteka"));
    }
    (body, way == "form")
}

fn form_of(body: &Map<String, Value>) -> String {
    let enc = |text: &str| -> String {
        text.bytes()
            .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
            .collect()
    };
    body.iter()
        .map(|(k, v)| {
            let value = match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            format!("{}={}", enc(k), enc(&value))
        })
        .collect::<Vec<_>>()
        .join("&")
}

fn post_once(link: &Link, way: &str, params: &Map<String, Value>, whole: Duration) -> std::result::Result<Value, Fail> {
    let (body, form) = body_for(way, link, params);
    let request = agent(whole)
        .post(&link.url)
        .set("User-Agent", &format!("Kinoteka/{VERSION}"))
        .set("Accept", "application/json")
        .set("X-Api-Key", &link.key);
    let sent = if form {
        request.set("Content-Type", "application/x-www-form-urlencoded").send_string(&form_of(&body))
    } else {
        request.set("Content-Type", "application/json").send_string(&Value::Object(body).to_string())
    };
    let (status, response) = match sent {
        Ok(response) => (response.status(), response),
        Err(ureq::Error::Status(code, response)) => (code, response),
        Err(e) => return Err(Fail::Net(crate::util::net_reason(&e))),
    };
    let mut bytes = Vec::new();
    use std::io::Read;
    if response.into_reader().take(ANSWER_BYTES + 1).read_to_end(&mut bytes).is_err() {
        return Err(Fail::Net("the answer broke off".into()));
    }
    let text = String::from_utf8_lossy(&bytes);
    let found = loose_json(&text);
    // A portal says what is wrong in JSON, whatever the status it sends with it.
    if let Some(said) = found.as_ref().filter(|v| v["type"] == "error") {
        let why = said["description"].as_str().or(said["message"].as_str()).unwrap_or("an error, without saying which");
        return Err(Fail::Said(why.chars().take(300).collect()));
    }
    if status >= 300 {
        return Err(Fail::Status(status));
    }
    match found {
        Some(v) if v.is_object() => Ok(v),
        _ => Err(Fail::NotJson(text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect())),
    }
}

/// Asks the portal: the way it answered last time, else each way in turn. Says why not in words that hold neither
/// the key nor an address.
fn ask(app: &App, params: &Map<String, Value>) -> Result<Value> {
    check_online(&app.cfg)?;
    let link = link(&app.db).ok_or_else(|| AppError::not_found("no provider's library has been set up"))?;
    let known = app.db.setting(BODY).and_then(|w| BODIES.iter().copied().find(|b| *b == w));
    // The way that worked before first; the others only if it is not understood any more.
    let ways: Vec<&str> = known.into_iter().chain(BODIES.iter().copied().filter(|w| Some(*w) != known)).collect();
    let mut first: Option<Fail> = None;
    for (n, way) in ways.into_iter().enumerate() {
        match post_once(&link, way, params, Duration::from_secs(30)) {
            Ok(answer) => {
                if known != Some(way) {
                    let _ = app.db.set_setting(BODY, way);
                }
                return Ok(answer);
            }
            Err(Fail::Net(why)) => return Err(AppError::unavailable(clean(&Fail::Net(why).told(), &link.key))),
            // Said in JSON to the way it understands: that is its answer.
            Err(said @ Fail::Said(_)) if n == 0 && known.is_some() => return Err(AppError::unavailable(clean(&said.told(), &link.key))),
            Err(fail) => {
                first.get_or_insert(fail);
            }
        }
    }
    let why = first.map(|f| f.told()).unwrap_or_else(|| "the library did not answer".into());
    Err(AppError::unavailable(clean(&why, &link.key)))
}

/// The same, kept for a while: lists of films change rarely, and a phone scrolling back asks again.
fn ask_kept(app: &App, params: &Map<String, Value>) -> Result<Value> {
    let key = Value::Object(params.clone()).to_string();
    let at = now();
    if let Some((when, answer)) = app.portal.answers.lock().unwrap().get(&key) {
        if at - when < KEEP_ANSWERS {
            return Ok(answer.clone());
        }
    }
    let answer = ask(app, params)?;
    let mut kept = app.portal.answers.lock().unwrap();
    if kept.len() >= MOST_ANSWERS {
        kept.retain(|_, (when, _)| at - *when < KEEP_ANSWERS);
        if kept.len() >= MOST_ANSWERS {
            kept.clear();
        }
    }
    kept.insert(key, (at, answer.clone()));
    Ok(answer)
}

/// JSON as portals write it: with a byte-order mark, control characters, spaces JSON does not allow, commas where
/// nothing stands between them, or something before and after the object. Each is tried away in turn.
pub fn loose_json(text: &str) -> Option<Value> {
    if let Ok(v) = serde_json::from_str::<Value>(text) {
        return Some(v);
    }
    let mut cleaned: String = text
        .trim_start_matches('\u{feff}')
        .chars()
        .filter(|c| !matches!(*c as u32, 0..=8 | 0x0b | 0x0c | 0x0e..=0x1f))
        .collect::<String>()
        .trim()
        .to_string();
    if let Ok(v) = serde_json::from_str::<Value>(&cleaned) {
        return Some(v);
    }
    cleaned = cleaned
        .chars()
        .map(|c| match c {
            '\t'
            | '\r'
            | '\n'
            | '\u{a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200f}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{2060}'
            | '\u{3000}'
            | '\u{feff}' => ' ',
            c => c,
        })
        .collect();
    if let Ok(v) = serde_json::from_str::<Value>(&cleaned) {
        return Some(v);
    }
    cleaned = without_stray_commas(&cleaned);
    if let Ok(v) = serde_json::from_str::<Value>(&cleaned) {
        return Some(v);
    }
    let (start, end) = (cleaned.find('{')?, cleaned.rfind('}')?);
    if end > start {
        if let Ok(v) = serde_json::from_str::<Value>(&cleaned[start..=end]) {
            return Some(v);
        }
    }
    // Several objects one after the other: the first whole one.
    let (mut depth, mut in_text, mut escaped) = (0usize, false, false);
    for (i, c) in cleaned[start..].char_indices() {
        if in_text {
            match (escaped, c) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => in_text = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => in_text = true,
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return serde_json::from_str::<Value>(&cleaned[start..=start + i]).ok();
                }
            }
            _ => {}
        }
    }
    None
}

/// Takes out commas with nothing before them (`[,{…}]`, `{…},,{…}`) and those before a closing bracket.
fn without_stray_commas(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let (mut in_text, mut escaped, mut last) = (false, false, ' ');
    for c in text.chars() {
        if in_text {
            out.push(c);
            match (escaped, c) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => {
                    in_text = false;
                    last = '"';
                }
                _ => {}
            }
            continue;
        }
        if c == '"' {
            in_text = true;
            out.push(c);
            continue;
        }
        if c.is_whitespace() {
            out.push(c);
            continue;
        }
        if c == ',' && matches!(last, '[' | ',' | '{') {
            continue;
        }
        if matches!(c, ']' | '}') && last == ',' {
            let trimmed = out.trim_end().len();
            if out[..trimmed].ends_with(',') {
                out.truncate(trimmed - 1);
            }
        }
        out.push(c);
        last = c;
    }
    out
}

// ───────────────────────────── what a client is given ─────────────────────────────

/// A number for a request or an address: the same one every time the same thing is listed.
fn refer(c: &Connection, body: &Value, at: i64) -> rusqlite::Result<i64> {
    let text = body.to_string();
    let hash = sha256_hex(text.as_bytes())[..32].to_string();
    c.query_row(
        "INSERT INTO portal_refs(hash, body, seen_at) VALUES(?1, ?2, ?3)
         ON CONFLICT(hash) DO UPDATE SET seen_at=excluded.seen_at RETURNING id",
        params![hash, text, at],
        |r| r.get(0),
    )
}

/// What a number stands for.
fn body_of(c: &Connection, id: i64) -> Result<Value> {
    let text: String = c
        .query_row("SELECT body FROM portal_refs WHERE id=?1", [id], |r| r.get(0))
        .optional()?
        .ok_or_else(|| AppError::not_found("the library no longer has this (or it was never listed here)"))?;
    Ok(serde_json::from_str(&text)?)
}

/// Text the portal wrote, as text: without its markup, its entities read, its spaces tidied, at most `most` long.
fn plain(v: &Value, most: usize) -> Option<String> {
    let raw = match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    let mut text = String::with_capacity(raw.len());
    let mut in_tag = false;
    for c in raw.replace("<br>", "\n").replace("<br/>", "\n").replace("<br />", "\n").chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            c if !in_tag => text.push(c),
            _ => {}
        }
    }
    let text = text
        .replace("&nbsp;", " ")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&laquo;", "«")
        .replace("&raquo;", "»")
        .replace("&mdash;", "—")
        .replace("&ndash;", "–")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    let lines: Vec<String> = text.lines().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|l| !l.is_empty()).collect();
    let text = lines.join("\n");
    (!text.is_empty()).then(|| text.chars().take(most).collect())
}

/// A number, as a number or as the digits a text starts with ("16+", "2021 г.").
fn number(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f.round() as i64)),
        Value::String(s) => {
            let digits: String = s.trim().chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse().ok()
        }
        _ => None,
    }
}

/// A web address the portal gave, if it is one.
fn web(v: &Value) -> Option<String> {
    let url = v.as_str()?.trim();
    let lower = url.to_ascii_lowercase();
    ((lower.starts_with("http://") || lower.starts_with("https://"))
        && url.len() < 4096
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
        && crate::live::host_of(url).is_some())
    .then(|| url.to_string())
}

/// The request an item carries, without what the server puts in itself.
fn request_of(item: &Value) -> Option<Map<String, Value>> {
    let mut request = item["request"].as_object()?.clone();
    for own in ["key", "app", "mac"] {
        request.remove(own);
    }
    (!request.is_empty() && Value::Object(request.clone()).to_string().len() <= 4096).then_some(request)
}

/// What a request opens to, as EdemPlayer asks it: a section or a season lists its films (`flicks`), a film or a
/// series is opened (`flick`). A request that says what it is, or is a filter, is sent as it came.
fn with_command(mut request: Map<String, Value>, list: bool) -> Map<String, Value> {
    if !request.contains_key("cmd") && request.contains_key("fid") && !request.contains_key("filter") {
        request.insert("cmd".into(), json!(if list { "flicks" } else { "flick" }));
    }
    request
}

fn picture(c: &Connection, v: &Value, at: i64) -> rusqlite::Result<Option<i64>> {
    match web(v) {
        Some(url) => refer(c, &json!({ "i": url }), at).map(Some),
        None => Ok(None),
    }
}

fn picture_url(id: Option<i64>) -> Value {
    id.map(|id| json!(format!("/api/v1/portal/picture/{id}"))).unwrap_or(Value::Null)
}

/// What a list is a part of: the series its episodes belong to, and the season they were listed under.
#[derive(Debug, Clone, Copy, Default)]
pub struct Within {
    pub series: Option<i64>,
    pub season: Option<i64>,
}

/// One thing the portal listed, as a client is told of it, and kept: `None` for what is not a folder, a film or a
/// series, or cannot be opened.
fn told_item(c: &Connection, item: &Value, within: Within, at: i64) -> rusqlite::Result<Option<Value>> {
    let kind = match item["type"].as_str().unwrap_or("") {
        "category" | "videoportal" => "folder",
        "multistream" => "series",
        "stream" => "film",
        _ => return Ok(None),
    };
    let request = request_of(item);
    let url = if kind == "film" { web(&item["url"]) } else { None };
    if request.is_none() && url.is_none() {
        return Ok(None);
    }
    let mut body = Map::new();
    if let Some(request) = request {
        body.insert("r".into(), Value::Object(request));
    }
    if let Some(url) = url {
        body.insert("u".into(), json!(url));
    }
    let id = refer(c, &Value::Object(body), at)?;
    let title = plain(&item["title"], 300).unwrap_or_else(|| "—".into());
    let (year, duration, age) = (number(&item["year"]), number(&item["duration"]), number(&item["agelimit"]));
    let description = plain(&item["description"], 3000);
    let adult = item["adult"].as_bool().unwrap_or(false) || number(&item["adult"]).unwrap_or(0) > 0;
    let (poster, wide) = (picture(c, &item["img"], at)?, picture(c, &item["imglr"], at)?);
    c.execute(
        "INSERT INTO portal_items(ref, kind, title, year, description, duration, age, adult, poster, wide, series, season, seen_at)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
         ON CONFLICT(ref) DO UPDATE SET kind=excluded.kind, title=excluded.title, year=COALESCE(excluded.year, year),
           description=COALESCE(excluded.description, description), duration=COALESCE(excluded.duration, duration),
           age=COALESCE(excluded.age, age), adult=excluded.adult, poster=COALESCE(excluded.poster, poster),
           wide=COALESCE(excluded.wide, wide), series=COALESCE(excluded.series, series), season=COALESCE(excluded.season, season),
           seen_at=excluded.seen_at",
        params![id, kind, title, year, description, duration, age, adult, poster, wide, within.series, within.season, at],
    )?;
    let place: Option<(f64, f64)> =
        c.query_row("SELECT position, duration FROM portal_progress WHERE ref=?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    Ok(Some(json!({
        "id": id,
        "kind": kind,
        "title": title,
        "year": year,
        "description": description,
        "duration": duration,
        "age": age,
        "adult": adult,
        // The picture the portal calls large first, which is what EdemPlayer puts on its tiles.
        "picture": picture_url(wide.or(poster)),
        "poster": picture_url(poster.or(wide)),
        "position": place.map(|(p, _)| p),
        "watched": place.is_some_and(|(p, d)| finished(p, d)),
    })))
}

/// Seen to its end, or nearly: what is left is the credits.
fn finished(position: f64, duration: f64) -> bool {
    duration > 0.0 && (duration - position < 90.0 || position / duration > 0.97)
}

/// The things of an answer, and the request for its next page where it has one.
fn told_items(c: &mut Connection, asked: &Map<String, Value>, answer: &Value, within: Within) -> Result<(Vec<Value>, Option<i64>)> {
    let at = now();
    let tx = c.transaction()?;
    let mut out = Vec::new();
    let mut next = None;
    let empty = Vec::new();
    let items = answer["items"].as_array().unwrap_or(&empty);
    for item in items {
        if item["type"] == "next" {
            next = Some(item);
            continue;
        }
        if let Some(told) = told_item(&tx, item, within, at)? {
            out.push(told);
        }
    }
    // The next page: what was asked, with what the portal's "next" says (an offset, as a rule). One that says no
    // offset is the one after these.
    let next = match next {
        Some(item) => {
            let mut page = asked.clone();
            let given = item["request"].as_object().cloned().unwrap_or_default();
            for (k, v) in given.iter().filter(|(k, _)| !matches!(k.as_str(), "key" | "app" | "mac")) {
                page.insert(k.clone(), v.clone());
            }
            let before = asked.get("offset").and_then(number).unwrap_or(0);
            if !given.contains_key("offset") {
                let listed = items.iter().filter(|i| i["type"] != "next").count() as i64;
                page.insert("offset".into(), json!(before + listed));
            }
            // It moves on by its offset, or by asking for something else (a page number, a cursor).
            let moves = page.get("offset").and_then(number).unwrap_or(0) > before
                || given.iter().any(|(k, v)| k != "offset" && asked.get(k) != Some(v));
            if moves && !out.is_empty() {
                Some(refer(&tx, &json!({ "r": page }), at)?)
            } else {
                None
            }
        }
        None => None,
    };
    tx.commit()?;
    Ok((out, next))
}

/// `GET /portal/root`: the portal's first page: its sections, its filters with their choices, and whether it
/// searches.
pub fn root(app: &App) -> Result<Value> {
    let mut asked = Map::new();
    asked.insert("limit".into(), json!(PAGE));
    let answer = ask_kept(app, &asked)?;
    let mut c = app.db.get()?;
    let at = now();
    let tx = c.transaction()?;
    let mut sections = Vec::new();
    let empty = Vec::new();
    for item in answer["items"].as_array().unwrap_or(&empty) {
        // What EdemPlayer leaves out of the first page: a section's own shelves (`vc`), and what is not a section.
        if item["request"]["vc"] != Value::Null || !matches!(item["type"].as_str(), Some("category" | "videoportal") | None) {
            continue;
        }
        let Some(request) = request_of(item) else { continue };
        let id = refer(&tx, &json!({ "r": request }), at)?;
        sections.push(json!({
            "id": id,
            "title": plain(&item["title"], 120).unwrap_or_else(|| "—".into()),
            "picture": picture_url(picture(&tx, &item["imglr"], at)?.or(picture(&tx, &item["img"], at)?)),
        }));
    }
    let mut filters = Vec::new();
    for filter in answer["controls"]["filters"].as_array().unwrap_or(&empty) {
        let mut choices = Vec::new();
        for choice in filter["items"].as_array().unwrap_or(&empty) {
            let Some(request) = request_of(choice) else { continue };
            let id = refer(&tx, &json!({ "r": request }), at)?;
            choices.push(json!({ "id": id, "title": plain(&choice["title"], 80).unwrap_or_else(|| "—".into()) }));
        }
        if choices.is_empty() {
            continue;
        }
        // What the filter is by: the request's own word for it (`genre`, `years`), besides the flag that says it is one.
        let by = filter["items"][0]["request"].as_object().and_then(|r| r.keys().find(|k| *k != "filter").cloned()).unwrap_or_default();
        filters.push(json!({ "title": plain(&filter["title"], 80).unwrap_or_else(|| by.clone()), "by": by, "choices": choices }));
    }
    tx.commit()?;
    Ok(json!({
        "title": plain(&answer["title"], 120),
        "sections": sections,
        "filters": filters,
        // Searching is there unless the portal says it is not, as EdemPlayer reads it.
        "search": answer["controls"]["search"] != json!(false),
    }))
}

/// `GET /portal/list`: a page of what a section, a filter's choice, a folder or a season holds.
pub fn list(app: &App, id: i64, within: Within) -> Result<Value> {
    let body = body_of(&*app.db.get()?, id)?;
    let request = body["r"].as_object().cloned().ok_or_else(|| AppError::bad("this is a film: it is played, not listed"))?;
    let mut asked = with_command(request, true);
    asked.entry("limit").or_insert(json!(PAGE));
    let answer = ask_kept(app, &asked)?;
    let (items, next) = told_items(&mut *app.db.get()?, &asked, &answer, within)?;
    Ok(json!({ "title": plain(&answer["title"], 200), "items": items, "next": next, "count": number(&answer["count"]) }))
}

/// `GET /portal/search?q=`: films and series whose names the portal finds for some words.
pub fn search(app: &App, words: &str) -> Result<Value> {
    let words: String = words.trim().chars().take(100).collect();
    if words.is_empty() {
        return Ok(json!({ "items": [] }));
    }
    let mut asked = Map::new();
    asked.insert("cmd".into(), json!("search"));
    asked.insert("query".into(), json!(words));
    asked.insert("limit".into(), json!(PAGE));
    asked.insert("offset".into(), json!(0));
    let answer = ask_kept(app, &asked)?;
    let (items, _) = told_items(&mut *app.db.get()?, &asked, &answer, Within::default())?;
    let items: Vec<Value> = items.into_iter().filter(|i| i["kind"] != "folder").collect();
    Ok(json!({ "items": items }))
}

/// The names of a film's qualities, the one to play by itself first ("auto"), then from the largest picture.
fn variant_names(card: &Value) -> Vec<String> {
    let mut names: Vec<String> = card["variants"]
        .as_object()
        .map(|v| v.iter().filter(|(_, url)| web(url).is_some()).map(|(k, _)| k.clone()).collect())
        .unwrap_or_default();
    let size = |name: &str| -> i64 {
        let digits: String = name.chars().filter(|c| c.is_ascii_digit()).collect();
        let n = digits.parse::<i64>().unwrap_or(0);
        let lower = name.to_lowercase();
        if lower.contains("auto") || lower.contains("default") {
            i64::MAX
        } else if lower.contains("4k") || lower.contains("uhd") {
            2160
        } else if n > 0 {
            n
        } else if lower.contains("hd") {
            720
        } else {
            0
        }
    };
    names.sort_by_key(|n| std::cmp::Reverse(size(n)));
    names
}

/// What is known of a thing the portal listed, as a client is told of it.
pub(crate) fn known(c: &Connection, id: i64) -> Result<Option<Value>> {
    let found = c
        .query_row(
            "SELECT i.kind, i.title, i.year, i.description, i.duration, i.age, i.adult, i.poster, i.wide, i.series, s.title, p.position, p.duration, i.season
             FROM portal_items i LEFT JOIN portal_items s ON s.ref=i.series LEFT JOIN portal_progress p ON p.ref=i.ref WHERE i.ref=?1",
            [id],
            |r| {
                let (poster, wide): (Option<i64>, Option<i64>) = (r.get(7)?, r.get(8)?);
                let place: Option<(f64, f64)> = r.get::<_, Option<f64>>(11)?.zip(r.get::<_, Option<f64>>(12)?);
                Ok(json!({
                    "id": id, "kind": r.get::<_, String>(0)?, "title": r.get::<_, String>(1)?, "year": r.get::<_, Option<i64>>(2)?,
                    "description": r.get::<_, Option<String>>(3)?, "duration": r.get::<_, Option<i64>>(4)?, "age": r.get::<_, Option<i64>>(5)?,
                    "adult": r.get::<_, bool>(6)?, "picture": picture_url(wide.or(poster)), "poster": picture_url(poster.or(wide)),
                    "series": r.get::<_, Option<i64>>(9)?, "series_title": r.get::<_, Option<String>>(10)?, "season": r.get::<_, Option<i64>>(13)?,
                    "position": place.map(|(p, _)| p), "watched": place.is_some_and(|(p, d)| finished(p, d)),
                }))
            },
        )
        .optional()?;
    Ok(found)
}

/// `GET /portal/item/{id}`: a film's or a series' own page. A film says the qualities it comes in; a series lists
/// its seasons (or its episodes, where it has no seasons), a page at a time like any list.
pub fn card(app: &App, id: i64) -> Result<Value> {
    let (body, mut told) = {
        let c = app.db.get()?;
        (body_of(&c, id)?, known(&c, id)?.unwrap_or_else(|| json!({ "id": id, "kind": "film", "title": "—" })))
    };
    let Some(request) = body["r"].as_object().cloned() else {
        // A film listed with its stream and nothing to open: what the list said of it is all there is.
        told["playable"] = json!(body["u"].is_string());
        told["versions"] = json!([]);
        return Ok(told);
    };
    let asked = with_command(request, false);
    let answer = ask(app, &asked)?;
    let mut c = app.db.get()?;
    // The card says more than the list did, as a rule: what it says is kept.
    let at = now();
    let poster = picture(&c, &answer["img"], at)?;
    let wide = picture(&c, &answer["imglr"], at)?;
    let fields = |key: &str, most: usize| plain(&answer[key], most);
    c.execute(
        "UPDATE portal_items SET title=COALESCE(?2, title), year=COALESCE(?3, year), description=COALESCE(?4, description),
           duration=COALESCE(?5, duration), age=COALESCE(?6, age), poster=COALESCE(?7, poster), wide=COALESCE(?8, wide) WHERE ref=?1",
        params![
            id,
            fields("title", 300),
            number(&answer["year"]),
            fields("description", 3000),
            number(&answer["duration"]),
            number(&answer["agelimit"]),
            poster,
            wide
        ],
    )?;
    let series =
        answer["type"] == "multistream" || (answer["items"].as_array().is_some_and(|i| !i.is_empty()) && web(&answer["url"]).is_none());
    if series {
        let mut asked_list = asked.clone();
        asked_list.entry("limit").or_insert(json!(PAGE));
        let (children, next) = told_items(&mut c, &asked_list, &answer, Within { series: Some(id), season: None })?;
        c.execute("UPDATE portal_items SET kind='series' WHERE ref=?1 AND kind='film'", [id])?;
        told = known(&c, id)?.unwrap_or(told);
        told["kind"] = json!("series");
        told["children"] = json!(children);
        told["next"] = json!(next);
        // Where the household got to in it: its episode watched last.
        told["last"] = c
            .query_row(
                "SELECT p.ref FROM portal_progress p JOIN portal_items i ON i.ref=p.ref WHERE i.series=?1 ORDER BY p.updated_at DESC LIMIT 1",
                [id],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .and_then(|episode| known(&c, episode).ok().flatten())
            .unwrap_or(Value::Null);
        return Ok(told);
    }
    told = known(&c, id)?.unwrap_or(told);
    told["playable"] = json!(web(&answer["url"]).is_some() || !variant_names(&answer).is_empty() || body["u"].is_string());
    told["versions"] = json!(variant_names(&answer));
    Ok(told)
}

/// Where a film is streamed from now, in the quality asked for (else the one the portal names first), with the
/// qualities there are. A card's address may be good for a while only: it is asked for each time.
pub fn stream_of(app: &App, id: i64, wanted: Option<&str>) -> Result<(String, Vec<String>, Option<String>)> {
    let body = body_of(&*app.db.get()?, id)?;
    let listed = body["u"].as_str().map(str::to_string);
    let Some(request) = body["r"].as_object().cloned() else {
        return listed.map(|u| (u, vec![], None)).ok_or_else(|| AppError::bad("this cannot be played"));
    };
    let card = ask(app, &with_command(request, false))?;
    if card["type"] == "multistream" {
        return Err(AppError::bad("this is a series: choose one of its episodes"));
    }
    let names = variant_names(&card);
    let of = |name: &str| web(&card["variants"][name]);
    let chosen = wanted.filter(|w| names.iter().any(|n| n == w)).map(str::to_string);
    let url = match &chosen {
        Some(name) => of(name),
        None => web(&card["url"]).or_else(|| names.first().and_then(|n| of(n))).or(listed),
    };
    let url = url.ok_or_else(|| AppError::unavailable("the library gives no address to play this from"))?;
    let chosen = chosen.or_else(|| names.iter().find(|n| of(n).as_deref() == Some(url.as_str())).cloned());
    Ok((url, names, chosen))
}

// ───────────────────────────── pictures ─────────────────────────────

fn keep_picture(bytes: &[u8], to: &std::path::Path) -> anyhow::Result<()> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    (limits.max_image_width, limits.max_image_height, limits.max_alloc) = (Some(6000), Some(6000), Some(160 * 1024 * 1024));
    reader.limits(limits);
    let mut picture = reader.decode()?;
    if picture.width() > PICTURE_WIDTH {
        let height = ((picture.height() as u64 * PICTURE_WIDTH as u64) / picture.width().max(1) as u64).max(1) as u32;
        picture = picture.thumbnail_exact(PICTURE_WIDTH, height);
    }
    let tmp = to.with_extension(format!("tmp{}", crate::util::random_hex(4)));
    {
        let mut out = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 82).encode_image(&picture.to_rgb8())?;
    }
    std::fs::rename(&tmp, to)?;
    Ok(())
}

/// `GET /portal/picture/{id}`: a picture the portal named, as a file on this server, fetched the first time it is
/// asked for and kept. Decoded and written anew here: nothing the portal sends reaches a browser as it came.
pub async fn picture_file(app: &Arc<App>, id: i64) -> Result<Option<PathBuf>> {
    let (body, link) = {
        let c = app.db.get()?;
        (body_of(&c, id)?, link(&app.db))
    };
    let (Some(url), Some(link)) = (body["i"].as_str().map(str::to_string), link) else { return Ok(None) };
    let name = sha256_hex(url.as_bytes())[..32].to_string();
    let path = app.cfg.cache_dir().join("portal").join("pictures").join(format!("{name}.jpg"));
    if tokio::fs::try_exists(&path).await.unwrap_or(false) {
        return Ok(Some(path));
    }
    if app.cfg.offline || app.portal.no_picture.lock().unwrap().get(&id).is_some_and(|until| *until > now()) {
        return Ok(None);
    }
    let _slot = app.portal.picture_slots.acquire().await;
    if tokio::fs::try_exists(&path).await.unwrap_or(false) {
        return Ok(Some(path));
    }
    let to = path.clone();
    let fetched = tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        let got = relay::fetch(&link.url, &url, None, Duration::from_secs(20)).map_err(|e| anyhow::anyhow!(e.message()))?;
        anyhow::ensure!(got.status < 400, "status {}", got.status);
        let bytes =
            crate::live::read_capped(got.response.into_reader(), PICTURE_BYTES, "the picture").map_err(|e| anyhow::anyhow!(e.message()))?;
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        keep_picture(&bytes, &to)
    })
    .await?;
    match fetched {
        Ok(()) => Ok(Some(path)),
        Err(e) => {
            tracing::debug!("portal: no picture {id}: {e:#}");
            let mut none = app.portal.no_picture.lock().unwrap();
            let at = now();
            none.retain(|_, until| *until > at);
            none.insert(id, at + NO_PICTURE_FOR);
            Ok(None)
        }
    }
}

// ───────────────────────────── where it was left off ─────────────────────────────

/// `POST /portal/progress`: where a film or an episode was left off.
pub fn remember(app: &App, id: i64, position: f64, duration: f64) -> Result<()> {
    if !(position.is_finite() && duration.is_finite()) || position < 0.0 {
        return Err(AppError::bad("a position is a number of seconds"));
    }
    let c = app.db.get()?;
    body_of(&c, id)?;
    c.execute(
        "INSERT INTO portal_progress(ref, position, duration, updated_at) VALUES(?1, ?2, ?3, ?4)
         ON CONFLICT(ref) DO UPDATE SET position=excluded.position, duration=excluded.duration, updated_at=excluded.updated_at, aside=0",
        params![id, position, duration.max(0.0), now()],
    )?;
    Ok(())
}

/// `POST` and `DELETE /portal/item/{id}/aside`: a film, an episode or a whole series is taken out of "Continue
/// watching", or put back. What was watched of it stays as it is; watching it again brings it back by itself. False
/// when nothing of it was watched.
pub fn set_aside(app: &App, id: i64, aside: bool) -> Result<bool> {
    let c = app.db.get()?;
    body_of(&c, id)?;
    aside_in(&c, id, aside)
}

fn aside_in(c: &Connection, id: i64, aside: bool) -> Result<bool> {
    let when = if aside { now() } else { 0 };
    // A series is in the row by the episode watched last: all of its episodes go with it, whichever was named.
    let changed = c.execute(
        "UPDATE portal_progress SET aside=?2 WHERE ref=?1
            OR ref IN (SELECT e.ref FROM portal_items e WHERE e.series=?1)
            OR ref IN (SELECT e.ref FROM portal_items e JOIN portal_items named ON named.ref=?1 WHERE e.series=named.series)",
        params![id, when],
    )?;
    Ok(changed > 0)
}

/// `GET /portal/continue`: what was left off before its end, newest first: films, and of a series its episode
/// watched last. What was taken out of the row is left out until it is watched again.
pub fn to_continue(app: &App) -> Result<Value> {
    let c = app.db.get()?;
    let mut out = Vec::new();
    for id in continuing(&c)? {
        if let Some(told) = known(&c, id)? {
            out.push(told);
        }
    }
    Ok(json!({ "items": out }))
}

/// The row's titles by their numbers, newest first: at most twenty.
fn continuing(c: &Connection) -> Result<Vec<i64>> {
    let mut stmt = c.prepare(
        "SELECT p.ref, p.position, p.duration, i.series, p.aside FROM portal_progress p JOIN portal_items i ON i.ref=p.ref ORDER BY p.updated_at DESC LIMIT 200",
    )?;
    let rows: Vec<(i64, f64, f64, Option<i64>, i64)> =
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?.collect::<rusqlite::Result<_>>()?;
    let mut seen_series = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (id, position, duration, series, aside) in rows {
        if let Some(series) = series {
            // One episode a series: the last one watched, finished or not (the next one is then a press away).
            if !seen_series.insert(series) {
                continue;
            }
        } else if position < 20.0 || finished(position, duration) {
            continue;
        }
        if aside != 0 {
            continue;
        }
        // Only what is still known of: a title nobody has seen listed for half a year is forgotten.
        if c.query_row("SELECT EXISTS(SELECT 1 FROM portal_items WHERE ref=?1)", [id], |r| r.get::<_, bool>(0))? {
            out.push(id);
        }
        if out.len() >= 20 {
            break;
        }
    }
    Ok(out)
}

// ───────────────────────────── keeping tidy ─────────────────────────────

/// Forgets what nobody has seen listed for half a year, unless it was watched; and keeps the pictures under
/// their room, the ones seen longest ago going first.
fn tidy(app: &App) -> Result<()> {
    let c = app.db.get()?;
    // What was watched stays, with its series and the pictures of both.
    let gone = c.execute(
        "WITH kept(id) AS (SELECT ref FROM portal_progress
                           UNION SELECT i.series FROM portal_items i JOIN portal_progress p ON p.ref=i.ref WHERE i.series IS NOT NULL),
              pictures(id) AS (SELECT poster FROM portal_items WHERE ref IN kept AND poster IS NOT NULL
                               UNION SELECT wide FROM portal_items WHERE ref IN kept AND wide IS NOT NULL)
         DELETE FROM portal_refs WHERE seen_at < ?1 AND id NOT IN kept AND id NOT IN pictures",
        [now() - FORGET_AFTER],
    )?;
    if gone > 0 {
        tracing::info!("portal: forgot {gone} things the library has not listed for half a year");
    }
    let dir = app.cfg.cache_dir().join("portal").join("pictures");
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = std::fs::read_dir(&dir)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|e| {
                    let meta = e.metadata().ok()?;
                    Some((meta.accessed().or_else(|_| meta.modified()).ok()?, meta.len(), e.path()))
                })
                .collect()
        })
        .unwrap_or_default();
    let mut total: u64 = files.iter().map(|(_, size, _)| size).sum();
    if total > PICTURES_MOST {
        files.sort();
        for (_, size, path) in files {
            if total <= PICTURES_MOST * 3 / 4 {
                break;
            }
            if std::fs::remove_file(&path).is_ok() {
                total -= size;
            }
        }
    }
    Ok(())
}

/// Keeps the portal's things tidy for as long as the server runs: a while after it starts, then once a day.
pub async fn keep_tidy(app: Arc<App>) {
    tokio::time::sleep(Duration::from_secs(600)).await;
    loop {
        let app2 = app.clone();
        if let Ok(Err(e)) = tokio::task::spawn_blocking(move || tidy(&app2)).await {
            tracing::warn!("portal: tidying up failed: {}", e.message());
        }
        tokio::time::sleep(Duration::from_secs(86_400)).await;
    }
}

// ───────────────────────────── the check ─────────────────────────────

/// `POST /portal/check`: asks the portal what the library needs, a step at a time, and says what each step found,
/// in words that hold neither the key nor an address: the portal's host, whether it answers and to which way of
/// asking, its sections and filters, one film's card, and how that film would be played here.
pub fn check(app: &App) -> Value {
    let mut lines: Vec<Value> = Vec::new();
    let mut say = |ok: Option<bool>, text: String| lines.push(json!({ "ok": ok, "text": text }));
    let Some(link) = link(&app.db) else {
        say(Some(false), "No provider's library is set up.".into());
        return json!({ "ok": false, "lines": lines });
    };
    if app.cfg.offline {
        say(Some(false), "The server runs in offline mode: it fetches nothing from the internet.".into());
        return json!({ "ok": false, "lines": lines });
    }
    let (name, port) = crate::live::host_of(&link.url).unwrap_or_default();
    say(None, format!("The library at {name}, with a key of {} characters.", link.key.chars().count()));
    let found = crate::live::resolve(&name, port);
    if found.is_empty() {
        say(Some(false), format!("{name} could not be found (DNS): check the link, or the server's connection to the internet."));
        return json!({ "ok": false, "lines": lines });
    }
    let shown: Vec<String> = found.iter().take(3).map(|ip| ip.to_string()).collect();
    say(Some(true), format!("{name} is at {}.", shown.join(", ")));
    // Each way of asking, as the portal is asked when nothing is known yet.
    let mut asked = Map::new();
    asked.insert("limit".into(), json!(5));
    let mut answered = None;
    let way_told = |way: &str| match way {
        "json" => "JSON",
        "json, key alone" => "JSON with the key alone",
        _ => "a form",
    };
    for way in BODIES {
        match post_once(&link, way, &asked, Duration::from_secs(20)) {
            Ok(answer) => {
                say(Some(true), format!("Asked as {}: it answers.", way_told(way)));
                let _ = app.db.set_setting(BODY, way);
                answered = Some(answer);
                break;
            }
            Err(Fail::Net(why)) => {
                say(Some(false), clean(&format!("Asked as {}: {}.", way_told(way), Fail::Net(why).told()), &link.key));
                return json!({ "ok": false, "lines": lines });
            }
            Err(fail) => say(Some(false), clean(&format!("Asked as {}: {}.", way_told(way), fail.told()), &link.key)),
        }
    }
    if answered.is_none() {
        return json!({ "ok": false, "lines": lines });
    }
    app.portal.forget();
    let root = match root(app) {
        Ok(root) => root,
        Err(e) => {
            say(Some(false), format!("Its first page could not be read: {}.", e.message()));
            return json!({ "ok": false, "lines": lines });
        }
    };
    let titles: Vec<&str> = root["sections"].as_array().into_iter().flatten().filter_map(|s| s["title"].as_str()).take(8).collect();
    let filters: Vec<String> = root["filters"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|f| format!("{} ({})", f["title"].as_str().unwrap_or("?"), f["choices"].as_array().map_or(0, |c| c.len())))
        .collect();
    if titles.is_empty() {
        say(Some(false), "It lists no sections.".into());
    } else {
        say(Some(true), format!("Sections: {}.", titles.join(", ")));
    }
    if !filters.is_empty() {
        say(Some(true), format!("Filters: {}.", filters.join(", ")));
    }
    if root["search"] == true {
        say(Some(true), "It searches by name.".into());
    }
    // One film: the first a section lists, or the first episode of the first series.
    let mut film: Option<(i64, String)> = None;
    'sections: for section in root["sections"].as_array().into_iter().flatten().take(3) {
        let Some(id) = section["id"].as_i64() else { continue };
        let page = match list(app, id, Within::default()) {
            Ok(page) => page,
            Err(e) => {
                say(Some(false), format!("{}: {}.", section["title"].as_str().unwrap_or("A section"), e.message()));
                continue;
            }
        };
        let items = page["items"].as_array().cloned().unwrap_or_default();
        say(
            Some(!items.is_empty()),
            format!(
                "{}: {} on its first page{}.",
                section["title"].as_str().unwrap_or("A section"),
                items.len(),
                if page["next"].is_null() { "" } else { ", and more after it" }
            ),
        );
        for item in items.iter().take(3) {
            let id = item["id"].as_i64().unwrap_or(0);
            match item["kind"].as_str() {
                Some("film") => {
                    film = Some((id, item["title"].as_str().unwrap_or("").to_string()));
                    break 'sections;
                }
                Some("series") => {
                    let Ok(card) = card(app, id) else { continue };
                    let mut children = card["children"].as_array().cloned().unwrap_or_default();
                    if children.first().is_some_and(|c| c["kind"] == "folder") {
                        let season = children[0]["id"].as_i64().unwrap_or(0);
                        children = list(app, season, Within { series: Some(id), season: Some(season) })
                            .map(|p| p["items"].as_array().cloned().unwrap_or_default())
                            .unwrap_or_default();
                    }
                    if let Some(episode) = children.iter().find(|c| c["kind"] == "film") {
                        film = Some((episode["id"].as_i64().unwrap_or(0), episode["title"].as_str().unwrap_or("").to_string()));
                        break 'sections;
                    }
                }
                _ => {}
            }
        }
    }
    let Some((id, title)) = film else {
        say(Some(false), "No film was found to try.".into());
        return json!({ "ok": false, "lines": lines });
    };
    match stream_of(app, id, None) {
        Ok((url, variants, _)) => {
            let path = url.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
            let kind = if path.ends_with(".m3u8") || path.ends_with(".m3u") {
                "an HLS playlist"
            } else if let Some(ext) = path.rsplit('/').next().and_then(|last| last.rsplit_once('.')).map(|(_, e)| e.to_string()) {
                if ext.len() <= 4 {
                    return finish_check(app, lines, &title, &url, &format!("a .{ext} file"), &variants, &link);
                } else {
                    "a stream"
                }
            } else {
                "a stream"
            };
            finish_check(app, lines, &title, &url, kind, &variants, &link)
        }
        Err(e) => {
            say(Some(false), format!("“{title}”: {}.", e.message()));
            json!({ "ok": false, "lines": lines })
        }
    }
}

/// How long a film runs, in words: "1 h 52 min long".
fn length_told(seconds: f64) -> String {
    if !(seconds.is_finite() && seconds >= 1.0) {
        return "its length unknown".into();
    }
    if seconds < 60.0 {
        return format!("{} s long", seconds.round() as u64);
    }
    let minutes = (seconds / 60.0).round() as u64;
    match (minutes / 60, minutes % 60) {
        (0, 0) => format!("{} s long", seconds.round() as u64),
        (0, m) => format!("{m} min long"),
        (h, 0) => format!("{h} h long"),
        (h, m) => format!("{h} h {m} min long"),
    }
}

fn finish_check(app: &App, mut lines: Vec<Value>, title: &str, url: &str, kind: &str, variants: &[String], link: &Link) -> Value {
    let host = crate::live::host_of(url).map(|(h, _)| h).unwrap_or_default();
    lines.push(json!({ "ok": true, "text": format!(
        "“{title}” is streamed as {kind} from {host}{}.",
        if variants.is_empty() { String::new() } else { format!(", in {}", variants.join(", ")) }
    ) }));
    let probed = relay::probe_blocking(app, &link.url, url).map(|(probe, format)| {
        // Of a master playlist, ffprobe reads every variant: it is told of by its best.
        match relay::best_of(&link.url, url).filter(|_| relay::is_hls(&format)) {
            Some(best) => match relay::probe_blocking(app, &link.url, &best.url) {
                Ok((variant, _)) => (variant, format!("{format}, the best of its variants")),
                Err(_) => (probe, format),
            },
            None => (probe, format),
        }
    });
    match probed {
        Ok((probe, format)) => {
            let picture = probe
                .video
                .as_ref()
                .map(|v| {
                    format!(
                        "{} {}×{}{}",
                        v.codec,
                        v.width,
                        v.height,
                        if v.fps > 0.0 { format!(" at {:.0} fps", v.fps) } else { String::new() }
                    )
                })
                .unwrap_or_else(|| "no picture".into());
            let sound: Vec<String> = probe.audio.iter().map(|a| format!("{} {}ch", a.codec, a.channels)).collect();
            lines.push(json!({ "ok": true, "text": format!(
                "It is {}: {picture}; sound {}; {}.",
                match format.split_once(", ") {
                    Some((name, more)) => format!("{}, {more}", relay::format_told(name)),
                    None => relay::format_told(&format),
                },
                if sound.is_empty() { "none".to_string() } else { sound.join(", ") },
                length_told(probe.duration)
            ) }));
            let how = relay::how_for_browser(&probe, format.split(", ").next().unwrap_or(""));
            lines.push(json!({ "ok": true, "text": format!("In a browser it would be {how}.") }));
            json!({ "ok": true, "lines": lines })
        }
        Err(e) => {
            lines.push(json!({ "ok": false, "text": clean(&format!("It could not be read: {}.", e.message()), &link.key) }));
            json!({ "ok": false, "lines": lines })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_portal_line_is_read_however_it_is_pasted() {
        let want = Link { key: "AbC123-x_9".into(), url: "http://portal.example/api/v1/".into() };
        for line in [
            "portal::[key:AbC123-x_9]http://portal.example/api/v1/",
            "  PORTAL::[KEY:AbC123-x_9] http://portal.example/api/v1/  ",
            "portal::%5bkey:AbC123-x_9%5Dhttp://portal.example/api/v1/",
        ] {
            assert_eq!(parse_link(line).as_ref(), Some(&want), "{line}");
        }
        assert_eq!(
            parse_link("portal::[key:k]https://p.example:8443/api?x=1").map(|l| l.url),
            Some("https://p.example:8443/api?x=1".into())
        );
        for bad in [
            "",
            "http://portal.example/api/v1/",
            "portal::[key:]http://portal.example/",
            "portal::[key:a b]http://portal.example/",
            "portal::[key:k]ftp://portal.example/",
            "portal::[key:k]file:///etc/passwd",
            "portal::[key:k]http://user:pass@portal.example/",
            "portal::[key:k]http://portal.example/#x",
            "portal::[key:k]http://portal.example/a b",
            "portal::key:k]http://portal.example/",
        ] {
            assert_eq!(parse_link(bad), None, "{bad}");
        }
    }

    /// A database with a film (1), and a series (10) of three episodes (11, 12, 13), as the portal listed them.
    fn listed() -> (tempfile::TempDir, std::sync::Arc<crate::db::Db>) {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::Db::open(&dir.path().join("k.db")).unwrap();
        {
            let c = db.get().unwrap();
            for (id, kind, series) in
                [(1, "film", None), (10, "series", None), (11, "film", Some(10)), (12, "film", Some(10)), (13, "film", Some(10))]
            {
                c.execute("INSERT INTO portal_refs(id, hash, body, seen_at) VALUES(?1, ?1, '{}', 0)", [id]).unwrap();
                c.execute(
                    "INSERT INTO portal_items(ref, kind, title, series, seen_at) VALUES(?1, ?2, ?3, ?4, 0)",
                    params![id, kind, format!("Title {id}"), series],
                )
                .unwrap();
            }
        }
        (dir, db)
    }

    /// Watched at `at`, to `position` of an hour.
    fn watched(c: &Connection, id: i64, position: f64, at: i64) {
        c.execute(
            "INSERT INTO portal_progress(ref, position, duration, updated_at) VALUES(?1, ?2, 3600, ?3)
             ON CONFLICT(ref) DO UPDATE SET position=excluded.position, updated_at=excluded.updated_at, aside=0",
            params![id, position, at],
        )
        .unwrap();
    }

    #[test]
    fn a_title_taken_out_of_continue_watching_stays_out_until_it_is_watched_again() {
        let (_dir, db) = listed();
        let c = db.get().unwrap();
        watched(&c, 1, 600.0, 100);
        watched(&c, 11, 3590.0, 200);
        watched(&c, 12, 900.0, 300);
        // A film left off, and of the series the episode watched last.
        assert_eq!(continuing(&c).unwrap(), [12, 1]);

        // The film goes, and its place stays.
        assert!(aside_in(&c, 1, true).unwrap());
        assert_eq!(continuing(&c).unwrap(), [12]);
        assert_eq!(c.query_row("SELECT position FROM portal_progress WHERE ref=1", [], |r| r.get::<_, f64>(0)).unwrap(), 600.0);
        // Put back, it is where it was.
        assert!(aside_in(&c, 1, false).unwrap());
        assert_eq!(continuing(&c).unwrap(), [12, 1]);

        // A series goes whole, whether its episode is named or the series: the episode before does not take its place.
        assert!(aside_in(&c, 12, true).unwrap());
        assert_eq!(continuing(&c).unwrap(), [1]);
        assert!(aside_in(&c, 10, false).unwrap());
        assert_eq!(continuing(&c).unwrap(), [12, 1]);
        assert!(aside_in(&c, 10, true).unwrap());
        assert_eq!(continuing(&c).unwrap(), [1]);
        // Watched again, at any of its episodes, it is back.
        watched(&c, 13, 30.0, 400);
        assert_eq!(continuing(&c).unwrap(), [13, 1]);

        // Nothing was watched of what is not in the row: there is nothing to take out.
        c.execute("INSERT INTO portal_refs(id, hash, body, seen_at) VALUES(2, 2, '{}', 0)", []).unwrap();
        c.execute("INSERT INTO portal_items(ref, kind, title, seen_at) VALUES(2, 'film', 'Unwatched', 0)", []).unwrap();
        assert!(!aside_in(&c, 2, true).unwrap());
    }

    #[test]
    fn nothing_said_holds_the_key_or_an_address() {
        let said = clean("bad key k3y/+x at http://portal.example/api/v1/?key=k3y%2F%2Bx, sorry", "k3y/+x");
        assert_eq!(said, "bad key *** at an address, sorry");
        assert!(!clean("k3y%2F%2Bx", "k3y/+x").contains("k3y"));
    }

    #[test]
    fn untidy_json_is_read_as_portals_write_it() {
        let cases = [
            "{\"type\":\"category\",\"items\":[]}",
            "\u{feff}{\"type\":\"category\",\"items\":[]}",
            "{\"type\":\"category\",\u{1}\"items\":[]}",
            "{\"type\":\"category\",\u{a0}\"items\":[]}",
            "{\"type\":\"category\",\"items\":[,]}",
            "{\"type\":\"category\",\"items\":[],}",
            "{\"type\":\"category\",,\"items\":[]}",
            "<pre>debug</pre>{\"type\":\"category\",\"items\":[]}<!-- 0.02s -->",
            "{\"type\":\"category\",\"items\":[]}{\"type\":\"another\"}",
        ];
        for text in cases {
            let v = loose_json(text).unwrap_or_else(|| panic!("not read: {text:?}"));
            assert_eq!(v["type"], "category", "{text:?}");
        }
        // Commas inside text are the text's own.
        assert_eq!(loose_json("{\"t\":\"a,,b [,] {,}\",}").unwrap()["t"], "a,,b [,] {,}");
        assert_eq!(loose_json("not json at all"), None);
    }

    #[test]
    fn a_list_is_told_with_numbers_for_what_opens_it_and_the_next_page() {
        let tmp = tempfile::tempdir().unwrap();
        let db = Db::open(&tmp.path().join("k.db")).unwrap();
        let mut c = db.get().unwrap();
        let answer = json!({
            "type": "category", "title": "Фильмы",
            "items": [
                { "type": "stream", "title": "<b>Брат</b> &amp; сестра", "year": "1997 г.", "agelimit": "16+", "duration": 96,
                  "img": "http://img.example/1.jpg", "imglr": "javascript:alert(1)", "request": { "fid": 11, "key": "leak", "app": "x" } },
                { "type": "multistream", "title": "Сериал", "request": { "fid": 12 } },
                { "type": "category", "title": "Папка", "request": { "fid": 13 } },
                { "type": "stream", "title": "По ссылке", "url": "https://cdn.example/f.mp4" },
                { "type": "stream", "title": "Ни того, ни другого" },
                { "type": "next", "request": { "offset": 100 } }
            ]
        });
        let asked: Map<String, Value> = serde_json::from_value(json!({ "fid": 1, "cmd": "flicks", "limit": 100 })).unwrap();
        let (items, next) = told_items(&mut c, &asked, &answer, Within::default()).unwrap();
        let kinds: Vec<&str> = items.iter().map(|i| i["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["film", "series", "folder", "film"]);
        assert_eq!(
            (items[0]["title"].as_str(), items[0]["year"].as_i64(), items[0]["age"].as_i64()),
            (Some("Брат & сестра"), Some(1997), Some(16))
        );
        // A picture that is no web address is no picture; the other is the server's own address.
        assert!(items[0]["picture"].as_str().unwrap().starts_with("/api/v1/portal/picture/"));
        let film = body_of(&c, items[0]["id"].as_i64().unwrap()).unwrap();
        assert_eq!(film, json!({ "r": { "fid": 11 } }), "the server's own fields are not kept from what the portal sent");
        assert_eq!(body_of(&c, items[3]["id"].as_i64().unwrap()).unwrap(), json!({ "u": "https://cdn.example/f.mp4" }));
        let page = body_of(&c, next.unwrap()).unwrap();
        assert_eq!(page, json!({ "r": { "fid": 1, "cmd": "flicks", "limit": 100, "offset": 100 } }));
        // Listed again, the same things have the same numbers.
        let (again, _) = told_items(&mut c, &asked, &answer, Within::default()).unwrap();
        assert_eq!(again.iter().map(|i| i["id"].clone()).collect::<Vec<_>>(), items.iter().map(|i| i["id"].clone()).collect::<Vec<_>>());
        // A "next" that says no offset is the page after these; one that does not move is no page.
        let quiet = json!({ "items": [{ "type": "stream", "url": "https://cdn.example/g.mp4" }, { "type": "next" }] });
        let (_, next) = told_items(&mut c, &asked, &quiet, Within::default()).unwrap();
        assert_eq!(body_of(&c, next.unwrap()).unwrap()["r"]["offset"], 1);
        let stuck =
            json!({ "items": [{ "type": "stream", "url": "https://cdn.example/g.mp4" }, { "type": "next", "request": { "offset": 0 } }] });
        assert_eq!(told_items(&mut c, &asked, &stuck, Within::default()).unwrap().1, None);
    }

    #[test]
    fn a_section_or_season_lists_and_a_film_or_series_opens() {
        let r = |v: Value| -> Map<String, Value> { serde_json::from_value(v).unwrap() };
        assert_eq!(Value::Object(with_command(r(json!({ "fid": 5 })), true)), json!({ "fid": 5, "cmd": "flicks" }));
        assert_eq!(Value::Object(with_command(r(json!({ "fid": 5 })), false)), json!({ "fid": 5, "cmd": "flick" }));
        assert_eq!(Value::Object(with_command(r(json!({ "fid": 5, "cmd": "x" })), true)), json!({ "fid": 5, "cmd": "x" }));
        assert_eq!(Value::Object(with_command(r(json!({ "genre": 2, "filter": "on" })), true)), json!({ "genre": 2, "filter": "on" }));
    }

    #[test]
    fn qualities_go_from_the_portals_own_choice_to_the_smallest_picture() {
        let card = json!({ "variants": { "480p": "http://a/480", "1080p": "http://a/1080", "auto": "http://a/auto", "SD": "http://a/sd",
                                          "720p": "http://a/720", "broken": "file:///etc/passwd" } });
        assert_eq!(variant_names(&card), ["auto", "1080p", "720p", "480p", "SD"]);
    }

    #[test]
    fn a_form_says_everything_with_its_text_escaped() {
        let link = Link { key: "k+1".into(), url: "http://p/".into() };
        let params: Map<String, Value> =
            serde_json::from_value(json!({ "cmd": "search", "query": "Игра & престолов", "limit": 5 })).unwrap();
        let (body, form) = body_for("form", &link, &params);
        assert!(form);
        assert_eq!(
            form_of(&body),
            "app=kinoteka&cmd=search&key=k%2B1&limit=5&mac=000000000000&query=%D0%98%D0%B3%D1%80%D0%B0%20%26%20%D0%BF%D1%80%D0%B5%D1%81%D1%82%D0%BE%D0%BB%D0%BE%D0%B2"
        );
        let (alone, _) = body_for("json, key alone", &link, &params);
        assert_eq!(alone.get("app"), None);
        assert_eq!(alone["key"], "k+1");
    }

    #[test]
    fn text_is_told_without_markup() {
        assert_eq!(plain(&json!("<p>Один<br>два&nbsp;&laquo;три&raquo;</p>"), 100).as_deref(), Some("Один\nдва «три»"));
        assert_eq!(plain(&json!("   "), 100), None);
        assert_eq!(plain(&json!(2021), 100).as_deref(), Some("2021"));
        assert_eq!(number(&json!("18+")), Some(18));
        assert_eq!(number(&json!(95.6)), Some(96));
        assert_eq!(number(&json!("нет")), None);
    }
}
