//! Films and shows kept with a storage service, as folders of a library.
//!
//! The owner connects an account once, in Settings (web only): Dropbox first. A folder of it is then given to a
//! library like a folder on a disk, written `cloud:<source>/<folder>`. What is in it is listed by the service,
//! named and fetched like everything else, and mixed into the same lists. Nothing is downloaded to be found: a
//! scan reads the listing, and a title's details are read by ffprobe through the server itself (`/cloud-read/…`),
//! which passes the ranges asked for on to the service. A film plays the same way, through the server: what a
//! player asks `/files/{id}/stream` for is asked of the service, range by range, and is converted here where the
//! device needs that.
//!
//! What is kept of an account is what reading takes: the app's key and a refresh token, in the database, which the
//! server's user alone reads. Neither is sent to a client, and neither is logged.
//!
//! Nothing here is contacted until a source is connected, and never in offline mode: then a source's titles stay
//! in their lists, and say why they do not play.

pub mod dropbox;

use crate::config::Config;
use crate::db::Db;
use crate::error::{AppError, Result};
use crate::util::{now, path_str};
use rusqlite::{params, OptionalExtension};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Read;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// What a path kept with a storage service begins with: `cloud:3/Films/Solaris (1972)/Solaris.mkv`. No folder on
/// any disk is written so, on any system.
pub const PREFIX: &str = "cloud:";
/// The most of a small file read whole into memory: a description beside a film, a subtitle.
pub const SMALL: u64 = 16 * 1024 * 1024;
/// A sign-in begun and not finished is forgotten after this long.
const SIGN_IN_FOR: i64 = 30 * 60;
/// A token is asked for again this long before it ends.
const TOKEN_MARGIN: i64 = 5 * 60;

/// Whether a path names something kept with a storage service.
pub fn is_cloud(path: &Path) -> bool {
    path.to_str().is_some_and(is_cloud_str)
}

pub fn is_cloud_str(path: &str) -> bool {
    path.starts_with(PREFIX)
}

/// The source and the folder in it that a library's folder names: `cloud:3/Films/Old` is source 3, `Films/Old`;
/// `cloud:3` is all of source 3.
pub fn parse(path: &str) -> Option<(i64, String)> {
    let rest = path.strip_prefix(PREFIX)?;
    let (id, folder) = rest.split_once('/').unwrap_or((rest, ""));
    let id: i64 = id.parse().ok().filter(|id| *id > 0)?;
    Some((id, tidy(folder)))
}

/// A folder of a source, as a library keeps it.
pub fn pseudo(source: i64, folder: &str) -> String {
    let folder = tidy(folder);
    if folder.is_empty() {
        format!("{PREFIX}{source}")
    } else {
        format!("{PREFIX}{source}/{folder}")
    }
}

/// A folder inside a service as it is kept here: its parts with one "/" between them, none at either end, and
/// nothing that climbs out of it.
fn tidy(folder: &str) -> String {
    folder.split(['/', '\\']).map(str::trim).filter(|part| !part.is_empty() && *part != "." && *part != "..").collect::<Vec<_>>().join("/")
}

/// Whether a name can be a part of a path here: a service may allow what no disk does.
fn usable(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '\0'])
}

// ───────────────────────────── what a service is asked ─────────────────────────────

/// A file or a folder as a service lists it. `key` is what the service tells it from its neighbours by, `parent`
/// the key of the folder it is in (empty: the folder that was listed), `id` what it is read by.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Remote {
    pub parent: String,
    pub key: String,
    pub name: String,
    pub dir: bool,
    pub id: String,
    pub size: u64,
    pub mtime: i64,
}

/// Everything under a folder, and where to ask from to learn what changed since.
#[derive(Debug, Default)]
pub struct Listed {
    pub entries: Vec<Remote>,
    pub cursor: Option<String>,
}

/// A token good until `until`.
#[derive(Debug, Clone)]
pub struct Token {
    pub access: String,
    pub until: i64,
}

/// A file, or a range of it, as the service answered: `status` 200, 206 or 416; anything else is an error already.
pub struct Opened {
    pub status: u16,
    pub length: Option<u64>,
    pub range: Option<String>,
    pub reader: Box<dyn Read + Send>,
}

/// What a stored file was when its folder was last listed: what is made from it is kept by this.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stamp {
    pub size: u64,
    pub mtime: i64,
}

/// A sign-in under way: the page the owner is sent to, and what finishing it takes.
pub struct Begun {
    pub url: String,
    pub kept: Value,
}

