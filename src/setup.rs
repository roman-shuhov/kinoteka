//! First-run setup: what the wizard needs to know, and the wizard itself for
//! the console (`kinoteka setup`). The browser has the same wizard; both use
//! the ordinary API of the running server.

use crate::config::Config;
use anyhow::{bail, Context, Result};
use serde::Serialize;
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const KINDS: &[(&str, &str)] = &[("movies", "Movies"), ("shows", "TV shows"), ("photos", "Photos"), ("homevideos", "Home videos")];

pub fn kind_label(kind: &str) -> &'static str {
    KINDS.iter().find(|(k, _)| *k == kind).map(|(_, l)| *l).unwrap_or("Media")
}

/// What a folder probably holds, going by its name.
pub fn kind_for_name(name: &str) -> Option<&'static str> {
    let n: String = name.trim().to_lowercase().chars().map(|c| if matches!(c, '_' | '-' | '.') { ' ' } else { c }).collect();
    Some(match n.as_str() {
        "movies" | "movie" | "films" | "film" | "cinema" | "кино" | "фильмы" | "фильм" | "мультфильмы" | "мультики" => {
            "movies"
        }
        "shows"
        | "tv"
        | "tv shows"
        | "tvshows"
        | "series"
        | "tv series"
        | "serials"
        | "сериалы"
        | "сериал"
        | "мультсериалы"
        | "тв"
        | "тв шоу"
        | "телешоу"
        | "шоу"
        | "передачи" => "shows",
        "photos" | "photo" | "pictures" | "images" | "фото" | "фотографии" | "фотки" | "фотоархив" => "photos",
        "home videos"
        | "homevideos"
        | "home video"
        | "homevideo"
        | "home movies"
        | "family videos"
        | "camera"
        | "домашнее видео"
        | "семейное видео"
        | "семейный архив" => "homevideos",
        _ => return None,
    })
}

/// Names that say "media in here" without saying which kind: a NAS's `video`
/// share holds films as often as home videos. What is inside decides.
fn is_general_media_name(name: &str) -> bool {
    matches!(name.trim().to_lowercase().as_str(), "video" | "videos" | "media" | "multimedia" | "видео" | "медиа")
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Suggestion {
    pub path: String,
    pub kind: &'static str,
    /// How many things are directly inside, to tell a real folder from an empty mount point.
    pub entries: usize,
}

/// Artwork that sits next to films (poster.jpg, fanart.jpg, Heat-poster.jpg) is not a photo collection.
fn is_artwork_name(stem: &str) -> bool {
    const WORDS: &[&str] = &[
        "poster",
        "fanart",
        "backdrop",
        "background",
        "banner",
        "logo",
        "clearart",
        "landscape",
        "thumb",
        "folder",
        "cover",
        "disc",
        "keyart",
    ];
    WORDS.iter().any(|w| stem.contains(w))
}

/// File names a camera or phone gives: IMG_0412, VID_20230702, PXL_2024…, DSC01234, GOPR0001, 2023-07-02 15.04.11.
fn is_camera_name(stem: &str) -> bool {
    const PREFIXES: &[&str] = &["img", "vid", "mvi", "dsc", "pxl", "gopr", "gx", "dji", "mov", "video", "wp"];
    let digits = |s: &str| s.trim_start_matches(['_', '-', ' ']).chars().take_while(char::is_ascii_digit).count();
    // A date in front: 20230702… or 2023-07-02… (a bare year is more likely a film: "2001: A Space Odyssey").
    let b = stem.as_bytes();
    let dashed = b.len() >= 10
        && b[..4].iter().all(u8::is_ascii_digit)
        && matches!(b[4], b'-' | b'_' | b'.')
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[7] == b[4];
    let dated = stem.starts_with("20") && (digits(stem) >= 8 || dashed);
    PREFIXES.iter().any(|p| stem.strip_prefix(p).is_some_and(|rest| digits(rest) >= 3)) || dated
}

/// What a folder with an unhelpful name probably holds, going by the names
/// of the first few hundred things in it and in its sub-folders. `unsure` is
/// the answer when the names say nothing either way.
fn kind_for_contents(dir: &Path, unsure: &'static str) -> &'static str {
    let (mut photos, mut videos, mut episodes, mut camera, mut dated) = (0usize, 0usize, 0usize, 0usize, 0usize);
    let walk = walkdir::WalkDir::new(dir).min_depth(1).max_depth(3).into_iter().filter_entry(|e| {
        // Hidden folders and the artwork folders of other media managers say nothing about the content.
        let name = e.file_name().to_string_lossy().to_lowercase();
        !(name.starts_with('.')
            || crate::scan::names::is_junk_dir(&name)
            || name == "extrafanart"
            || name == "extrathumbs"
            || name == "metadata")
    });
    for entry in walk.flatten().take(400) {
        let path = entry.path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_lowercase();
        let stem = path.file_stem().and_then(|n| n.to_str()).unwrap_or("").to_lowercase();
        let ext = crate::scan::names::ext_of(path);
        if crate::scan::names::is_image_ext(&ext) {
            if !is_artwork_name(&stem) {
                photos += 1;
            }
        } else if crate::scan::names::is_video_ext(&ext) {
            videos += 1;
            // S01E02, in any case and with anything around it.
            let b = name.as_bytes();
            if b.windows(6).any(|w| {
                w[0] == b's'
                    && w[1].is_ascii_digit()
                    && w[2].is_ascii_digit()
                    && w[3] == b'e'
                    && w[4].is_ascii_digit()
                    && w[5].is_ascii_digit()
            }) || crate::scan::names::parse_episode(&stem, false).is_some()
            {
                // …or "2 сезон 5 серия", "Сезон 2. Серия 5", "1x05".
                episodes += 1;
            }
            if is_camera_name(&stem) {
                camera += 1;
            } else {
                // "Heat (1995)", "Heat.1995.1080p", or a file inside a folder named that way: a film.
                let folder = path.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or("");
                if crate::scan::names::parse_movie_name(&stem).year.is_some() || crate::scan::names::parse_movie_name(folder).year.is_some()
                {
                    dated += 1;
                }
            }
        } else if entry.file_type().is_dir() && crate::scan::names::parse_season_dir(&name).is_some() {
            // "Season 2", "Сезон 2", "2 сезон".
            episodes += 1;
        }
    }
    if episodes > 0 {
        "shows"
    } else if photos > videos {
        "photos"
    } else if videos > 0 && camera * 2 >= videos {
        "homevideos"
    } else if videos > 0 && dated * 2 >= videos {
        "movies"
    } else {
        unsure
    }
}

/// The best guess for one folder: its name if that says it, else what is in it.
pub fn kind_guess(dir: &Path) -> &'static str {
    let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
    kind_for_name(name).unwrap_or_else(|| kind_for_contents(dir, "movies"))
}

/// The folders directly inside one, without hidden and housekeeping ones, at most 200.
pub fn subfolders(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| !crate::scan::names::is_junk_dir(&e.file_name().to_string_lossy()))
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .take(200)
        .collect();
    out.sort();
    out
}

