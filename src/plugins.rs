//! Events, script plugins and outgoing webhooks.
//!
//! A plugin is any script dropped into `<data>/plugins/` (or a folder there
//! with a `main.*` entry point). It declares what it wants in header comments:
//!
//! ```python
//! #!/usr/bin/env python3
//! # kinoteka: events=playback.started,playback.stopped
//! # kinoteka: action=Download trailer; kinds=movie
//! ```
//!
//! For every matching event the script is started with the event as JSON on
//! stdin. It may print a JSON object on stdout (`{"message": "...",
//! "rescan": true}`) and can call the local API through `$KINOTEKA_URL`, sending
//! `Authorization: Bearer $KINOTEKA_TOKEN` so the call works however access is set up.

use crate::config::{Config, VERSION};
use crate::db::Db;
use crate::util::now;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::Sha256;
use std::collections::{HashMap, VecDeque};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, Semaphore};

#[derive(Debug, Clone, Serialize)]
pub struct Event {
    pub event: String,
    pub time: i64,
    pub data: Value,
}

/// Cheap handle for publishing events from anywhere, including plain threads.
#[derive(Clone)]
pub struct Events {
    tx: mpsc::UnboundedSender<Event>,
}

impl Events {
    pub fn emit(&self, name: &str, data: Value) {
        let _ = self.tx.send(Event { event: name.to_string(), time: now(), data });
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Plugin {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub path: String,
    pub events: Vec<String>,
    /// Label of the button this plugin adds to item pages, if any.
    pub action: Option<String>,
    /// Item kinds the action applies to; empty means all.
    pub kinds: Vec<String>,
    pub timeout: u64,
    pub enabled: bool,
    #[serde(skip)]
    command: Vec<String>,
    #[serde(skip)]
    dir: PathBuf,
}

#[derive(Debug, Clone, Serialize)]
pub struct RunRecord {
    pub plugin: String,
    pub event: String,
    pub started_at: i64,
    pub duration_ms: u64,
    pub ok: bool,
    pub exit_code: Option<i32>,
    pub message: Option<String>,
    pub log: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct RunOutcome {
    pub ok: bool,
    pub message: Option<String>,
    pub rescan: bool,
    pub output: Option<Value>,
    pub log: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Webhook {
    pub url: String,
    #[serde(default)]
    pub events: Vec<String>,
    #[serde(default)]
    pub secret: Option<String>,
}

pub struct PluginHost {
    cfg: Config,
    db: Arc<Db>,
    /// Lets plugins call the local API with full rights whatever the access switches say.
    token: String,
    runs: Mutex<VecDeque<RunRecord>>,
    slots: Semaphore,
}

/// `*` matches everything, `playback.*` matches a family, otherwise exact.
pub fn event_matches(patterns: &[String], event: &str) -> bool {
    patterns.iter().any(|p| {
        let p = p.trim();
        p == "*"
            || p == event
            || p.strip_suffix(".*").is_some_and(|prefix| event.starts_with(prefix) && event[prefix.len()..].starts_with('.'))
    })
}

#[derive(Default, Debug, PartialEq)]
struct Header {
    name: Option<String>,
    description: Option<String>,
    events: Vec<String>,
    action: Option<String>,
    kinds: Vec<String>,
    timeout: Option<u64>,
}

fn list(v: &str) -> Vec<String> {
    v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

fn parse_header(text: &str) -> Header {
    let mut h = Header::default();
    for line in text.lines().take(80) {
        let Some(pos) = line.find("kinoteka:") else { continue };
        // Only comment lines count: nothing but comment markers before the tag.
        if !line[..pos].chars().all(|c| c.is_whitespace() || "#/-;*\"'<!".contains(c)) {
            continue;
        }
        for directive in line[pos + "kinoteka:".len()..].split(';') {
            let Some((k, v)) = directive.split_once('=') else { continue };
            let v = v.trim().trim_end_matches("-->").trim();
            match k.trim() {
                "name" => h.name = Some(v.to_string()),
                "description" => h.description = Some(v.to_string()),
                "events" => h.events.extend(list(v)),
                "action" => h.action = Some(v.to_string()),
                "kinds" => h.kinds.extend(list(v)),
                "timeout" => h.timeout = v.parse().ok(),
                _ => {}
            }
        }
    }
    h
}

fn command_for(path: &Path) -> Option<Vec<String>> {
    let p = path.to_string_lossy().into_owned();
    let executable = std::fs::metadata(path).map(|m| m.permissions().mode() & 0o111 != 0).unwrap_or(false);
    if executable {
        return Some(vec![p]);
    }
    let interpreter = match path.extension().and_then(|e| e.to_str()) {
        Some("py") => "python3",
        Some("sh") => "sh",
        Some("js") | Some("mjs") => "node",
        Some("rb") => "ruby",
        Some("pl") => "perl",
        _ => return None,
    };
    Some(vec![interpreter.to_string(), p])
}

impl PluginHost {
    /// Reads the plugins folder. Done on demand, so adding or editing a script
    /// takes effect immediately without restarting the server.
    pub fn discover(&self) -> Vec<Plugin> {
        let dir = self.cfg.plugins_dir();
        let disabled: Vec<String> = self.db.setting("plugins.disabled").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let mut out = Vec::new();
        let Ok(rd) = std::fs::read_dir(&dir) else { return out };
        for e in rd.flatten() {
            let id = e.file_name().to_string_lossy().into_owned();
            if id.starts_with('.') || id.starts_with('_') || id.ends_with(".disabled") || id.ends_with('~') {
                continue;
            }
            let path = e.path();
            let (entry, workdir) = if path.is_dir() {
                let Some(entry) = ["main.py", "main.sh", "main.js", "main"].iter().map(|n| path.join(n)).find(|p| p.is_file()) else {
                    continue;
                };
                (entry, path.clone())
            } else {
                (path.clone(), dir.clone())
            };
            let Some(command) = command_for(&entry) else { continue };
            let mut head = vec![0u8; 8192];
            let n = std::fs::File::open(&entry).and_then(|mut f| std::io::Read::read(&mut f, &mut head)).unwrap_or(0);
            let h = parse_header(&String::from_utf8_lossy(&head[..n]));
            if h.events.is_empty() && h.action.is_none() {
                continue; // not a plugin, just a file that happens to live here
            }
            out.push(Plugin {
                name: h.name.unwrap_or_else(|| id.clone()),
                description: h.description,
                path: entry.to_string_lossy().into_owned(),
                events: h.events,
                action: h.action,
                kinds: h.kinds,
                timeout: h.timeout.unwrap_or(60).clamp(1, 3600),
                enabled: !disabled.contains(&id),
                command,
                dir: workdir,
                id,
            });
        }
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    pub fn recent_runs(&self) -> Vec<RunRecord> {
        self.runs.lock().unwrap().iter().rev().cloned().collect()
    }

    fn record(&self, r: RunRecord) {
        let mut runs = self.runs.lock().unwrap();
        runs.push_back(r);
        while runs.len() > 100 {
            runs.pop_front();
        }
    }

    /// Starts the plugin with `event` on stdin and waits for it to finish.
    pub async fn run(&self, plugin: &Plugin, event: &Event) -> RunOutcome {
        let _slot = self.slots.acquire().await;
        let started = Instant::now();
        let started_at = now();
        let payload = json!({
            "event": event.event,
            "time": event.time,
            "data": event.data,
            "server": { "name": crate::config::APP_NAME, "version": VERSION, "url": self.cfg.local_url() },
        });
        let mut outcome = RunOutcome::default();
        let mut exit_code = None;

        let mut cmd = tokio::process::Command::new(&plugin.command[0]);
        cmd.args(&plugin.command[1..])
            .current_dir(&plugin.dir)
            .env("KINOTEKA_EVENT", &event.event)
            .env("KINOTEKA_URL", self.cfg.local_url())
            .env("KINOTEKA_TOKEN", &self.token)
            .env("KINOTEKA_DATA_DIR", &self.cfg.data_dir)
            .env("KINOTEKA_VERSION", VERSION)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        match cmd.spawn() {
            Err(e) => outcome.log = format!("could not start: {e}"),
            Ok(mut child) => {
                if let Some(mut stdin) = child.stdin.take() {
                    let bytes = payload.to_string().into_bytes();
                    tokio::spawn(async move {
                        let _ = stdin.write_all(&bytes).await;
                        let _ = stdin.shutdown().await;
                    });
                }
                let mut stdout = child.stdout.take().unwrap().take(1024 * 1024);
                let mut stderr = child.stderr.take().unwrap().take(64 * 1024);
                let work = async {
                    let (mut out, mut err) = (Vec::new(), Vec::new());
                    let _ = tokio::join!(stdout.read_to_end(&mut out), stderr.read_to_end(&mut err));
                    let status = child.wait().await;
                    (out, err, status)
                };
                match tokio::time::timeout(Duration::from_secs(plugin.timeout), work).await {
                    Err(_) => outcome.log = format!("timed out after {}s and was stopped", plugin.timeout),
                    Ok((out, err, status)) => {
                        exit_code = status.as_ref().ok().and_then(|s| s.code());
                        outcome.ok = status.map(|s| s.success()).unwrap_or(false);
                        outcome.log = String::from_utf8_lossy(&err).trim().to_string();
                        let text = String::from_utf8_lossy(&out).trim().to_string();
                        match serde_json::from_str::<Value>(&text) {
                            Ok(v) if v.is_object() => {
                                outcome.message = v["message"].as_str().map(str::to_string);
                                outcome.rescan = v["rescan"].as_bool().unwrap_or(false);
                                outcome.output = Some(v);
                            }
                            _ if !text.is_empty() => outcome.message = Some(text.chars().take(500).collect()),
                            _ => {}
                        }
                    }
                }
            }
        }
        if !outcome.ok {
            // The whole log is kept for the Settings page; one line is enough here.
            tracing::warn!("plugin {} failed on {}: {}", plugin.id, event.event, outcome.log.lines().last().unwrap_or("no output"));
        }
        self.record(RunRecord {
            plugin: plugin.id.clone(),
            event: event.event.clone(),
            started_at,
            duration_ms: started.elapsed().as_millis() as u64,
            ok: outcome.ok,
            exit_code,
            message: outcome.message.clone(),
            log: outcome.log.chars().rev().take(2000).collect::<String>().chars().rev().collect(),
        });
        outcome
    }

    pub fn webhooks(&self) -> Vec<Webhook> {
        self.db.setting("webhooks").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    fn post_webhook(&self, hook: &Webhook, event: &Event) {
        let started = Instant::now();
        let started_at = now();
        let body = serde_json::to_vec(event).unwrap_or_default();
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(8)).build();
        let mut req = agent
            .post(&hook.url)
            .set("Content-Type", "application/json")
            .set("User-Agent", &format!("kinoteka/{VERSION}"))
            .set("X-Kinoteka-Event", &event.event);
        if let Some(secret) = hook.secret.as_deref().filter(|s| !s.is_empty()) {
            if let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes()) {
                mac.update(&body);
                req = req.set("X-Kinoteka-Signature", &format!("sha256={}", crate::util::hex(&mac.finalize().into_bytes())));
            }
        }
        let result = req.send_bytes(&body);
        let (ok, log) = match result {
            Ok(_) => (true, String::new()),
            Err(e) => (false, e.to_string()),
        };
        if !ok {
            tracing::warn!("webhook {} failed: {log}", hook.url);
        }
        self.record(RunRecord {
            plugin: format!("webhook {}", hook.url),
            event: event.event.clone(),
            started_at,
            duration_ms: started.elapsed().as_millis() as u64,
            ok,
            exit_code: None,
            message: None,
            log,
        });
    }
}

enum Job {
    Plugin(Plugin, Arc<Event>),
    Hook(Webhook, Arc<Event>),
}

/// Creates the event bus and starts the dispatcher that feeds plugins and
/// webhooks. Must be called from inside the tokio runtime.
///
/// Each plugin and each webhook URL has its own queue, so one receiver always
/// sees events in the order they happened ("started" before "stopped") while
/// a slow receiver never holds up the others.
pub fn start(cfg: Config, db: Arc<Db>, token: String) -> (Events, Arc<PluginHost>) {
    let (tx, mut rx) = mpsc::unbounded_channel::<Event>();
    let _ = std::fs::create_dir_all(cfg.plugins_dir());
    let host = Arc::new(PluginHost { cfg, db, token, runs: Mutex::new(VecDeque::new()), slots: Semaphore::new(4) });
    let dispatcher = host.clone();
    tokio::spawn(async move {
        let mut queues: HashMap<String, mpsc::UnboundedSender<Job>> = HashMap::new();
        let mut enqueue = |key: String, job: Job| {
            let queue = queues.entry(key).or_insert_with(|| {
                let (jtx, mut jrx) = mpsc::unbounded_channel::<Job>();
                let host = dispatcher.clone();
                tokio::spawn(async move {
                    while let Some(job) = jrx.recv().await {
                        match job {
                            Job::Plugin(plugin, event) => {
                                host.run(&plugin, &event).await;
                            }
                            Job::Hook(hook, event) => {
                                let host = host.clone();
                                let _ = tokio::task::spawn_blocking(move || host.post_webhook(&hook, &event)).await;
                            }
                        }
                    }
                });
                jtx
            });
            let _ = queue.send(job);
        };
        while let Some(event) = rx.recv().await {
            let event = Arc::new(event);
            let plugins = tokio::task::block_in_place(|| dispatcher.discover());
            for plugin in plugins.into_iter().filter(|p| p.enabled && event_matches(&p.events, &event.event)) {
                enqueue(format!("plugin:{}", plugin.id), Job::Plugin(plugin, event.clone()));
            }
            let hooks = tokio::task::block_in_place(|| dispatcher.webhooks());
            for hook in hooks.into_iter().filter(|h| h.events.is_empty() || event_matches(&h.events, &event.event)) {
                enqueue(format!("hook:{}", hook.url), Job::Hook(hook, event.clone()));
            }
        }
    });
    (Events { tx }, host)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers() {
        let h = parse_header(
            "#!/usr/bin/env python3\n# kinoteka: name=Lights; events=playback.started, playback.stopped\n# kinoteka: action=Dim the lights; kinds=movie,episode; timeout=5\nimport sys\nx = 'kinoteka: events=nope'\n",
        );
        assert_eq!(h.name.as_deref(), Some("Lights"));
        assert_eq!(h.events, vec!["playback.started", "playback.stopped"]);
        assert_eq!(h.action.as_deref(), Some("Dim the lights"));
        assert_eq!(h.kinds, vec!["movie", "episode"]);
        assert_eq!(h.timeout, Some(5));
        assert_eq!(parse_header("// kinoteka: events=*\n").events, vec!["*"]);
        assert_eq!(parse_header("print('hello')\n"), Header::default());
    }

    #[test]
    fn event_patterns() {
        let p = |s: &str| vec![s.to_string()];
        assert!(event_matches(&p("*"), "item.added"));
        assert!(event_matches(&p("playback.*"), "playback.started"));
        assert!(!event_matches(&p("playback.*"), "playbackx.started"));
        assert!(event_matches(&p("item.added"), "item.added"));
        assert!(!event_matches(&p("item.added"), "item.removed"));
    }
}