/// An account connected: what reading it takes from now on (never sent anywhere but to the service), and whose it
/// is, as the service names them.
pub struct Connected {
    pub auth: Value,
    pub account: Option<String>,
    pub name: String,
}

/// What a storage service does for the library. Every call waits for the service: none is made on a thread that
/// answers requests.
pub trait Service: Send + Sync {
    fn begin(&self, app_key: &str) -> Result<Begun>;
    fn finish(&self, app_key: &str, kept: &Value, code: &str) -> Result<Connected>;
    fn token(&self, auth: &Value) -> Result<Token>;
    /// Everything under `folder` (its parts joined by "/", empty for all of the account), folders included.
    fn list(&self, token: &str, folder: &str) -> Result<Listed>;
    /// Whether anything under a folder has changed since its listing gave `cursor`.
    fn changed(&self, token: &str, cursor: &str) -> Result<bool>;
    /// The folders right inside `folder`, by name.
    fn folders(&self, token: &str, folder: &str) -> Result<Vec<String>>;
    fn open(&self, token: &str, id: &str, range: Option<&str>) -> Result<Opened>;
}

/// The services there are, by the name a source is kept under, and what each is called.
pub const SERVICES: [(&str, &str); 1] = [("dropbox", "Dropbox")];

pub fn service_name(kind: &str) -> &'static str {
    SERVICES.iter().find(|(k, _)| *k == kind).map_or("a storage service", |(_, name)| name)
}

// ───────────────────────────── a listing, as the scanner walks it ─────────────────────────────

/// What a folder holds: its folders (each by its path and its name) and its files (path, size, when changed).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Dir {
    pub dirs: Vec<(PathBuf, String)>,
    pub files: Vec<(PathBuf, u64, i64)>,
}

/// The folders of storage services a scan walks, each by its path, as the services listed them a moment ago.
#[derive(Default)]
pub struct Tree {
    dirs: HashMap<PathBuf, Dir>,
    /// What each file is read by: its source, and the service's own name for it.
    files: HashMap<PathBuf, (i64, String)>,
    reader: Option<Arc<Cloud>>,
}

impl Tree {
    /// A listing as a tree under `root` (`cloud:3/Films`). An entry whose folder the listing does not have, or
    /// whose name cannot be a part of a path, is left out, and counted.
    pub fn of(root: &str, source: i64, listed: &Listed) -> (Tree, usize) {
        let mut tree = Tree::default();
        // A listing taken while things change there can name a thing twice: the later word stands.
        let mut last: HashMap<&str, usize> = HashMap::new();
        for (n, entry) in listed.entries.iter().enumerate() {
            last.insert(entry.key.as_str(), n);
        }
        let mut inside: HashMap<&str, Vec<&Remote>> = HashMap::new();
        for (n, entry) in listed.entries.iter().enumerate() {
            if last.get(entry.key.as_str()) == Some(&n) {
                inside.entry(entry.parent.as_str()).or_default().push(entry);
            }
        }
        let mut left_out = 0;
        let mut seen = 0;
        let mut todo: Vec<(String, PathBuf)> = vec![(String::new(), PathBuf::from(root))];
        while let Some((key, path)) = todo.pop() {
            let mut dir = Dir::default();
            for entry in inside.get(key.as_str()).map(Vec::as_slice).unwrap_or_default() {
                seen += 1;
                if !usable(&entry.name) {
                    left_out += 1;
                    continue;
                }
                let at = path.join(&entry.name);
                if entry.dir {
                    dir.dirs.push((at.clone(), entry.name.clone()));
                    todo.push((entry.key.clone(), at));
                } else {
                    tree.files.insert(at.clone(), (source, entry.id.clone()));
                    dir.files.push((at, entry.size, entry.mtime));
                }
            }
            tree.dirs.insert(path, dir);
        }
        // What hangs under a folder that was never listed is nowhere in the tree.
        left_out += last.len().saturating_sub(seen);
        (tree, left_out)
    }

    pub fn dir(&self, path: &Path) -> Option<&Dir> {
        self.dirs.get(path)
    }

    /// How many files it has.
    pub fn count(&self) -> usize {
        self.files.len()
    }

    pub fn join(&mut self, other: Tree) {
        self.dirs.extend(other.dirs);
        self.files.extend(other.files);
        self.reader = self.reader.take().or(other.reader);
    }

