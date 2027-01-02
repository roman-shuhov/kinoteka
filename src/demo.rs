//! A public demo of a library. Everyone may look and watch, from anywhere and without signing in; nothing can be
//! changed. The server is given a folder (`--demo`) whose `demo.json` names its libraries and says what the
//! household has watched, and sets itself up from that the first time it starts with an empty data folder.
//!
//! Players may fetch the films' bytes from another host (`--demo-media`): `demo.json` names, for each film kept
//! there, where under that host it is. The server still reads its own copy of every file (the same film, or a
//! stand-in of the same length and picture size), so that what it tells about a film is what a player gets.

use crate::api::{need, AppState, Need};
use anyhow::{bail, Context, Result};
use axum::http::Method;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// The file in a demo's folder that describes it.
pub const PLAN: &str = "demo.json";

/// What every refused request is told.
pub const REFUSED: &str = "this is a demo of Kinoteka: you may look around and watch, and nothing can be changed";

#[derive(Clone, Debug)]
pub struct Demo {
    /// The demo's folder, as the system names it (links resolved), so that file paths under it can be told apart.
    pub folder: PathBuf,
    /// Where players fetch the films `plan.media` names, without a slash at the end.
    pub media: Option<String>,
    pub plan: Plan,
    /// Set once the libraries are scanned and the household's marks are in place. Until then the API asks to wait.
    pub ready: Arc<AtomicBool>,
}

