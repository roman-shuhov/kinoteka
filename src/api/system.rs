//! Server info, settings, plugins and updates.

use super::items::item_event;
use super::{blocking, AppState};
use crate::auth::Who;
use crate::config::{APP_NAME, VERSION};
use crate::error::{AppError, Result};
use crate::plugins::Event;
use crate::util::now;
use axum::extract::{Multipart, Path, State};
use axum::response::Response;
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::time::Duration;

/// Tiny probe apps use to recognise a Kinoteka server. Somebody who still has
/// to sign in learns only that, not which version is running.
pub async fn ping(State(app): State<AppState>, Extension(who): Extension<Who>) -> Json<Value> {
    if who.role.is_none() {
        return Json(json!({ "product": "kinoteka", "api": 1, "sign_in_required": true }));
    }
    let (id, name) = blocking(|| (app.db.setting("server.id").unwrap_or_default(), app.db.setting_or("server.name", APP_NAME)));
    Json(json!({ "product": "kinoteka", "name": name, "version": VERSION, "id": id, "api": 1, "demo": app.cfg.demo.is_some() }))
}

/// What the server is doing, for its owner: requests answered, bytes sent and how long answers took, over the last
/// hour and since the start; what is going on right now; and the room on the disks its data and libraries are on.
pub async fn ops(State(app): State<AppState>) -> Result<Json<Value>> {
    let converting = app.hls.list().await.iter().filter(|s| s.running && !s.paused).count();
    let mut out = app.ops.told();
    let more = blocking(|| -> Result<Value> {
        let c = app.db.get()?;
        let mut places = vec![("data".to_string(), app.cfg.data_dir.clone())];
        let mut stmt = c.prepare("SELECT name, paths FROM libraries ORDER BY id")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (name, paths) = row?;
            for path in serde_json::from_str::<Vec<String>>(&paths).unwrap_or_default() {
                places.push((name.clone(), path.into()));
            }
        }
        let disks: Vec<Value> = crate::ops::disks(&places)
            .into_iter()
            .map(|d| json!({ "path": d.path, "holds": d.holds, "total": d.total, "free": d.free }))
            .collect();
        let kept: Vec<Value> = app.ops.kept(&app.cfg).into_iter().map(|(what, bytes)| json!({ "what": what, "bytes": bytes })).collect();
        let scanning = app.scanner.status().iter().filter(|s| s.running).count();
        let mut now = crate::ops::machine();
        now["playing"] = json!(app.plays.going_out());
        now["converting"] = json!(converting);
        now["scanning"] = json!(scanning);
        Ok(json!({ "disks": disks, "kept": kept, "now": now }))
    })?;
    out["version"] = json!(VERSION);
    out["started_at"] = json!(app.started_at);
    for key in ["disks", "kept", "now"] {
        out[key] = more[key].clone();
    }
    Ok(Json(out))
}

pub async fn info(State(app): State<AppState>) -> Result<Json<Value>> {
    let tools = app.probed_tools().await;
    let sessions = app.hls.list().await;
    let out = blocking(|| -> Result<Value> {
        let c = app.db.get()?;
        let count = |sql: &str| -> i64 { c.query_row(sql, [], |r| r.get(0)).unwrap_or(0) };
        Ok(json!({
            "product": "kinoteka",
            "name": app.db.setting_or("server.name", APP_NAME),
            "version": VERSION,
            // Which build this is: the version number is the same for every build between two releases.
            "built_at": crate::config::BUILT.parse::<i64>().unwrap_or(0),
            "commit": Some(crate::config::COMMIT).filter(|c| !c.is_empty()),
            "id": app.db.setting("server.id"),
            "started_at": app.started_at,
            "offline": app.cfg.offline,
            "data_dir": crate::util::path_str(&app.cfg.data_dir),
            "plugins_dir": crate::util::path_str(&app.cfg.plugins_dir()),
            "tools": tools,
            "hardware_transcoding": tools.vaapi_device.is_some() && app.db.setting_or("transcode.hwaccel", "auto") != "off",
            "fetch_enabled": !app.cfg.offline && (app.cfg.tmdb_key.is_some() || app.db.setting("tmdb.api_key").is_some_and(|k| !k.trim().is_empty())),
            // TMDB asks for its logo beside the credit; shown when a build includes web/tmdb.svg.
            "tmdb_logo": super::WebAssets::get("tmdb.svg").is_some(),
            "counts": {
                "movies": count("SELECT COUNT(*) FROM items WHERE kind='movie' AND wanted=0"),
                "shows": count("SELECT COUNT(*) FROM items WHERE kind='show' AND wanted=0"),
                "episodes": count("SELECT COUNT(*) FROM items WHERE kind='episode'"),
                "photos": count("SELECT COUNT(*) FROM items WHERE kind='photo'"),
                "videos": count("SELECT COUNT(*) FROM items WHERE kind='video'"),
            },
            "sessions": sessions,
            "update": app.updater.status(),
        }))
    })?;
    Ok(Json(out))
}