    /// A small file of it, whole: a description beside a film. Nothing where it is not there, is larger than
    /// `most`, or the service does not give it.
    pub fn bytes(&self, path: &Path, most: u64) -> Option<Vec<u8>> {
        let (source, id) = self.files.get(path)?;
        let cloud = self.reader.as_ref()?;
        cloud.bytes_of(*source, id, most).ok()
    }
}

// ───────────────────────────── the sources ─────────────────────────────

struct SignIn {
    service: String,
    app_key: String,
    kept: Value,
    at: i64,
}

/// The storage accounts the owner connected, and what reading them takes.
pub struct Cloud {
    db: Arc<Db>,
    cfg: Config,
    tokens: Mutex<HashMap<i64, Token>>,
    signing_in: Mutex<HashMap<String, SignIn>>,
    /// What lets ffmpeg and ffprobe, started by this server, read a file through it.
    secret: String,
}

/// Where the server reads a stored file through itself, with what lets it in: set once, at the start.
static RELAY: OnceLock<String> = OnceLock::new();

/// How ffmpeg and ffprobe are given a file kept with a storage service: the options that go before it, and its
/// address on this server. Nothing for a file on a disk, and nothing before the server has started.
pub fn input(path: &Path) -> Option<(Vec<String>, String)> {
    let text = path.to_str().filter(|p| is_cloud_str(p))?;
    let base = RELAY.get()?;
    let mut args: Vec<String> =
        ["-protocol_whitelist", "http,tcp", "-rw_timeout", "60000000", "-reconnect", "1", "-reconnect_on_network_error", "1"]
            .iter()
            .map(|s| s.to_string())
            .collect();
    args.extend(["-reconnect_delay_max".to_string(), "5".to_string()]);
    Some((args, format!("{base}{}", address_of(text))))
}

/// A path as the last part of an address: each part of it escaped, its "/" kept, so that what reads the address
/// still sees the file's name and what kind of file it is.
fn address_of(path: &str) -> String {
    path.split('/').map(crate::util::url_encode).collect::<Vec<_>>().join("/")
}

impl Cloud {
    pub fn new(db: Arc<Db>, cfg: Config) -> Arc<Cloud> {
        let secret = crate::util::random_hex(16);
        // The first server of a process says where its files are read: there is one, but for tests.
        let _ = RELAY.set(format!("{}/cloud-read/{secret}/", cfg.local_url()));
        Arc::new(Cloud { db, cfg, tokens: Mutex::default(), signing_in: Mutex::default(), secret })
    }

    fn service(&self, kind: &str) -> Result<Box<dyn Service>> {
        match kind {
            "dropbox" => Ok(Box::new(dropbox::Dropbox::new(&self.cfg))),
            other => Err(AppError::bad(format!("\"{other}\" is not a storage service Kinoteka knows"))),
        }
    }

    fn online(&self) -> Result<()> {
        if self.cfg.offline {
            return Err(AppError::Forbidden("the server runs in offline mode, so no storage service is contacted".into()));
        }
        if self.cfg.demo.is_some() {
            return Err(AppError::Forbidden("a demo connects no storage service".into()));
        }
        Ok(())
    }

    /// Whether a read through the server is let in: by what only this server's own programs were told, from this
    /// machine.
    pub fn admits(&self, secret: &str, peer: IpAddr) -> bool {
        let peer = match peer {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(peer, IpAddr::V4),
            v4 => v4,
        };
        let same = secret.len() == self.secret.len() && secret.bytes().zip(self.secret.bytes()).fold(0, |acc, (a, b)| acc | (a ^ b)) == 0;
        same && (peer.is_loopback() || peer == self.cfg.bind.ip())
    }

    // ── connecting ──