/// `demo.json`.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Plan {
    #[serde(default = "default_name")]
    pub name: String,
    /// The server's id, the same at every start, so that an app that opened the demo once finds it again.
    #[serde(default = "default_id")]
    pub id: String,
    pub libraries: Vec<PlanLibrary>,
    /// Collections someone made: one that keeps to a search (`rule`), or one picked by hand (`items`, film titles).
    #[serde(default)]
    pub collections: Vec<PlanCollection>,
    /// Films watched through, by title.
    #[serde(default)]
    pub watched: Vec<String>,
    /// Films begun, in the order they were watched, the last most recently.
    #[serde(default)]
    pub progress: Vec<PlanProgress>,
    /// Shows watched through their first few episodes.
    #[serde(default)]
    pub episodes: Vec<PlanEpisodes>,
    /// For a film kept on the media host: its path under the folder, and where it is under that host.
    #[serde(default)]
    pub media: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PlanLibrary {
    pub name: String,
    /// `movies` or `shows`.
    pub kind: String,
    /// Under the demo's folder.
    pub path: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PlanCollection {
    pub name: String,
    #[serde(default)]
    pub overview: String,
    #[serde(default)]
    pub rule: Option<String>,
    #[serde(default)]
    pub items: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PlanProgress {
    pub title: String,
    /// How far into the film, from 0 to 1.
    pub fraction: f64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct PlanEpisodes {
    pub show: String,
    pub through: usize,
}

fn default_name() -> String {
    "Kinoteka demo".into()
}

fn default_id() -> String {
    "kinoteka-demo".into()
}

/// A path under the demo's folder: relative, and never above it.
fn inside(path: &str) -> bool {
    let p = Path::new(path);
    !path.is_empty() && p.components().all(|c| matches!(c, Component::Normal(_)))
}

impl Demo {
    pub fn load(folder: &Path, media: Option<String>) -> Result<Demo> {
        let folder = crate::os::real_path(folder).with_context(|| format!("the demo folder {} cannot be opened", folder.display()))?;
        let text = std::fs::read_to_string(folder.join(PLAN))
            .with_context(|| format!("the demo folder {} has no readable {PLAN}", folder.display()))?;
        let plan: Plan = serde_json::from_str(&text).with_context(|| format!("{PLAN} in {} cannot be read", folder.display()))?;
        if plan.libraries.is_empty() {
            bail!("{PLAN} names no library");
        }
        for lib in &plan.libraries {
            if !inside(&lib.path) {
                bail!("the library \"{}\" in {PLAN} must be a folder under the demo's folder", lib.name);
            }
            if !matches!(lib.kind.as_str(), "movies" | "shows") {
                bail!("the library \"{}\" in {PLAN} holds \"{}\"; a demo holds films (movies) or shows", lib.name, lib.kind);
            }
        }
        if let Some((path, _)) = plan.media.iter().find(|(path, key)| !inside(path) || !inside(key)) {
            bail!("the film {path} in {PLAN} must be named by paths under the folder and under the media host");
        }
        let media = match media.map(|m| m.trim().trim_end_matches('/').to_string()).filter(|m| !m.is_empty()) {
            Some(m) if !(m.starts_with("https://") || m.starts_with("http://")) => {
                bail!("the demo's media host must be an http(s) address")
            }
            other => other,
        };
        Ok(Demo { folder, media, plan, ready: Arc::new(AtomicBool::new(false)) })
    }

    pub fn is_ready(&self) -> bool {
        self.ready.load(Ordering::Acquire)
    }

    /// Where a player fetches this file, when it is a film kept on the media host.
    pub fn media_url(&self, path: &str) -> Option<String> {
        let base = self.media.as_ref()?;
        let under = Path::new(path).strip_prefix(&self.folder).ok()?.to_str()?;
        let key = self.plan.media.get(under)?;
        Some(format!("{base}/{}", key.split('/').map(escape).collect::<Vec<_>>().join("/")))
    }
}

/// A path segment for an address: letters, digits and `-._~` as they are, every other byte as `%XX`.
fn escape(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for b in segment.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// What a demo does with a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// Answered as for anyone who may watch.
    Pass,
    /// Taken and dropped: what a player tells as it plays (how far, watched) is nobody's in a demo.
    Quiet,
    /// Refused: anything else that would change the server, and what only its owner sees.
    Refuse,
}

/// The demo's access table. Reading is open where whoever may watch may read; of the rest, only asking how to play a
/// film gets through.
pub fn answer(method: &Method, pattern: Option<&str>, path: &str) -> Answer {
    let read = matches!(*method, Method::GET | Method::HEAD);
    let api = path == "/api" || path.starts_with("/api/");
    let Some(pattern) = pattern else {
        // The web client's own files. An API path nothing answers is refused like everything else.
        return if read && !api { Answer::Pass } else { Answer::Refuse };
    };
    // DLNA is for televisions at home; the television pages are files of the web client.
    if pattern.starts_with("/dlna/") {
        return Answer::Refuse;
    }
    let Some(p) = pattern.strip_prefix("/api/v1") else {
        return if read { Answer::Pass } else { Answer::Refuse };
    };
    if read {
        return match p {
            // The owner's: the TMDB key, the ways in, sessions; and televisions, which the server would go looking for.
            "/calendar/key" | "/connect" | "/connect/qr.svg" | "/devices/self" | "/auth/sessions" | "/cast" => Answer::Refuse,
            _ if need(method, Some(pattern), path) != Need::Admin => Answer::Pass,
            _ => Answer::Refuse,
        };
    }
    match p {
        "/files/{id}/playback" if *method == Method::POST => Answer::Pass,
        "/items/{id}/progress" | "/auth/logout" if *method == Method::POST => Answer::Quiet,
        "/items/{id}/played" | "/items/{id}/aside" if matches!(*method, Method::POST | Method::DELETE) => Answer::Quiet,
        "/hls/{sid}" if *method == Method::DELETE => Answer::Quiet,
        _ => Answer::Refuse,
    }
}

/// Sets the demo up at its first start: its libraries, scanned; the collections someone made; and what the household
/// has watched. It goes through the server's own API, as the owner would, with the token the server's plugins are
/// given, so that a demo is set up exactly as the recording of it on kinotk.com was. A data folder that has been set
/// up before is used as it is.
pub fn prepare(app: AppState, token: String) {
    let Some(demo) = app.cfg.demo.clone() else { return };
    if app.db.setting("demo.ready").is_some() {
        demo.ready.store(true, Ordering::Release);
        return;
    }
    let base = format!("{}/api/v1", app.cfg.local_url());
    let api = Local { agent: ureq::AgentBuilder::new().timeout(Duration::from_secs(60)).build(), base, token };
    match set_up(&api, &demo) {
        Ok(()) => {
            let _ = app.db.set_setting("demo.ready", &crate::util::now().to_string());
            demo.ready.store(true, Ordering::Release);
            tracing::info!("the demo is set up and open to everyone: {} libraries", demo.plan.libraries.len());
        }
        Err(e) => tracing::error!("the demo could not be set up: {e:#}"),
    }
}

/// The server's own API, called from inside it.
struct Local {
    agent: ureq::Agent,
    base: String,
    token: String,
}

impl Local {
    fn call(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value> {
        let req = self.agent.request(method, &format!("{}{path}", self.base)).set("Authorization", &format!("Bearer {}", self.token));
        let res = match body {
            Some(b) => req.send_json(b),
            None => req.call(),
        };
        match res {
            Ok(r) => {
                let text = r.into_string()?;
                Ok(if text.trim().is_empty() { Value::Null } else { serde_json::from_str(&text)? })
            }
            Err(ureq::Error::Status(code, r)) => bail!("{method} {path}: {code} {}", r.into_string().unwrap_or_default()),
            Err(e) => bail!("{method} {path}: {e}"),
        }
    }

    fn get(&self, path: &str) -> Result<Value> {
        self.call("GET", path, None)
    }
}

fn set_up(api: &Local, demo: &Demo) -> Result<()> {
    // The listener is up before this runs; it may still be a moment from answering.
    let mut tries = 0;
    while api.get("/ping").is_err() {
        tries += 1;
        if tries > 100 {
            bail!("the server does not answer itself");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let have = api.get("/libraries")?;
    for lib in &demo.plan.libraries {
        let exists = have["libraries"].as_array().is_some_and(|l| l.iter().any(|x| x["name"].as_str() == Some(lib.name.as_str())));
        if !exists {
            let path = demo.folder.join(&lib.path);
            api.call("POST", "/libraries", Some(json!({ "name": lib.name, "kind": lib.kind, "paths": [path] })))?;
        }
    }
    api.call("POST", "/setup/finish", Some(json!({})))?;
    wait_for_scans(api)?;

    let every = api.get("/items?kind=movie,show&limit=2000&sort=title")?;
    let id_of = |kind: &str, title: &str| -> Result<i64> {
        every["items"]
            .as_array()
            .and_then(|items| items.iter().find(|i| i["kind"].as_str() == Some(kind) && i["title"].as_str() == Some(title)))
            .and_then(|i| i["id"].as_i64())
            .with_context(|| format!("{PLAN} names \"{title}\", which the library does not have"))
    };

    let made = api.get("/collections")?;
    let names: Vec<String> = made["collections"]
        .as_array()
        .map(|l| l.iter().filter_map(|c| c["name"].as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    for c in demo.plan.collections.iter().filter(|c| !names.contains(&c.name)) {
        match &c.rule {
            Some(q) => {
                api.call(
                    "POST",
                    "/collections",
                    Some(json!({ "name": c.name, "overview": c.overview, "rule": { "q": q, "kind": "movie" } })),
                )?;
            }
            None => {
                let made = api.call("POST", "/collections", Some(json!({ "name": c.name, "overview": c.overview })))?;
                let id = made["id"].as_i64().context("a new collection came without its id")?;
                for title in &c.items {
                    api.call("POST", &format!("/collections/{id}/items"), Some(json!({ "item_id": id_of("movie", title)? })))?;
                }
            }
        }
    }

    for title in &demo.plan.watched {
        api.call("POST", &format!("/items/{}/played", id_of("movie", title)?), Some(json!({})))?;
    }
    // A minute apart, the last most recently, so that "continue watching" has their order.
    let now = crate::util::now();
    let count = demo.plan.progress.len() as i64;
    for (n, p) in demo.plan.progress.iter().enumerate() {
        let id = id_of("movie", &p.title)?;
        let item = api.get(&format!("/items/{id}"))?;
        let duration = item["files"][0]["duration"].as_f64().or_else(|| item["duration"].as_f64()).unwrap_or(0.0);
        if duration <= 0.0 {
            bail!("\"{}\" has no length to be begun in", p.title);
        }
        let position = (duration * p.fraction.clamp(0.0, 1.0) * 10.0).round() / 10.0;
        let at = now - (count - n as i64) * 60;
        api.call(
            "POST",
            &format!("/items/{id}/progress"),
            Some(json!({ "position": position, "duration": duration, "event": "pause", "at": at })),
        )?;
    }
    for s in &demo.plan.episodes {
        let show = id_of("show", &s.show)?;
        let episodes = api.get(&format!("/items?root={show}&kind=episode&sort=index&limit=500"))?;
        for id in episodes["items"].as_array().into_iter().flatten().take(s.through).filter_map(|ep| ep["id"].as_i64()) {
            api.call("POST", &format!("/items/{id}/played"), Some(json!({})))?;
        }
    }
    Ok(())
}

fn wait_for_scans(api: &Local) -> Result<()> {
    for _ in 0..1200 {
        let libs = api.get("/libraries")?;
        let libs = libs["libraries"].as_array().cloned().unwrap_or_default();
        let done = !libs.is_empty() && libs.iter().all(|l| !l["scanned_at"].is_null() && !l["scan"]["running"].as_bool().unwrap_or(false));
        if done {
            // Shows found among the films become a library of their own after a scan; give that a moment.
            std::thread::sleep(Duration::from_secs(3));
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    bail!("the libraries were not scanned within ten minutes")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn demo_in(dir: &Path, plan: Value, media: Option<&str>) -> Result<Demo> {
        std::fs::write(dir.join(PLAN), plan.to_string()).unwrap();
        Demo::load(dir, media.map(str::to_string))
    }

    #[test]
    fn a_demo_lets_you_look_and_watch_and_change_nothing() {
        let api = |m: Method, p: &str| answer(&m, Some(&format!("/api/v1{p}")), "/api/v1/x");
        for p in [
            "/ping",
            "/auth/me",
            "/home",
            "/items",
            "/items/{id}",
            "/images/{id}",
            "/collections/{id}",
            "/search/suggest",
            "/files/{id}/stream",
            "/files/{id}/subtitles/{track}",
            "/live",
            "/calendar/films",
            "/calendar/genres",
        ] {
            assert_eq!(api(Method::GET, p), Answer::Pass, "GET {p}");
        }
        assert_eq!(api(Method::POST, "/files/{id}/playback"), Answer::Pass);
        for (m, p) in [
            (Method::POST, "/items/{id}/progress"),
            (Method::POST, "/items/{id}/played"),
            (Method::DELETE, "/items/{id}/played"),
            (Method::POST, "/items/{id}/aside"),
            (Method::DELETE, "/items/{id}/aside"),
            (Method::DELETE, "/hls/{sid}"),
            (Method::POST, "/auth/logout"),
        ] {
            assert_eq!(api(m.clone(), p), Answer::Quiet, "{m} {p}");
        }
        for (m, p) in [
            (Method::GET, "/settings"),
            (Method::GET, "/system/info"),
            (Method::GET, "/users"),
            (Method::GET, "/devices"),
            (Method::GET, "/calendar/key"),
            (Method::GET, "/connect"),
            (Method::GET, "/cast"),
            (Method::GET, "/auth/sessions"),
            (Method::GET, "/live/sources"),
            (Method::POST, "/auth/login"),
            (Method::POST, "/devices"),
            (Method::POST, "/libraries"),
            (Method::PUT, "/settings"),
            (Method::POST, "/files/{id}/keep"),
            (Method::POST, "/items/{id}/hide"),
            (Method::POST, "/collections"),
            (Method::POST, "/cast/play"),
            (Method::POST, "/cast/away"),
            (Method::POST, "/live/channels/{id}/play"),
            (Method::POST, "/update/apply"),
            (Method::DELETE, "/items/{id}/disk"),
            (Method::PUT, "/items/{id}"),
        ] {
            assert_eq!(api(m.clone(), p), Answer::Refuse, "{m} {p}");
        }
        // The web client's files are open; an API path nothing answers, and anything sent to DLNA, are not.
        assert_eq!(answer(&Method::GET, None, "/js/app.js"), Answer::Pass);
        assert_eq!(answer(&Method::GET, Some("/tv/"), "/tv/"), Answer::Pass);
        assert_eq!(answer(&Method::POST, None, "/js/app.js"), Answer::Refuse);
        assert_eq!(answer(&Method::GET, None, "/api/v1/nothing"), Answer::Refuse);
        assert_eq!(answer(&Method::GET, Some("/dlna/description.xml"), "/dlna/description.xml"), Answer::Refuse);
    }

    #[test]
    fn a_film_on_the_media_host_is_fetched_from_there() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("Movies/Sintel (2010)")).unwrap();
        let plan = json!({
            "libraries": [{ "name": "Films", "kind": "movies", "path": "Movies" }],
            "media": { "Movies/Sintel (2010)/Sintel (2010).mp4": "films/Sintel (2010) – 1080p.mp4" }
        });
        let demo = demo_in(dir.path(), plan.clone(), Some("https://media.example.com/")).unwrap();
        let folder = demo.folder.clone();
        let film = folder.join("Movies/Sintel (2010)/Sintel (2010).mp4");
        assert_eq!(
            demo.media_url(film.to_str().unwrap()).as_deref(),
            Some("https://media.example.com/films/Sintel%20%282010%29%20%E2%80%93%201080p.mp4")
        );
        // A film the host does not keep, and a file outside the folder, are the server's own to send.
        assert_eq!(demo.media_url(folder.join("Movies/Other/Other.mp4").to_str().unwrap()), None);
        assert_eq!(demo.media_url("/elsewhere/Movies/Sintel (2010)/Sintel (2010).mp4"), None);
        // Without a host, every film is sent by the server.
        let local = demo_in(dir.path(), plan, None).unwrap();
        assert_eq!(local.media_url(film.to_str().unwrap()), None);
        assert_eq!(local.plan.id, "kinoteka-demo");
    }

    #[test]
    fn a_plan_stays_inside_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        let lib = |path: &str, kind: &str| json!({ "libraries": [{ "name": "Films", "kind": kind, "path": path }] });
        assert!(demo_in(dir.path(), lib("Movies", "movies"), None).is_ok());
        for bad in ["../Movies", "/etc", "", "Movies/../../x"] {
            assert!(demo_in(dir.path(), lib(bad, "movies"), None).is_err(), "{bad}");
        }
        assert!(demo_in(dir.path(), lib("Photos", "photos"), None).is_err());
        let media =
            json!({ "libraries": [{ "name": "Films", "kind": "movies", "path": "Movies" }], "media": { "Movies/a.mp4": "../a.mp4" } });
        assert!(demo_in(dir.path(), media, None).is_err());
        assert!(demo_in(dir.path(), lib("Movies", "movies"), Some("ftp://x")).is_err());
        assert!(demo_in(dir.path(), json!({ "libraries": [] }), None).is_err());
    }
}