/// The languages the web client has menus in; "auto" is each browser's own, where there are menus in it.
pub const UI_LANGUAGES: &[&str] = &[
    "auto", "en", "ru", "be", "uk", "pl", "cs", "de", "fr", "es", "it", "pt-BR", "nl", "sv", "tr", "id", "vi", "ja", "ko", "zh-Hans",
    "zh-Hant",
];

/// The language of the menus, as set.
pub fn ui_language(db: &crate::db::Db) -> String {
    let set = db.setting_or("ui.language", "auto");
    if UI_LANGUAGES.contains(&set.as_str()) {
        set
    } else {
        "auto".into()
    }
}

/// Settings a client may read and write. The TMDB key is write-only.
const SETTINGS: &[&str] = &[
    "server.name",
    "tmdb.api_key",
    "tmdb.language",
    "ui.language",
    "fetch.auto",
    "files.delete",
    "libraries.find_shows",
    "fetch.media",
    "fetch.keep_free_gb",
    "update.repo",
    "update.auto_check",
    "transcode.hwaccel",
    "transcode.copy",
    "transcode.video",
    "scan.interval_hours",
    "cloud.every",
    "webhooks",
    "outside.address",
    "outside.port",
    "outside.router",
    "dlna.enabled",
    "dlna.name",
    "dlna.announce_to",
    "live.recordings_dir",
    "live.record_early_seconds",
    "live.record_late_seconds",
];