/// Looks for media folders in the usual places: external disks, a NAS's
/// shares, home folders. A folder is suggested when its name says what it
/// holds; a folder that holds such folders (a share called `video` with
/// `Movies` and `TV Shows` inside) is suggested piece by piece instead of
/// whole. Everything directly inside `mounted` is suggested whatever it is
/// called: in a container, that is where someone put their media on purpose.
/// Only names are looked at; no file is opened or read.
pub fn suggestions(roots: &[PathBuf], mounted: Option<&Path>, skip: &[PathBuf], existing: &[String]) -> Vec<Suggestion> {
    struct Search<'a> {
        skip: &'a [PathBuf],
        existing: &'a [String],
        found: Vec<Suggestion>,
        /// Folders still allowed to be listed, so a huge or slow tree cannot hold up the wizard.
        budget: usize,
    }
    impl Search<'_> {
        fn offer(&mut self, dir: &Path, kind: Option<&'static str>, unsure: &'static str) {
            let Ok(real) = crate::os::real_path(dir) else { return };
            let path = crate::util::path_str(&real);
            // Not the server's own data, and nothing that overlaps a library or an earlier suggestion.
            let overlaps = |other: &str| real.starts_with(other) || Path::new(other).starts_with(&real);
            if self.skip.iter().any(|s| real.starts_with(s))
                || self.existing.iter().any(|e| overlaps(e))
                || self.found.iter().any(|f| overlaps(&f.path))
            {
                return;
            }
            let entries = std::fs::read_dir(&real).map(|d| d.take(10_000).count()).unwrap_or(0);
            if entries > 0 {
                let kind = kind.unwrap_or_else(|| kind_for_contents(&real, unsure));
                self.found.push(Suggestion { path, kind, entries });
            }
        }

        /// `on_purpose`: someone mounted this folder for the server, so it is media whatever its name.
        fn visit(&mut self, dir: &Path, on_purpose: bool, deeper: usize) {
            let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
            if let Some(kind) = kind_for_name(&name) {
                return self.offer(dir, Some(kind), "movies");
            }
            if self.budget == 0 {
                return;
            }
            self.budget -= 1;
            let inside = subfolders(dir);
            let named = |p: &PathBuf| p.file_name().and_then(|n| n.to_str()).and_then(kind_for_name);
            if inside.iter().any(|p| named(p).is_some()) {
                // A folder of libraries. Mounted on purpose, all of it is offered; found by looking around, only what is named.
                for p in &inside {
                    match named(p) {
                        Some(kind) => self.offer(p, Some(kind), "movies"),
                        None if on_purpose => self.offer(p, None, "movies"),
                        None => {}
                    }
                }
            } else if on_purpose {
                self.offer(dir, None, "movies");
            } else if is_general_media_name(&name) {
                // "Videos" in a home folder is more often the family's than films.
                self.offer(dir, None, "homevideos");
            } else if deeper > 0 {
                for p in &inside {
                    self.visit(p, false, deeper - 1);
                }
            }
        }
    }

    let mut search = Search { skip, existing, found: Vec::new(), budget: 400 };
    for root in roots {
        let on_purpose = mounted == Some(root.as_path());
        for child in subfolders(root) {
            // Two more levels: /mnt/nas/video/Movies, /media/roma/USB/Photos.
            search.visit(&child, on_purpose, 2);
        }
    }
    let mut found = search.found;
    let order = |k: &str| KINDS.iter().position(|(kind, _)| *kind == k).unwrap_or(9);
    found.sort_by(|a, b| (order(a.kind), &a.path).cmp(&(order(b.kind), &b.path)));
    found.truncate(16);
    found
}