    /// The sources, as the owner's page lists them: nothing of what reading them takes.
    pub fn sources(&self) -> Result<Vec<Value>> {
        let conn = self.db.get()?;
        let mut folders: HashMap<i64, Vec<Value>> = HashMap::new();
        let mut libs = conn.prepare("SELECT id, name, kind, paths FROM libraries ORDER BY id")?;
        let rows =
            libs.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?)))?;
        for (id, name, kind, paths) in rows.flatten() {
            for path in serde_json::from_str::<Vec<String>>(&paths).unwrap_or_default() {
                if let Some((source, folder)) = parse(&path) {
                    // How many films, or episodes, this library has from there.
                    let films: i64 = conn.query_row(
                        "SELECT COUNT(*) FROM files f JOIN items i ON i.id=f.item_id
                          WHERE i.library_id=?1 AND f.role='main' AND substr(f.path, 1, ?2)=?3",
                        params![id, path.chars().count() as i64 + 1, format!("{path}/")],
                        |r| r.get(0),
                    )?;
                    folders.entry(source).or_default().push(json!({
                        "library": id, "library_name": name, "kind": kind, "path": path, "folder": folder, "films": films,
                    }));
                }
            }
        }
        let mut stmt =
            conn.prepare("SELECT id, service, name, account, state, note, created_at, listed_at FROM cloud_sources ORDER BY id")?;
        let rows = stmt.query_map([], |r| {
            let (id, service): (i64, String) = (r.get(0)?, r.get(1)?);
            Ok(json!({
                "id": id,
                "service": service,
                "service_name": service_name(&service),
                "name": r.get::<_, String>(2)?,
                "account": r.get::<_, Option<String>>(3)?,
                "state": r.get::<_, String>(4)?,
                "note": r.get::<_, Option<String>>(5)?,
                "created_at": r.get::<_, i64>(6)?,
                "listed_at": r.get::<_, Option<i64>>(7)?,
                "folders": folders.remove(&id).unwrap_or_default(),
            }))
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// The key of an app at a service that came with this copy, where one did.
    fn own_key(&self, service: &str) -> Option<&str> {
        match service {
            "dropbox" => self.cfg.dropbox_key.as_deref(),
            _ => None,
        }
    }

    /// Whether a service can be signed in to without the owner making an app of their own there.
    pub fn has_key(&self, service: &str) -> bool {
        self.own_key(service).is_some()
    }

    /// Begins a sign-in: the page of the service to open, and the name this sign-in is finished under. With no
    /// key given, the one that came with this copy is used.
    pub fn begin(&self, service: &str, app_key: &str) -> Result<Value> {
        self.online()?;
        let app_key = match app_key.trim() {
            "" => self.own_key(service).ok_or_else(|| AppError::bad("the key of your app at the service is needed"))?,
            typed => typed,
        };
        if app_key.len() > 200 || !app_key.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) {
            return Err(AppError::bad(
                "that does not look like an app key: it is letters and digits, as the service's page for your app shows it",
            ));
        }
        let begun = self.service(service)?.begin(app_key)?;
        let id = crate::util::random_hex(12);
        let mut all = self.signing_in.lock().unwrap();
        all.retain(|_, s| now() - s.at < SIGN_IN_FOR);
        all.insert(id.clone(), SignIn { service: service.to_string(), app_key: app_key.to_string(), kept: begun.kept, at: now() });
        Ok(json!({ "id": id, "url": begun.url, "service": service, "service_name": service_name(service) }))
    }

    /// Finishes a sign-in with the code the service showed the owner: the account is a source from now on.
    pub fn finish(&self, id: &str, code: &str) -> Result<Value> {
        self.online()?;
        let code = code.trim();
        if code.is_empty() || code.len() > 2000 || code.chars().any(char::is_whitespace) {
            return Err(AppError::bad("paste the code the service showed, all of it and nothing else"));
        }
        let sign_in = self
            .signing_in
            .lock()
            .unwrap()
            .remove(id)
            .filter(|s| now() - s.at < SIGN_IN_FOR)
            .ok_or_else(|| AppError::bad("this sign-in was begun too long ago: begin it again"))?;
        let service = self.service(&sign_in.service)?;
        let mut connected = match service.finish(&sign_in.app_key, &sign_in.kept, code) {
            Ok(connected) => connected,
            Err(e) => {
                // A code mistyped, or grown old, does not end the sign-in: the next one the service's page shows is
                // tried with it. (What proves the sign-in is the server's alone, so a code cannot be guessed at.)
                self.signing_in.lock().unwrap().insert(id.to_string(), sign_in);
                return Err(e);
            }
        };
        connected.auth["app_key"] = json!(sign_in.app_key);
        let conn = self.db.get()?;
        // The same account connected again is the same source, with what reads it made new.
        let known: Option<i64> = match &connected.account {
            Some(account) => conn
                .query_row("SELECT id FROM cloud_sources WHERE service=?1 AND account=?2", params![sign_in.service, account], |r| r.get(0))
                .optional()?,
            None => None,
        };
        let source = match known {
            Some(source) => {
                conn.execute(
                    "UPDATE cloud_sources SET auth=?1, name=?2, state='ok', note=NULL WHERE id=?3",
                    params![connected.auth.to_string(), connected.name, source],
                )?;
                source
            }
            None => {
                conn.execute(
                    "INSERT INTO cloud_sources(service, name, account, auth, created_at) VALUES(?1, ?2, ?3, ?4, ?5)",
                    params![sign_in.service, connected.name, connected.account, connected.auth.to_string(), now()],
                )?;
                conn.last_insert_rowid()
            }
        };
        self.tokens.lock().unwrap().remove(&source);
        tracing::info!("storage: {} connected as source {source} ({})", service_name(&sign_in.service), connected.name);
        Ok(
            json!({ "id": source, "service": sign_in.service, "name": connected.name, "account": connected.account, "again": known.is_some() }),
        )
    }

    /// Takes a source away: its folders leave the libraries that had them, whose next scan lets their titles go.
    /// Says which libraries those are.
    pub fn remove(&self, source: i64) -> Result<Vec<i64>> {
        let mut conn = self.db.get()?;
        let tx = conn.transaction()?;
        let libraries: Vec<(i64, String)> = {
            let mut stmt = tx.prepare("SELECT id, paths FROM libraries")?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let mut changed = Vec::new();
        for (library, paths) in libraries {
            let paths: Vec<String> = serde_json::from_str(&paths).unwrap_or_default();
            let kept: Vec<&String> = paths.iter().filter(|p| parse(p).is_none_or(|(s, _)| s != source)).collect();
            if kept.len() != paths.len() {
                tx.execute("UPDATE libraries SET paths=?1 WHERE id=?2", params![serde_json::to_string(&kept)?, library])?;
                changed.push(library);
            }
        }
        let gone = tx.execute("DELETE FROM cloud_sources WHERE id=?1", [source])?;
        tx.execute("DELETE FROM cloud_folders WHERE source_id=?1", [source])?;
        tx.commit()?;
        if gone == 0 {
            return Err(AppError::not_found("no such source"));
        }
        self.tokens.lock().unwrap().remove(&source);
        Ok(changed)
    }

    // ── reading ──

    fn source_auth(&self, source: i64) -> Result<(String, Value)> {
        let row: Option<(String, String)> = self
            .db
            .get()?
            .query_row("SELECT service, auth FROM cloud_sources WHERE id=?1", [source], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        let (service, auth) = row.ok_or_else(|| AppError::not_found("the storage account this is kept with is no longer connected"))?;
        Ok((service, serde_json::from_str(&auth).unwrap_or(Value::Null)))
    }

    /// The service a source is with, and a token for it that lasts a while yet.
    fn reach(&self, source: i64) -> Result<(Box<dyn Service>, String)> {
        self.online()?;
        let (kind, auth) = self.source_auth(source)?;
        let service = self.service(&kind)?;
        if let Some(token) = self.tokens.lock().unwrap().get(&source).filter(|t| t.until - now() > TOKEN_MARGIN) {
            return Ok((service, token.access.clone()));
        }
        match service.token(&auth) {
            Ok(token) => {
                let access = token.access.clone();
                self.tokens.lock().unwrap().insert(source, token);
                self.say(source, "ok", None);
                Ok((service, access))
            }
            Err(e) => {
                // Refused outright (taken back at the service, the app removed): the owner connects it again.
                if matches!(e, AppError::Forbidden(_)) {
                    self.say(source, "refused", Some(&e.message()));
                }
                Err(e)
            }
        }
    }

    /// Whether a source is one the service has not refused: a refused one waits for its owner.
    fn lets_in(&self, source: i64) -> bool {
        self.db.get().ok().is_some_and(|c| {
            c.query_row("SELECT state='ok' FROM cloud_sources WHERE id=?1", [source], |r| r.get::<_, bool>(0)).unwrap_or(false)
        })
    }

    /// What the owner's page says of a source: that it reads, or why it does not.
    fn say(&self, source: i64, state: &str, note: Option<&str>) {
        if let Ok(conn) = self.db.get() {
            let _ = conn.execute(
                "UPDATE cloud_sources SET state=?1, note=?2 WHERE id=?3 AND (state<>?1 OR note IS NOT ?2)",
                params![state, note, source],
            );
        }
    }

    /// The folders right inside a folder of a source, for choosing one.
    pub fn folders(&self, source: i64, folder: &str) -> Result<Value> {
        let folder = tidy(folder);
        let (service, token) = self.reach(source)?;
        let mut dirs = service.folders(&token, &folder)?;
        dirs.retain(|name| usable(name) && !name.starts_with('.'));
        dirs.sort_by_key(|name| name.to_lowercase());
        let parent = if folder.is_empty() { Value::Null } else { json!(folder.rsplit_once('/').map_or("", |(above, _)| above)) };
        Ok(json!({ "source": source, "folder": folder, "path": pseudo(source, &folder), "parent": parent, "dirs": dirs }))
    }

    /// Lists a library's folder for a scan: the tree to walk, with how many entries had to be left out. What
    /// each file is read by is written down, for playing it later, and where to ask from for what changes.
    pub fn list(self: &Arc<Self>, root: &str) -> Result<(Tree, usize)> {
        let (source, folder) = parse(root).ok_or_else(|| AppError::bad("not a folder of a storage service"))?;
        let (service, token) = self.reach(source)?;
        let listed = service.list(&token, &folder)?;
        let (mut tree, left_out) = Tree::of(root, source, &listed);
        tree.reader = Some(self.clone());
        let mut conn = self.db.get()?;
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM cloud_files WHERE source_id=?1 AND (path=?2 OR substr(path, 1, ?3)=?4)",
            params![source, root, root.chars().count() as i64 + 1, format!("{root}/")],
        )?;
        {
            let mut insert =
                tx.prepare("INSERT OR REPLACE INTO cloud_files(path, source_id, remote, size, mtime) VALUES(?1, ?2, ?3, ?4, ?5)")?;
            for dir in tree.dirs.values() {
                for (path, size, mtime) in &dir.files {
                    let id = tree.files.get(path).map(|(_, id)| id.as_str()).unwrap_or_default();
                    insert.execute(params![path_str(path), source, id, *size as i64, mtime])?;
                }
            }
        }
        tx.execute(
            "INSERT INTO cloud_folders(path, source_id, cursor, listed_at) VALUES(?1, ?2, ?3, ?4)
             ON CONFLICT(path) DO UPDATE SET source_id=excluded.source_id, cursor=excluded.cursor, listed_at=excluded.listed_at",
            params![root, source, listed.cursor, now()],
        )?;
        tx.execute("UPDATE cloud_sources SET listed_at=?1 WHERE id=?2", params![now(), source])?;
        tx.commit()?;
        Ok((tree, left_out))
    }

    /// The libraries with a folder at a storage service where something changed since it was last listed, or
    /// that could not be listed yet (while its account is one the service still lets in). A service that cannot be
    /// asked now says nothing: its folders wait for the next time.
    pub fn changed(&self) -> Vec<i64> {
        if self.online().is_err() {
            return Vec::new();
        }
        let folders: Vec<(i64, String)> = (|| -> Result<Vec<(i64, String)>> {
            let conn = self.db.get()?;
            let mut stmt = conn.prepare("SELECT id, paths FROM libraries")?;
            let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
            let mut out = Vec::new();
            for (library, paths) in rows.flatten() {
                for path in serde_json::from_str::<Vec<String>>(&paths).unwrap_or_default() {
                    if is_cloud_str(&path) {
                        out.push((library, path));
                    }
                }
            }
            Ok(out)
        })()
        .unwrap_or_default();
        let mut libraries = Vec::new();
        for (library, path) in folders {
            if libraries.contains(&library) {
                continue;
            }
            let Some((source, _)) = parse(&path) else { continue };
            let cursor: Option<String> = self
                .db
                .get()
                .ok()
                .and_then(|c| {
                    c.query_row("SELECT cursor FROM cloud_folders WHERE path=?1", [&path], |r| r.get(0)).optional().ok().flatten()
                })
                .flatten();
            let changed = match cursor {
                None => self.lets_in(source),
                Some(cursor) => match self.reach(source).and_then(|(service, token)| service.changed(&token, &cursor)) {
                    Ok(changed) => changed,
                    Err(e) => {
                        tracing::debug!("storage: {path} could not be asked what changed: {}", e.message());
                        false
                    }
                },
            };
            if changed {
                libraries.push(library);
            }
        }
        libraries
    }

    /// What a stored file is read by: its source and the service's name for it; and what it was when last listed.
    fn known(&self, path: &str) -> Result<(i64, String, Stamp)> {
        let row: Option<(i64, String, i64, i64)> = self
            .db
            .get()?
            .query_row("SELECT source_id, remote, size, mtime FROM cloud_files WHERE path=?1", [path], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .optional()?;
        let (source, id, size, mtime) =
            row.ok_or_else(|| AppError::not_found("the storage service no longer lists this file: scan its library again"))?;
        Ok((source, id, Stamp { size: size.max(0) as u64, mtime }))
    }

    /// How large a stored file is and when it last changed, as it was listed.
    pub fn stamp(&self, path: &str) -> Result<Stamp> {
        Ok(self.known(path)?.2)
    }

    /// Opens a stored file at its service, the whole of it or the range asked for. A token the service no longer
    /// takes is asked for again, once.
    pub fn open(&self, path: &str, range: Option<&str>) -> Result<Opened> {
        let (source, id, _) = self.known(path)?;
        self.open_at(source, &id, range)
    }

    fn open_at(&self, source: i64, id: &str, range: Option<&str>) -> Result<Opened> {
        let (service, token) = self.reach(source)?;
        match service.open(&token, id, range) {
            Err(AppError::Unauthorized(_)) => {
                self.tokens.lock().unwrap().remove(&source);
                let (service, token) = self.reach(source)?;
                service.open(&token, id, range).map_err(|e| match e {
                    AppError::Unauthorized(_) => {
                        AppError::unavailable("the storage service refused the server: connect the account again in Settings")
                    }
                    other => other,
                })
            }
            other => other,
        }
    }

    fn bytes_of(&self, source: i64, id: &str, most: u64) -> Result<Vec<u8>> {
        let opened = self.open_at(source, id, None)?;
        if opened.length.is_some_and(|n| n > most) {
            return Err(AppError::bad("the file is too large to read whole"));
        }
        let mut bytes = Vec::new();
        opened
            .reader
            .take(most + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| AppError::unavailable(format!("the storage service stopped answering ({e})")))?;
        if bytes.len() as u64 > most {
            return Err(AppError::bad("the file is too large to read whole"));
        }
        Ok(bytes)
    }

    /// A small stored file, whole: a subtitle beside a film.
    pub fn bytes(&self, path: &str, most: u64) -> Result<Vec<u8>> {
        let (source, id, stamp) = self.known(path)?;
        if stamp.size > most {
            return Err(AppError::bad("the file is too large to read whole"));
        }
        self.bytes_of(source, &id, most)
    }
}

/// `files.path` of a title's film, told apart by where it is kept: the SQL that gives the storage service a title
/// comes from (`dropbox`), or nothing for a title on the server's own disks, and for one only partly at a service.
/// `files` is the SQL that picks the files to look at, as a condition on `f`.
pub fn service_sql(files: &str) -> String {
    format!(
        "(SELECT CASE WHEN COUNT(*)>0 AND COUNT(*)=COUNT(cs.id) AND MIN(cs.service)=MAX(cs.service) THEN MIN(cs.service) END
            FROM files f LEFT JOIN cloud_files cf ON cf.path=f.path LEFT JOIN cloud_sources cs ON cs.id=cf.source_id
           WHERE f.role='main' AND {files})"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_librarys_folder_at_a_service() {
        assert_eq!(parse("cloud:3/Films/Old"), Some((3, "Films/Old".to_string())));
        assert_eq!(parse("cloud:3"), Some((3, String::new())));
        assert_eq!(parse("cloud:3/"), Some((3, String::new())));
        assert_eq!(parse("cloud:12//Films//"), Some((12, "Films".to_string())));
        // Nothing climbs out of the account, and nothing else is a source.
        assert_eq!(parse("cloud:3/../Films/./Old"), Some((3, "Films/Old".to_string())));
        for not in ["/mnt/films", "cloud:", "cloud:x/Films", "cloud:0/Films", "cloud:-1", "C:/Films", "clouds:3/Films"] {
            assert_eq!(parse(not), None, "{not}");
        }
        assert_eq!(pseudo(3, "/Films/Old/"), "cloud:3/Films/Old");
        assert_eq!(pseudo(3, ""), "cloud:3");
        assert!(is_cloud(Path::new("cloud:3/Films/a.mkv")) && !is_cloud(Path::new("/mnt/cloud:3/a.mkv")));
    }

    fn file(parent: &str, key: &str, name: &str, size: u64) -> Remote {
        Remote { parent: parent.into(), key: key.into(), name: name.into(), dir: false, id: format!("id:{key}"), size, mtime: 7 }
    }

    fn folder(parent: &str, key: &str, name: &str) -> Remote {
        Remote { parent: parent.into(), key: key.into(), name: name.into(), dir: true, id: format!("id:{key}"), ..Default::default() }
    }

    #[test]
    fn a_listing_becomes_a_tree_the_scanner_walks() {
        let listed = Listed {
            entries: vec![
                // A file may be listed before the folder it is in.
                file("solaris (1972)", "solaris (1972)/solaris.mkv", "Solaris.mkv", 10),
                folder("", "solaris (1972)", "Solaris (1972)"),
                file("", "stalker.mkv", "Stalker.mkv", 20),
                folder("solaris (1972)", "solaris (1972)/extras", "Extras"),
                file("solaris (1972)/extras", "solaris (1972)/extras/making.mp4", "Making.mp4", 5),
                // What no path can hold, and what hangs nowhere.
                file("", "a/b", "a/b.mkv", 1),
                file("gone", "gone/lost.mkv", "Lost.mkv", 1),
                // Named a second time, as a listing taken while a file was replaced does: the later word stands.
                file("", "stalker.mkv", "Stalker.mkv", 25),
                folder("", "solaris (1972)", "Solaris (1972)"),
            ],
            cursor: Some("c1".into()),
        };
        let (tree, left_out) = Tree::of("cloud:3/Films", 3, &listed);
        assert_eq!(left_out, 2);
        assert_eq!(tree.count(), 3);
        let root = tree.dir(Path::new("cloud:3/Films")).unwrap();
        assert_eq!(root.dirs, vec![(PathBuf::from("cloud:3/Films/Solaris (1972)"), "Solaris (1972)".to_string())]);
        assert_eq!(root.files, vec![(PathBuf::from("cloud:3/Films/Stalker.mkv"), 25, 7)]);
        let film = tree.dir(Path::new("cloud:3/Films/Solaris (1972)")).unwrap();
        assert_eq!(film.files, vec![(PathBuf::from("cloud:3/Films/Solaris (1972)/Solaris.mkv"), 10, 7)]);
        assert_eq!(film.dirs.len(), 1);
        assert_eq!(tree.dir(Path::new("cloud:3/Films/Solaris (1972)/Extras")).unwrap().files.len(), 1);
        assert!(tree.dir(Path::new("cloud:3/Films/Nowhere")).is_none());
        // Without a server to read through, a tree gives no file's bytes.
        assert_eq!(tree.bytes(Path::new("cloud:3/Films/Stalker.mkv"), SMALL), None);
    }

    #[test]
    fn a_stored_film_or_a_title_wholly_at_one_service_is_told_by_sql() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE files(id INTEGER PRIMARY KEY, item_id INTEGER, path TEXT, role TEXT);
             CREATE TABLE cloud_files(path TEXT PRIMARY KEY, source_id INTEGER);
             CREATE TABLE cloud_sources(id INTEGER PRIMARY KEY, service TEXT);
             INSERT INTO cloud_sources VALUES (1, 'dropbox'), (2, 'other');
             INSERT INTO cloud_files VALUES ('cloud:1/a.mkv', 1), ('cloud:1/b.mkv', 1), ('cloud:2/c.mkv', 2);
             -- 1: at the service; 2: on a disk; 3: a copy on each; 4: at two services; 5: only an extra there; 6: nothing.
             INSERT INTO files(item_id, path, role) VALUES (1, 'cloud:1/a.mkv', 'main'), (2, '/films/x.mkv', 'main'),
               (3, 'cloud:1/b.mkv', 'main'), (3, '/films/b.mkv', 'main'), (4, 'cloud:1/a.mkv', 'main'), (4, 'cloud:2/c.mkv', 'main'),
               (5, '/films/e.mkv', 'main'), (5, 'cloud:1/b.mkv', 'extra');",
        )
        .unwrap();
        let of = |item: i64| -> Option<String> {
            conn.query_row(&format!("SELECT {}", service_sql("f.item_id=?1")), [item], |r| r.get(0)).unwrap()
        };
        assert_eq!(of(1).as_deref(), Some("dropbox"));
        for item in [2, 3, 4, 5, 6] {
            assert_eq!(of(item), None, "item {item}");
        }
    }

    #[test]
    fn a_file_is_addressed_by_its_path_with_its_name_in_sight() {
        assert_eq!(
            address_of("cloud:3/Films/Солярис (1972)/a b#1?.mkv"),
            "cloud%3A3/Films/%D0%A1%D0%BE%D0%BB%D1%8F%D1%80%D0%B8%D1%81%20%281972%29/a%20b%231%3F.mkv"
        );
        assert_eq!(input(Path::new("/mnt/films/a.mkv")), None);
    }
}