pub async fn get_settings(State(app): State<AppState>) -> Json<Value> {
    let out = blocking(|| {
        let mut m = Map::new();
        for key in SETTINGS {
            let value = app.db.setting(key);
            match *key {
                "tmdb.api_key" => {
                    m.insert("tmdb.api_key_set".into(), json!(value.is_some_and(|v| !v.trim().is_empty())));
                    // Whether a key came with this copy. Neither key is ever sent to a client.
                    m.insert("tmdb.builtin_key".into(), json!(app.cfg.tmdb_key.is_some()));
                }
                "webhooks" => {
                    // Secrets are write-only: report that one is set, never its value.
                    let mut hooks: Vec<Value> = value.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
                    for h in &mut hooks {
                        let has = h["secret"].as_str().is_some_and(|s| !s.is_empty());
                        h["has_secret"] = json!(has);
                        h.as_object_mut().map(|o| o.remove("secret"));
                    }
                    m.insert("webhooks".into(), json!(hooks));
                }
                "update.repo" => {
                    m.insert(key.to_string(), json!(app.updater.repo()));
                }
                "files.delete" => {
                    // Whether a title's files may be deleted from disk through this server: off unless someone turns it on.
                    m.insert(key.to_string(), json!(app.db.setting_bool("files.delete", false)));
                }
                "libraries.find_shows" => {
                    // Whether TV shows the server comes upon become a library by themselves: on unless someone turns it off.
                    m.insert(key.to_string(), json!(crate::autolib::enabled(&app.db)));
                }
                "cloud.every" => {
                    // How many minutes pass between two looks at what changed at the storage services (0: never).
                    m.insert(key.to_string(), json!(super::cloud::minutes(&app)));
                }
                "fetch.auto" => {
                    // Off unless switched on: whether titles are looked up without anyone pressing Fetch.
                    m.insert(key.to_string(), json!(app.db.setting_bool("fetch.auto", false)));
                }
                "fetch.media" => {
                    // The media a fetch also gets, of "trailer", "extras" and "theme". None unless someone chose some.
                    m.insert(key.to_string(), json!(crate::pull::media_setting(&app.db)));
                }
                "fetch.keep_free_gb" => {
                    // How many gigabytes a run over the library leaves free on the disk the data is kept on.
                    m.insert(key.to_string(), json!(crate::pull::keep_free_gb(&app.db)));
                }
                "ui.language" => {
                    // The language of the menus: "auto" (each browser's own), "en" or "ru". Titles have their own.
                    m.insert(key.to_string(), json!(ui_language(&app.db)));
                }
                "outside.router" => {
                    // Whether the router is left alone ("off", unless changed), asked for the public address ("ask"), or also to forward the port ("map").
                    let choice = match crate::outside::router_setting(&app.db) {
                        crate::outside::Router::Off => "off",
                        crate::outside::Router::Ask => "ask",
                        crate::outside::Router::Map => "map",
                    };
                    m.insert(key.to_string(), json!(choice));
                }
                "dlna.enabled" => {
                    // Whether televisions find the library by DLNA: off unless someone turns it on.
                    m.insert(key.to_string(), json!(crate::dlna::enabled(&app.db)));
                }
                "live.recordings_dir" => {
                    // Where recordings are written: the folder that was chosen, else the one in the data folder.
                    m.insert(key.to_string(), json!(crate::util::path_str(&crate::live::dvr::folder(&app))));
                }
                "live.record_early_seconds" | "live.record_late_seconds" => {
                    // As a number, and the one in force where none was chosen.
                    let (early, late) = crate::live::dvr::padding(&app.db);
                    m.insert(key.to_string(), json!(if *key == "live.record_early_seconds" { early } else { late }));
                }
                "tmdb.language" => {
                    // "auto", or one language for every title; and what a client may offer to choose from.
                    let stored = crate::lang::stored(&app.db);
                    m.insert("tmdb.languages".into(), json!(crate::lang::choices_json(&stored)));
                    m.insert(key.to_string(), json!(stored));
                }
                _ => {
                    m.insert(key.to_string(), json!(value));
                }
            }
        }
        m
    });
    Json(Value::Object(out))
}