pub fn default_roots() -> Vec<PathBuf> {
    let drives = crate::os::drives();
    if !drives.is_empty() {
        return windows_roots(&drives, &|key| std::env::var(key).ok());
    }
    // /home covers ~/Videos and ~/Pictures of every user whose home the server
    // may look into: the search goes two levels down from each root, and
    // folders it is not allowed to open are passed over silently.
    ["/media", "/mnt", "/srv", "/home", "/volume1", "/share", "/storage"].iter().map(PathBuf::from).collect()
}

/// Where films are looked for on Windows: the user's own folder and the shared one (Videos and Pictures are in
/// both), then every drive but the one Windows itself is on, whose top is Windows' own folders.
fn windows_roots(drives: &[String], env: &dyn Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let set = |key: &str| env(key).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let system = set("SystemDrive").unwrap_or_else(|| "C:".to_string());
    let mut roots: Vec<PathBuf> = ["USERPROFILE", "PUBLIC"].iter().filter_map(|key| set(key)).map(PathBuf::from).collect();
    roots.extend(drives.iter().filter(|d| !d.eq_ignore_ascii_case(&system)).map(|d| PathBuf::from(format!("{d}/"))));
    roots
}

/// The address other devices at home reach this machine at: the one it is bound to, or else its main
/// address, which the system says by which one it would use to reach the outside (no packet is sent).
pub fn reachable_ip(bind: SocketAddr) -> IpAddr {
    if bind.ip().is_unspecified() {
        UdpSocket::bind("0.0.0.0:0")
            .and_then(|s| s.connect("192.0.2.1:9").and_then(|_| s.local_addr()))
            .map(|a| a.ip())
            .ok()
            .filter(|ip| !ip.is_unspecified() && !ip.is_loopback())
            .unwrap_or(IpAddr::from([127, 0, 0, 1]))
    } else {
        bind.ip()
    }
}

/// The address to type on another device at home.
pub fn reachable_url(bind: SocketAddr) -> String {
    match reachable_ip(bind) {
        IpAddr::V6(v6) => format!("http://[{v6}]:{}", bind.port()),
        IpAddr::V4(v4) => format!("http://{v4}:{}", bind.port()),
    }
}

/// Setup is offered while nobody has finished or skipped it and the library is still empty.
pub fn needed(db: &crate::db::Db) -> bool {
    if db.setting("setup.done").as_deref() == Some("1") {
        return false;
    }
    let Ok(c) = db.get() else { return false };
    c.query_row("SELECT COUNT(*) FROM libraries", [], |r| r.get::<_, i64>(0)).map(|n| n == 0).unwrap_or(false)
}

