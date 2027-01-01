//! Storage accounts as a source of films (`cloud`): connecting one, which an admin does on the web, and the reads
//! from it, which go through the server whoever asks.

use super::{blocking, AppState};
use crate::error::{AppError, Result};
use axum::body::Body;
use axum::extract::{ConnectInfo, Path, Query, Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;

/// `GET /cloud`: the services there are, and the accounts connected, each with the libraries' folders at it.
pub async fn list(State(app): State<AppState>) -> Result<Json<Value>> {
    let sources = blocking(|| app.cloud.sources())?;
    // `key`: whether this copy came with the key of an app at the service, so that the owner need not make one.
    let services: Vec<Value> =
        crate::cloud::SERVICES.iter().map(|(id, name)| json!({ "id": id, "name": name, "key": app.cloud.has_key(id) })).collect();
    Ok(Json(json!({
        "services": services,
        "sources": sources,
        // Why nothing can be connected now, where nothing can.
        "off": if app.cfg.offline { json!("offline") } else { Value::Null },
        // How often the services are asked what changed, in minutes (0: never; a scan asks in any case).
        "every": blocking(|| minutes(&app)),
    })))
}

/// How many minutes pass between two looks at what changed at the services.
pub fn minutes(app: &AppState) -> i64 {
    app.db.setting("cloud.every").and_then(|m| m.parse::<i64>().ok()).filter(|m| (0..=24 * 60).contains(m)).unwrap_or(15)
}

/// Asks the storage services now and then what changed in the libraries' folders there, and has the libraries
/// scanned where something did: how a film put into Dropbox turns up by itself. How often is the owner's to say
/// (`cloud.every`, in minutes; 0: never). A scan asks in any case: *Scan now*, and the one at every start.
pub async fn keep_asking(app: AppState) {
    // A minute, unless a test says that its minutes are shorter.
    let minute = std::env::var("KINOTEKA_CLOUD_MINUTE").ok().and_then(|s| s.parse::<f64>().ok()).filter(|s| *s > 0.0).unwrap_or(60.0);
    let mut waited = 0;
    loop {
        tokio::time::sleep(std::time::Duration::from_secs_f64(minute)).await;
        waited += 1;
        let asked = app.clone();
        let every = tokio::task::spawn_blocking(move || minutes(&asked)).await.unwrap_or(0);
        if every == 0 || waited < every {
            continue;
        }
        waited = 0;
        let cloud = app.cloud.clone();
        for library in tokio::task::spawn_blocking(move || cloud.changed()).await.unwrap_or_default() {
            tracing::info!("storage: something changed in a folder of library {library}: it is scanned");
            app.scanner.request(library);
        }
    }
}

#[derive(Deserialize)]
pub struct BeginBody {
    service: String,
    #[serde(default)]
    app_key: String,
}

/// `POST /cloud/begin`: begins a sign-in with the owner's own app at the service. The answer's `url` is the page
/// to open there; what it shows is brought back with `finish`.
pub async fn begin(State(app): State<AppState>, Json(body): Json<BeginBody>) -> Result<Json<Value>> {
    let cloud = app.cloud.clone();
    Ok(Json(tokio::task::spawn_blocking(move || cloud.begin(&body.service, &body.app_key)).await??))
}

#[derive(Deserialize)]
pub struct FinishBody {
    id: String,
    code: String,
}

/// `POST /cloud/finish`: the code the service showed, for the sign-in `begin` named `id`.
pub async fn finish(State(app): State<AppState>, Json(body): Json<FinishBody>) -> Result<Json<Value>> {
    let cloud = app.cloud.clone();
    Ok(Json(tokio::task::spawn_blocking(move || cloud.finish(&body.id, &body.code)).await??))
}

/// `DELETE /cloud/{id}`: the account is forgotten; its folders leave the libraries, which are scanned again and
/// let its titles go. Nothing at the service is touched.
pub async fn remove(State(app): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>> {
    let libraries = blocking(|| app.cloud.remove(id))?;
    for library in &libraries {
        app.scanner.request(*library);
    }
    Ok(Json(json!({ "ok": true, "libraries": libraries })))
}

#[derive(Deserialize)]
pub struct FoldersQuery {
    #[serde(default)]
    folder: String,
}

/// `GET /cloud/{id}/folders?folder=`: the folders right inside a folder of the account, to choose a library's
/// folder from. Names only: nothing of what the files hold.
pub async fn folders(State(app): State<AppState>, Path(id): Path<i64>, Query(q): Query<FoldersQuery>) -> Result<Json<Value>> {
    let cloud = app.cloud.clone();
    Ok(Json(tokio::task::spawn_blocking(move || cloud.folders(id, &q.folder)).await??))
}

/// What kind of file a player is told it gets, by its name.
pub fn mime_of(path: &str) -> Option<&'static str> {
    // Browsers refuse QuickTime's own type even when they can play the content.
    Some(match crate::scan::names::ext_of(std::path::Path::new(path)).as_str() {
        "mov" | "m4v" | "mp4" => "video/mp4",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "ts" | "m2ts" | "mts" => "video/mp2t",
        "avi" => "video/x-msvideo",
        // Theme music and soundtracks.
        "m4a" => "audio/mp4",
        "mp3" => "audio/mpeg",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        "aac" => "audio/aac",
        _ => return None,
    })
}

/// A file kept with a storage service, passed on as the service gives it: the whole of it, or the range asked
/// for. Asked only how large it is (HEAD), the server answers from what the service listed.
pub(crate) async fn serve(app: &AppState, path: &str, method: &Method, range: Option<String>) -> Result<Response> {
    let stamp = blocking(|| app.cloud.stamp(path))?;
    let kind = mime_of(path).unwrap_or("application/octet-stream");
    let mut res = if *method == Method::HEAD {
        let mut res = Response::new(Body::empty());
        res.headers_mut().insert(header::CONTENT_LENGTH, HeaderValue::from(stamp.size));
        res
    } else {
        let (cloud, at) = (app.cloud.clone(), path.to_string());
        let opened = tokio::task::spawn_blocking(move || cloud.open(&at, range.as_deref())).await??;
        let mut res = Response::new(crate::portal::relay::body_from(opened.reader));
        *res.status_mut() = StatusCode::from_u16(opened.status).unwrap_or(StatusCode::OK);
        if let Some(length) = opened.length {
            res.headers_mut().insert(header::CONTENT_LENGTH, HeaderValue::from(length));
        }
        match opened.range.as_deref().map(HeaderValue::from_str) {
            Some(Ok(range)) => {
                res.headers_mut().insert(header::CONTENT_RANGE, range);
            }
            // A range past the end: the player is told where the end is.
            _ if opened.status == 416 => {
                if let Ok(whole) = HeaderValue::from_str(&format!("bytes */{}", stamp.size)) {
                    res.headers_mut().insert(header::CONTENT_RANGE, whole);
                }
            }
            _ => {}
        }
        res
    };
    res.headers_mut().insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));
    Ok(res)
}

/// `GET /cloud-read/{secret}/{path}`: how ffmpeg and ffprobe, started by this server, read a file kept with a
/// storage service. It answers this machine alone, and only what was told to those two (see `cloud::input`): to
/// everyone else there is no such page.
pub async fn read(
    State(app): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    Path((secret, path)): Path<(String, String)>,
    req: Request,
) -> Result<Response> {
    // Straight from this machine: what a proxy passed on came from somewhere else, whatever word it carries.
    if !app.cloud.admits(&secret, peer.ip()) || crate::access::has_proxy_headers(req.headers()) || !crate::cloud::is_cloud_str(&path) {
        return Err(AppError::not_found("not found"));
    }
    let range = req.headers().get(header::RANGE).and_then(|v| v.to_str().ok()).map(str::to_string);
    serve(&app, &path, req.method(), range).await
}