pub async fn put_settings(State(app): State<AppState>, Json(body): Json<Map<String, Value>>) -> Result<Json<Value>> {
    let state =
        |app: &AppState| (app.db.setting_bool("fetch.auto", false), crate::lang::stored(&app.db), crate::pull::media_setting(&app.db));
    let before = blocking(|| state(&app));
    blocking(|| -> Result<()> {
        for (key, value) in &body {
            if !SETTINGS.contains(&key.as_str()) {
                return Err(AppError::bad(format!("unknown setting \"{key}\"")));
            }
            let text = match (key.as_str(), value) {
                ("webhooks", Value::Array(hooks)) => {
                    let stored = app.plugins.webhooks();
                    let mut clean = Vec::new();
                    for h in hooks {
                        let url = h["url"].as_str().unwrap_or("").trim().to_string();
                        if !(url.starts_with("http://") || url.starts_with("https://")) {
                            return Err(AppError::bad("every webhook needs an http(s) URL"));
                        }
                        // A hook sent back without its secret keeps the one already stored.
                        let secret = match h["secret"].as_str().map(str::to_string) {
                            Some(s) => Some(s).filter(|s| !s.is_empty()),
                            None if h["has_secret"].as_bool() == Some(true) => {
                                stored.iter().find(|x| x.url == url).and_then(|x| x.secret.clone())
                            }
                            None => None,
                        };
                        let events: Vec<String> = h["events"]
                            .as_array()
                            .map(|a| a.iter().filter_map(|e| e.as_str()).map(str::to_string).collect())
                            .unwrap_or_default();
                        clean.push(json!({ "url": url, "events": events, "secret": secret }));
                    }
                    serde_json::to_string(&clean)?
                }
                ("webhooks", _) => return Err(AppError::bad("webhooks must be a list")),
                ("fetch.media", value) => crate::pull::media_value(value)?,
                ("fetch.keep_free_gb", value) => crate::pull::keep_free_value(value)?,
                (_, Value::String(s)) => s.trim().to_string(),
                (_, Value::Bool(b)) => if *b { "1" } else { "0" }.to_string(),
                (_, Value::Number(n)) => n.to_string(),
                (_, Value::Null) => String::new(),
                _ => return Err(AppError::bad(format!("setting \"{key}\" has the wrong type"))),
            };
            let text = match key.as_str() {
                "tmdb.language" => crate::lang::setting(&text)
                    .ok_or_else(|| AppError::bad("the language must be \"auto\" or a tag such as \"ru\" or \"ru-RU\""))?,
                "ui.language" if !UI_LANGUAGES.contains(&text.as_str()) => {
                    return Err(AppError::bad(format!("the language of the menus is one of {}", UI_LANGUAGES.join(", "))))
                }
                "outside.address" if text.is_empty() => text,
                "outside.address" => crate::outside::clean_address(&text)
                    .ok_or_else(|| AppError::bad("the address from outside is a name such as home.example.com, or an address"))?,
                "outside.port" if text.is_empty() => text,
                "outside.port" => text
                    .parse::<u16>()
                    .ok()
                    .filter(|p| *p > 0)
                    .map(|p| p.to_string())
                    .ok_or_else(|| AppError::bad("the port from outside is a number from 1 to 65535"))?,
                "cloud.every" => text
                    .parse::<i64>()
                    .ok()
                    .filter(|m| (0..=24 * 60).contains(m))
                    .map(|m| m.to_string())
                    .ok_or_else(|| AppError::bad("cloud.every is a number of minutes, from 0 (never) to 1440"))?,
                "transcode.video" if !["auto", "on", "off"].contains(&text.as_str()) => {
                    return Err(AppError::bad("transcode.video is \"auto\", \"on\" or \"off\""))
                }
                "outside.router" if !["ask", "map", "off"].contains(&text.as_str()) => {
                    return Err(AppError::bad("outside.router is \"ask\", \"map\" or \"off\""))
                }
                "dlna.announce_to" => crate::dlna::clean_named(&text)?,
                // Empty: back to the folder in the data folder. Otherwise a folder the server can write to.
                "live.recordings_dir" if text.is_empty() => text,
                "live.recordings_dir" => {
                    let dir = std::path::Path::new(&text);
                    if !dir.is_absolute() {
                        return Err(AppError::bad(format!("\"{text}\" is not an absolute path")));
                    }
                    std::fs::create_dir_all(dir)
                        .and_then(|_| std::fs::write(dir.join(".kinoteka-can-write"), b""))
                        .and_then(|_| std::fs::remove_file(dir.join(".kinoteka-can-write")))
                        .map_err(|e| AppError::bad(format!("the server cannot write to \"{text}\" ({e})")))?;
                    crate::util::path_str(&crate::os::real_path(dir).unwrap_or_else(|_| dir.to_path_buf()))
                }
                // Empty: back to a minute early and three late.
                "live.record_early_seconds" | "live.record_late_seconds" if text.is_empty() => text,
                "live.record_early_seconds" | "live.record_late_seconds" => crate::live::dvr::padding_value(&text)?,
                "dlna.name" => text.chars().filter(|c| !c.is_control()).take(60).collect::<String>().trim().to_string(),
                _ => text,
            };
            app.db.set_setting(key, &text)?;
        }
        Ok(())
    })?;
    // Fetching on its own was just switched on, or while it is on the language changed, a key was put in,
    // or media was chosen for a fetch to get: look for the titles that now want details, want them in
    // another language, or want their media.
    if body.keys().any(|k| k.starts_with("outside.")) {
        // Ask the router again with what changed.
        app.outside_changed.notify_one();
    }
    if body.contains_key("transcode.video") {
        blocking(|| app.apply_converts());
    }
    if body.keys().any(|k| k.starts_with("dlna.")) {
        // Televisions are told of the change: the server announces itself again, or says goodbye.
        blocking(|| app.dlna.apply(&app));
    }
    let after = blocking(|| state(&app));
    if after.1 != before.1 {
        // Another language for titles: what was fetched in it before comes back at once; only the rest needs a fetch.
        let back = blocking(|| crate::autofetch::use_kept_languages(&app))?;
        tracing::info!("titles language is {}: {back} titles took back details fetched in it before", after.1);
    }
    if after.0 && (after != before || body.contains_key("tmdb.api_key")) && blocking(|| crate::autofetch::possible(&app)) {
        app.autofetch.start(&app, crate::autofetch::Scope::default());
    }
    Ok(Json(json!({ "ok": true })))
}