/// Everything the wizard shows before it asks anything.
pub fn state(cfg: &Config, db: &crate::db::Db) -> Result<Value> {
    let c = db.get()?;
    let mut stmt = c.prepare("SELECT id, name, kind, paths FROM libraries ORDER BY id")?;
    let libraries: Vec<Value> = stmt
        .query_map([], |r| {
            let paths: Vec<String> = serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default();
            Ok(json!({ "id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "kind": r.get::<_, String>(2)?, "paths": paths }))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let existing: Vec<String> = libraries
        .iter()
        .flat_map(|l| l["paths"].as_array().cloned().unwrap_or_default())
        .filter_map(|p| p.as_str().map(str::to_string))
        .collect();
    let (users, _) = crate::auth::count_users(&c);
    let modes = crate::auth::Modes::load(db);
    Ok(json!({
        "needed": needed(db),
        "server_name": db.setting_or("server.name", crate::config::APP_NAME),
        "libraries": libraries,
        "suggestions": suggestions(
            &default_roots(),
            crate::util::in_container().then_some(Path::new("/media")),
            std::slice::from_ref(&cfg.data_dir),
            &existing
        ),
        "kinds": KINDS.iter().map(|(k, l)| json!({ "kind": k, "label": l })).collect::<Vec<_>>(),
        "tmdb": {
            "own_key": db.setting("tmdb.api_key").is_some_and(|k| !k.trim().is_empty()),
            "builtin_key": cfg.tmdb_key.is_some(),
            // "auto": each title in the language it is named in. Or one language for all, as a tag.
            "language": crate::lang::stored(db),
            "languages": crate::lang::choices_json(&crate::lang::stored(db)),
            // Whether films and shows are looked up without anyone pressing Fetch. Off unless switched on.
            "auto": db.setting_bool("fetch.auto", false),
            "offline": cfg.offline,
        },
        "access": { "outside": modes.outside_str(), "home": modes.home_str(), "accounts": users, "min_password": crate::auth::MIN_PASSWORD },
        "address": reachable_url(cfg.bind),
        // For the wizard's hints when a folder is missing or closed to the server.
        "runs_as": crate::util::whoami(),
        "container": crate::util::in_container(),
    }))
}

// ───────────────────────────── the console wizard ─────────────────────────────

/// A tiny client for the local server.
pub struct Local {
    base: String,
    agent: ureq::Agent,
    token: Option<String>,
}

impl Local {
    pub fn new(bind: SocketAddr) -> Local {
        let host = if bind.ip().is_unspecified() || bind.ip().is_loopback() { "127.0.0.1".to_string() } else { bind.ip().to_string() };
        let host = if host.contains(':') { format!("[{host}]") } else { host };
        Local {
            base: format!("http://{host}:{}/api/v1", bind.port()),
            agent: ureq::AgentBuilder::new().timeout(Duration::from_secs(30)).build(),
            token: None,
        }
    }

    pub fn call(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value> {
        let mut req = self.agent.request(method, &format!("{}{path}", self.base));
        if let Some(t) = &self.token {
            req = req.set("Authorization", &format!("Bearer {t}"));
        }
        let res = match body {
            Some(b) => req.send_json(b),
            None => req.call(),
        };
        match res {
            Ok(r) => Ok(r.into_json().unwrap_or(Value::Null)),
            Err(ureq::Error::Status(code, r)) => {
                let v: Value = r.into_json().unwrap_or(Value::Null);
                let said = v["error"].as_str().unwrap_or("no explanation given");
                if code == 401 || (code == 403 && (v["refused"] == true || v["admin"] == true)) {
                    bail!("the server did not let this in as an admin ({said}). Use the wizard in the browser, or sign in there and change things under Settings");
                }
                bail!("{said}")
            }
            Err(e) => bail!("the server is not answering at {} ({}). Is it running?", self.base, crate::util::net_reason(&e)),
        }
    }

    /// Waits until the server answers, for up to `seconds`.
    pub fn wait(&self, seconds: u64) -> bool {
        for _ in 0..seconds * 5 {
            if self.agent.get(&format!("{}/ping", self.base)).call().is_ok() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        false
    }
}

struct Console<'a> {
    input: &'a mut dyn BufRead,
    out: &'a mut dyn Write,
    /// A person is typing: passwords are read hidden and asked for twice.
    interactive: bool,
}

impl Console<'_> {
    fn say(&mut self, text: &str) {
        let _ = writeln!(self.out, "{text}");
    }
    fn ask(&mut self, question: &str) -> String {
        let _ = write!(self.out, "{question} ");
        let _ = self.out.flush();
        let mut line = String::new();
        let _ = self.input.read_line(&mut line);
        if !self.interactive {
            let _ = writeln!(self.out);
        }
        line.trim().to_string()
    }
    fn yes(&mut self, question: &str, default: bool) -> bool {
        let answer = self.ask(&format!("{question} [{}]", if default { "Y/n" } else { "y/N" })).to_lowercase();
        match answer.as_str() {
            "" => default,
            a => a.starts_with('y') || a.starts_with('д'),
        }
    }
    /// A numbered choice; returns the index picked.
    fn choose(&mut self, question: &str, options: &[&str], default: usize) -> usize {
        for (n, o) in options.iter().enumerate() {
            self.say(&format!("    {}) {o}", n + 1));
        }
        let answer = self.ask(&format!("  {question} [{}]", default + 1));
        answer.parse::<usize>().ok().filter(|n| (1..=options.len()).contains(n)).map(|n| n - 1).unwrap_or(default)
    }
    fn password(&mut self, prompt: &str) -> Result<String> {
        if self.interactive {
            crate::read_password(prompt)
        } else {
            Ok(self.ask(prompt))
        }
    }
}

/// The wizard: folders, details from the internet, access. Every answer has a
/// default, and every step can be skipped with Enter.
pub fn console(api: &mut Local, input: &mut dyn BufRead, out: &mut dyn Write, interactive: bool) -> Result<()> {
    let state = api.call("GET", "/setup", None)?;
    let mut c = Console { input, out, interactive };
    c.say("\nKinoteka setup. Press Enter to take the answer in [brackets]; nothing here is final,\nit can all be changed later under Settings.\n");

    // 1. Folders ────────────────────────────────────────────────────────────
    c.say("1. Your folders");
    c.say("   Kinoteka only reads them. It never moves, renames or deletes your files.");
    let mut picks: Vec<(String, String)> = Vec::new(); // (kind, path)
    for l in state["libraries"].as_array().into_iter().flatten() {
        c.say(&format!(
            "   Already in the library: {} ({})",
            l["name"].as_str().unwrap_or(""),
            l["paths"].as_array().map(|p| p.len()).unwrap_or(0)
        ));
    }
    for s in state["suggestions"].as_array().into_iter().flatten() {
        let (path, kind) = (s["path"].as_str().unwrap_or(""), s["kind"].as_str().unwrap_or("movies"));
        if c.yes(&format!("   Found {path} — add it as {}?", kind_label(kind)), true) {
            picks.push((kind.to_string(), path.to_string()));
        }
    }
    loop {
        let path = c.ask("   Another folder? Type its path, or press Enter to go on:");
        if path.is_empty() {
            break;
        }
        if !Path::new(&path).is_absolute() {
            c.say("   That is not a full path (it should start with /).");
            continue;
        }
        // The server looks, not this console: in a container or under another user they do not see the same folders.
        let looked = api.call("GET", &format!("/fs/browse?path={}", crate::util::url_encode(&path)), None);
        let guess = match &looked {
            Ok(v) => v["kind"].as_str().unwrap_or("movies").to_string(),
            Err(e) => {
                c.say(&format!("   {e}"));
                continue;
            }
        };
        let labels: Vec<&str> = KINDS.iter().map(|(_, l)| *l).collect();
        let kind = KINDS[c.choose("What is in it?", &labels, KINDS.iter().position(|(k, _)| *k == guess.as_str()).unwrap_or(0))].0;
        picks.push((kind.to_string(), path));
    }
    // One library per kind, with all its folders.
    for (kind, label) in KINDS {
        let paths: Vec<&str> = picks.iter().filter(|(k, _)| k == kind).map(|(_, p)| p.as_str()).collect();
        if paths.is_empty() {
            continue;
        }
        match api.call("POST", "/libraries", Some(json!({ "name": label, "kind": kind, "paths": paths }))) {
            Ok(_) => c.say(&format!("   Added {label}: {}. Reading it now.", paths.join(", "))),
            Err(e) => c.say(&format!("   {label} could not be added: {e}")),
        }
    }
    if picks.is_empty() {
        c.say("   No folders added. Add them later under Settings.");
    }

    // 2. Details from the internet ───────────────────────────────────────────
    c.say("\n2. Details from the internet");
    let tmdb = &state["tmdb"];
    if tmdb["offline"] == true {
        c.say("   The server runs in offline mode, so nothing is ever fetched.");
    } else if tmdb["own_key"] == true {
        c.say("   A TMDB key is already saved. The Fetch button on each title is ready.");
    } else {
        c.say("   Descriptions, cast and posters come from your own files. For what is missing, the Fetch");
        c.say("   button on a title gets it from The Movie Database (TMDB), only when you press it.");
        if tmdb["builtin_key"] == true {
            c.say("   This copy comes with a TMDB key, so Fetch works already.");
        }
        let key = c.ask(if tmdb["builtin_key"] == true {
            "   Your own TMDB key instead (Enter to keep the one that came with it):"
        } else {
            "   TMDB API key or read access token (Enter to skip):"
        });
        if !key.is_empty() {
            match api.call("PUT", "/settings", Some(json!({ "tmdb.api_key": key }))) {
                Ok(_) => c.say("   Saved."),
                Err(e) => c.say(&format!("   The key could not be saved: {e}")),
            }
        }
    }

    // 3. Access ──────────────────────────────────────────────────────────────
    c.say("\n3. Who may open it");
    c.say("   As it stands: anyone on the home network can watch and change everything, and");
    c.say("   connections from outside the home network are refused.");
    let min = state["access"]["min_password"].as_u64().unwrap_or(10);
    let mut account = None;
    if state["access"]["accounts"].as_i64().unwrap_or(0) > 0 {
        c.say("   Accounts exist already; manage them under Settings, Access.");
    } else {
        loop {
            let name = c.ask("   Name for an admin account (Enter to do without accounts):");
            if name.is_empty() {
                break;
            }
            let password = c.password(&format!("   Password for {name} (at least {min} characters): "))?;
            match api.call("POST", "/users", Some(json!({ "name": name, "password": password, "role": "admin" }))) {
                Ok(_) => {
                    c.say(&format!("   Added the admin account {name}."));
                    account = Some((name, password));
                    break;
                }
                Err(e) => c.say(&format!("   That did not work: {e}")),
            }
        }
    }
    // Finishing comes before the switches: once sign-in is on, this console is a stranger too.
    api.call("POST", "/setup/finish", None)?;
    if let Some((name, password)) = account {
        let home = c.choose(
            "On the home network:",
            &["Open: no sign-in, everyone can change everything", "Watch freely: sign in only to change things", "Everyone signs in"],
            1,
        );
        let outside =
            c.choose("From outside the home network:", &["Refuse", "Let people in after sign-in (use HTTPS or a VPN in front)"], 0);
        let token = api.call("POST", "/auth/login", Some(json!({ "name": name, "password": password, "token": true })))?;
        api.token = token["token"].as_str().map(str::to_string);
        let (home, outside) = (["open", "watch", "signin"][home], ["off", "signin"][outside]);
        let body = json!({ "home": home, "outside": outside });
        match api.call("PUT", "/access", Some(body)) {
            Ok(_) => c.say("   Saved."),
            Err(e) => c.say(&format!("   The switches could not be changed: {e}")),
        }
        let _ = api.call("POST", "/auth/logout", None);
    }

    c.say(&format!("\nDone. Open {} on a phone, laptop or TV at home.", state["address"].as_str().unwrap_or("the server's address")));
    Ok(())
}

/// `kinoteka setup`: runs the wizard against the server on this machine.
pub fn run(bind: SocketAddr) -> Result<()> {
    use std::io::IsTerminal;
    let mut api = Local::new(bind);
    if !api.wait(3) {
        // An ordinary user cannot read the service's settings, so a port set there is unknown here.
        #[cfg(unix)]
        let (how, hint) = {
            let installed = Path::new(crate::install::UNIT_PATH).exists() && Path::new(crate::install::ENV_PATH).exists();
            let unread = installed && std::fs::read_to_string(crate::install::ENV_PATH).is_err();
            (
                "as a service or a container",
                if unread { ". If the service listens on another port, run this with sudo, or pass --bind" } else { "" },
            )
        };
        #[cfg(windows)]
        let (how, hint) = ("with `kinoteka start`, or by hand", "");
        bail!("no Kinoteka server is answering on port {}. Start it first ({how}), then run this again{hint}", bind.port());
    }
    let stdin = std::io::stdin();
    let interactive = stdin.is_terminal();
    let mut input = stdin.lock();
    console(&mut api, &mut input, &mut std::io::stdout(), interactive).context("setup stopped")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_windows_films_are_looked_for_at_home_and_on_the_other_drives() {
        let env = |key: &str| match key {
            "USERPROFILE" => Some(r"C:\Users\roma".to_string()),
            "PUBLIC" => Some(r"C:\Users\Public".to_string()),
            "SystemDrive" => Some("C:".to_string()),
            _ => None,
        };
        let drives = ["C:".to_string(), "D:".to_string(), "Z:".to_string()];
        let roots = windows_roots(&drives, &env);
        assert_eq!(roots, [r"C:\Users\roma", r"C:\Users\Public", "D:/", "Z:/"].map(PathBuf::from));
        // A machine that says nothing of itself: the drives, without the one Windows is on by custom.
        assert_eq!(windows_roots(&drives, &|_| None), ["D:/", "Z:/"].map(PathBuf::from));
    }

    #[test]
    fn folder_names() {
        for (name, kind) in [("Movies", "movies"), ("films", "movies"), ("TV Shows", "shows"), ("tv-shows", "shows"), ("Series", "shows")] {
            assert_eq!(kind_for_name(name), Some(kind), "{name}");
        }
        for (name, kind) in
            [("Photos", "photos"), ("Pictures", "photos"), ("home_videos", "homevideos"), ("homevideo", "homevideos"), ("Сериалы", "shows")]
        {
            assert_eq!(kind_for_name(name), Some(kind), "{name}");
        }
        // "video" says media, not which kind: what is inside decides.
        for name in ["Documents", "backup", "lost+found", "", "Movies 2", "video", "Videos"] {
            assert_eq!(kind_for_name(name), None, "{name}");
        }
        assert!(is_general_media_name("Video") && is_general_media_name("media") && !is_general_media_name("Movies"));
    }

    #[test]
    fn finds_media_folders_in_the_usual_places() {
        let tmp = tempfile::tempdir().unwrap();
        let r = crate::os::real_path(tmp.path()).unwrap();
        for f in [
            "media/movies/A (2000)/a.mkv",
            "media/shows/B/b.mkv",
            "media/empty-photos/.keep",
            "mnt/disk1/Photos/c.jpg",
            "mnt/disk1/Documents/d.txt",
            "data/movies/x.mkv",
        ] {
            let p = r.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"x").unwrap();
        }
        std::fs::create_dir_all(r.join("media/photos")).unwrap(); // an empty mount point
        let roots = [r.join("media"), r.join("mnt"), r.clone(), r.join("missing")];
        let got = suggestions(&roots, None, &[r.join("data")], &[crate::util::path_str(&r.join("media/shows"))]);
        let seen: Vec<(String, &str)> = got.iter().map(|s| (s.path.replace(&crate::util::path_str(&r), ""), s.kind)).collect();
        // Movies first; the show folder is already a library; the empty photo folder and the data folder are left out.
        assert_eq!(seen, vec![("/media/movies".to_string(), "movies"), ("/mnt/disk1/Photos".to_string(), "photos")]);
        assert_eq!(got[0].entries, 1);
    }

    #[test]
    fn what_was_mounted_into_a_container_is_suggested_whatever_its_name() {
        let tmp = tempfile::tempdir().unwrap();
        let r = crate::os::real_path(tmp.path()).unwrap();
        for f in [
            "media/kino/Stalker (1979)/Stalker.mkv",
            "media/kino/Stalker (1979)/poster.jpg",
            "media/kino/Stalker (1979)/fanart.jpg",
            "media/kino/Stalker (1979)/extrafanart/1.jpg",
            "media/kino/Heat.1995.2160p.mkv",
            "media/kino/Heat.1995.2160p-poster.jpg",
            "media/phone/2023/VID_20230702_101500.mp4",
            "media/phone/2023/IMG_0412.MOV",
            "media/phone/2023/thumbs.jpg",
            "media/tele/Dark/Season 1/Dark.S01E01.mkv",
            "media/2024/trip/IMG_0001.jpg",
            "media/2024/trip/IMG_0002.jpg",
            "media/2024/trip/clip.mp4",
            "media/Movies/A (2000)/a.mkv",
            "mnt/archive/old.mkv",
        ] {
            let p = r.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"x").unwrap();
        }
        let roots = [r.join("media"), r.join("mnt")];
        let got = suggestions(&roots, Some(&r.join("media")), &[], &[]);
        let seen: Vec<(String, &str)> = got.iter().map(|s| (s.path.replace(&crate::util::path_str(&r), ""), s.kind)).collect();
        // Named folders by their name, the others by what is in them; /mnt keeps the name rule.
        assert_eq!(
            seen,
            vec![
                ("/media/Movies".to_string(), "movies"),
                ("/media/kino".to_string(), "movies"),
                ("/media/tele".to_string(), "shows"),
                ("/media/2024".to_string(), "photos"),
                ("/media/phone".to_string(), "homevideos"),
            ]
        );
        // Outside a container nothing changes: only names count.
        let plain = suggestions(&roots, None, &[], &[]);
        assert_eq!(
            plain.iter().map(|s| s.path.replace(&crate::util::path_str(&r), "")).collect::<Vec<_>>(),
            vec!["/media/Movies".to_string()]
        );
    }

    #[test]
    fn a_share_that_holds_libraries_is_offered_piece_by_piece() {
        let tmp = tempfile::tempdir().unwrap();
        let r = crate::os::real_path(tmp.path()).unwrap();
        for f in [
            // A NAS share mounted on the machine, three levels below /mnt.
            "mnt/nas/video/Movies/Heat (1995)/Heat (1995).mkv",
            "mnt/nas/video/TV Shows/Dark/Season 1/Dark.S01E01.mkv",
            "mnt/nas/video/Concerts/Live 2019.mkv",
            "mnt/nas/video/#snapshot/old/Movies/Heat (1995)/Heat (1995).mkv",
            "mnt/nas/video/@eaDir/x/y.jpg",
            // A share with films right inside it.
            "mnt/nas2/video/Stalker (1979)/Stalker (1979).mkv",
            "mnt/nas2/video/Mirror.1975.1080p.mkv",
            // The family's clips in a home folder.
            "home/anna/Videos/VID_20230702_101500.mp4",
            "home/anna/Videos/birthday.mp4",
            // The same share as a container sees it.
            "media/video/Movies/Heat (1995)/Heat (1995).mkv",
            "media/video/TV Shows/Dark/Season 1/Dark.S01E01.mkv",
            "media/video/Concerts/Live 2019.mkv",
        ] {
            let p = r.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, b"x").unwrap();
        }
        let short = |got: &[Suggestion]| got.iter().map(|s| (s.path.replace(&crate::util::path_str(&r), ""), s.kind)).collect::<Vec<_>>();

        // Looking around a machine: what is named is offered, the share itself is not, snapshots are ignored.
        let around = suggestions(&[r.join("mnt"), r.join("home")], None, &[], &[]);
        assert_eq!(
            short(&around),
            vec![
                ("/mnt/nas/video/Movies".to_string(), "movies"),
                ("/mnt/nas2/video".to_string(), "movies"),
                ("/mnt/nas/video/TV Shows".to_string(), "shows"),
                ("/home/anna/Videos".to_string(), "homevideos"),
            ]
        );

        // In a container the share was mounted on purpose: every folder in it is offered.
        let inside = suggestions(&[r.join("media")], Some(&r.join("media")), &[], &[]);
        assert_eq!(
            short(&inside),
            vec![
                ("/media/video/Concerts".to_string(), "movies"),
                ("/media/video/Movies".to_string(), "movies"),
                ("/media/video/TV Shows".to_string(), "shows"),
            ]
        );

        // What is already a library is not offered again, and neither is a folder around or inside it.
        let movies = crate::util::path_str(&r.join("media/video/Movies"));
        let rest = suggestions(&[r.join("media")], Some(&r.join("media")), &[], &[movies]);
        assert_eq!(short(&rest), vec![("/media/video/Concerts".to_string(), "movies"), ("/media/video/TV Shows".to_string(), "shows")]);
        let whole = crate::util::path_str(&r.join("media/video"));
        assert!(suggestions(&[r.join("media")], Some(&r.join("media")), &[], &[whole]).is_empty());
    }

    #[test]
    fn names_that_give_a_folder_away() {
        for stem in ["poster", "fanart", "heat.1995-poster", "season01-banner", "folder", "movie-thumb"] {
            assert!(is_artwork_name(stem), "{stem}");
        }
        for stem in ["img_0412", "beach", "2023-07-02 15.04.11"] {
            assert!(!is_artwork_name(stem), "{stem}");
        }
        for stem in [
            "img_0412",
            "vid_20230702_101500",
            "pxl_20240101_120000000",
            "dsc01234",
            "gopr0001",
            "20230702_150411",
            "2023-07-02 15.04.11",
            "mvi_1234",
        ] {
            assert!(is_camera_name(stem), "{stem}");
        }
        for stem in ["stalker", "heat.1995.2160p", "movie", "video essay", "2001 a space odyssey (1968)", "img"] {
            assert!(!is_camera_name(stem), "{stem}");
        }
    }

    #[test]
    fn address_for_other_devices() {
        assert_eq!(reachable_url("192.168.2.10:8321".parse().unwrap()), "http://192.168.2.10:8321");
        assert_eq!(reachable_url("[fd00::10]:8321".parse().unwrap()), "http://[fd00::10]:8321");
        assert!(reachable_url("0.0.0.0:8321".parse().unwrap()).ends_with(":8321"));
    }
}