/// Where another device at home reaches the server: the address this browser used when it is an address
/// (else the server's main one), and the code a television app takes for it.
fn reach(app: &AppState, headers: &axum::http::HeaderMap) -> (String, Option<String>) {
    let port = app.cfg.bind.port();
    let host = headers.get(axum::http::header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("").trim().to_string();
    let used = host
        .parse::<std::net::SocketAddr>()
        .ok()
        .or_else(|| host.parse::<std::net::IpAddr>().ok().map(|ip| std::net::SocketAddr::new(ip, 80)));
    let at = match used {
        Some(addr) if !addr.ip().is_loopback() => addr,
        _ => std::net::SocketAddr::new(crate::setup::reachable_ip(app.cfg.bind), port),
    };
    let url = match (used, host.is_empty()) {
        // A name the browser knows the server by (nuc.home.arpa:8321) works for the others at home too.
        (None, false) => format!("http://{host}/"),
        _ => match at.ip() {
            std::net::IpAddr::V6(ip) => format!("http://[{ip}]:{}/", at.port()),
            ip => format!("http://{ip}:{}/", at.port()),
        },
    };
    (url, crate::discover::code(at))
}

pub async fn connect(State(app): State<AppState>, headers: axum::http::HeaderMap) -> Json<Value> {
    let (address, code) = reach(&app, &headers);
    Json(json!({ "address": address, "code": code }))
}

/// The address as a QR code, for a phone's camera.
pub async fn connect_qr(State(app): State<AppState>, headers: axum::http::HeaderMap) -> Result<Response> {
    let (address, _) = reach(&app, &headers);
    let qr = qrcode::QrCode::new(address.as_bytes()).map_err(|e| AppError::bad(e.to_string()))?;
    let svg = qr
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(232, 232)
        .dark_color(qrcode::render::svg::Color("#0b1612"))
        .light_color(qrcode::render::svg::Color("#f1e9d6"))
        .quiet_zone(true)
        .build();
    let mut res = Response::new(axum::body::Body::from(svg));
    res.headers_mut().insert(axum::http::header::CONTENT_TYPE, axum::http::HeaderValue::from_static("image/svg+xml"));
    res.headers_mut().insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-cache"));
    Ok(res)
}

pub async fn plugins(State(app): State<AppState>) -> Json<Value> {
    let (list, runs) = blocking(|| (app.plugins.discover(), app.plugins.recent_runs()));
    Json(json!({ "plugins": list, "runs": runs, "dir": crate::util::path_str(&app.cfg.plugins_dir()) }))
}

#[derive(Deserialize)]
pub struct Enabled {
    enabled: bool,
}

pub async fn plugin_enable(State(app): State<AppState>, Path(id): Path<String>, Json(b): Json<Enabled>) -> Result<Json<Value>> {
    blocking(|| -> Result<()> {
        let mut disabled: Vec<String> = app.db.setting("plugins.disabled").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        disabled.retain(|d| *d != id);
        if !b.enabled {
            disabled.push(id.clone());
        }
        app.db.set_setting("plugins.disabled", &serde_json::to_string(&disabled)?)?;
        Ok(())
    })?;
    Ok(Json(json!({ "ok": true })))
}

/// Runs a plugin's item-page action and reports what it said.
pub async fn run_action(State(app): State<AppState>, Path((id, plugin_id)): Path<(i64, String)>) -> Result<Json<Value>> {
    let plugin = blocking(|| app.plugins.discover())
        .into_iter()
        .find(|p| p.id == plugin_id && p.enabled && p.action.is_some())
        .ok_or_else(|| AppError::not_found("no such plugin action"))?;
    let (mut data, library) = blocking(|| -> Result<(Value, Option<i64>)> {
        let c = app.db.get()?;
        let lib = c.query_row("SELECT library_id FROM items WHERE id=?1", [id], |r| r.get::<_, i64>(0)).ok();
        Ok((item_event(&c, id), lib))
    })?;
    if data.is_null() {
        return Err(AppError::not_found("item not found"));
    }
    data["action"] = json!(plugin.action);
    let outcome = app.plugins.run(&plugin, &Event { event: "action".into(), time: now(), data }).await;
    if outcome.rescan {
        if let Some(lib) = library {
            app.scanner.request(lib);
        }
    }
    Ok(Json(json!(outcome)))
}

pub async fn update_status(State(app): State<AppState>) -> Json<Value> {
    Json(blocking(|| app.updater.status()))
}

pub async fn update_check(State(app): State<AppState>) -> Result<Json<Value>> {
    let app2 = app.clone();
    tokio::task::spawn_blocking(move || app2.updater.check()).await??;
    Ok(Json(blocking(|| app.updater.status())))
}

fn restart_soon(app: &AppState) {
    let app = app.clone();
    tokio::spawn(async move {
        // Let the response reach the client first.
        tokio::time::sleep(Duration::from_millis(800)).await;
        app.restart.notify_one();
    });
}

pub async fn update_apply(State(app): State<AppState>) -> Result<Json<Value>> {
    let app2 = app.clone();
    let manifest = tokio::task::spawn_blocking(move || app2.updater.apply_latest()).await?.map_err(|e| AppError::bad(format!("{e:#}")))?;
    app.events.emit("server.updating", json!({ "from": VERSION, "to": manifest.version }));
    restart_soon(&app);
    Ok(Json(json!({ "ok": true, "version": manifest.version, "restarting": true })))
}

/// Offline update: the same signed bundle, uploaded by hand.
pub async fn update_upload(State(app): State<AppState>, mut form: Multipart) -> Result<Json<Value>> {
    let mut data: Option<Vec<u8>> = None;
    while let Some(field) = form.next_field().await.map_err(|e| AppError::bad(e.to_string()))? {
        let bytes = field.bytes().await.map_err(|e| AppError::bad(format!("upload failed: {e}")))?;
        if !bytes.is_empty() {
            data = Some(bytes.to_vec());
            break;
        }
    }
    let data = data.ok_or_else(|| AppError::bad("no file was uploaded"))?;
    let app2 = app.clone();
    let manifest =
        tokio::task::spawn_blocking(move || app2.updater.apply_bundle(&data)).await?.map_err(|e| AppError::bad(format!("{e:#}")))?;
    app.events.emit("server.updating", json!({ "from": VERSION, "to": manifest.version }));
    restart_soon(&app);
    Ok(Json(json!({ "ok": true, "version": manifest.version, "restarting": true })))
}

// ───────────────────────────── first-run setup ─────────────────────────────

/// What the setup wizard starts from: folders that look like media, and how things stand.
pub async fn setup_state(State(app): State<AppState>) -> Result<Json<Value>> {
    let out = tokio::task::spawn_blocking(move || crate::setup::state(&app.cfg, &app.db)).await??;
    Ok(Json(out))
}

/// The wizard was completed or skipped; it is not offered again by itself.
pub async fn setup_finish(State(app): State<AppState>) -> Result<Json<Value>> {
    blocking(|| app.db.set_setting("setup.done", "1"))?;
    Ok(Json(json!({ "ok": true })))
}
