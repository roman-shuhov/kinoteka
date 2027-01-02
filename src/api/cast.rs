//! Playing on a television: the list of televisions, the remote, and the
//! addresses a television fetches a film from.

use super::{blocking, play, AppState};
use crate::auth::Who;
use crate::cast::{self, PlayOn};
use crate::error::{AppError, Result};
use axum::extract::{Path, Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::{json, Value};

/// The televisions, each with what it plays from here, if anything.
pub async fn list(State(app): State<AppState>) -> Json<Value> {
    let playing = app.cast.status(&app.hls);
    let tvs: Vec<Value> = app
        .cast
        .tvs(&app.db)
        .into_iter()
        .map(|tv| {
            let now = playing.get(&tv.id).cloned().unwrap_or(Value::Null);
            let mut v = json!(tv);
            v["playing"] = now;
            v
        })
        .collect();
    Json(json!({ "tvs": tvs, "search_failed": app.cast.searching() }))
}

pub async fn play_on(State(app): State<AppState>, Extension(who): Extension<Who>, Json(req): Json<PlayOn>) -> Result<Json<Value>> {
    let by = who.user.as_ref().map(|u| u.name.clone()).or_else(|| who.device.as_ref().map(|d| d.name.clone()));
    if let Some(id) = req.portal {
        // A film of the provider's library: open to whoever may watch it in a browser, by the same rule.
        super::portal::not_hidden(&app, id)?;
        let answer = cast::play(&app, req, by).await?;
        app.events.emit(
            "portal.started",
            json!({ "id": id, "title": answer["playing"]["title"], "how": "television", "television": answer["tv"], "address": who.seen.ip.to_string() }),
        );
        return Ok(Json(answer));
    }
    let file = req.file;
    blocking(|| crate::pin::guard_file(&app, &who, file))?;
    if who.device.is_some() && !blocking(|| app.db.get().map(|c| crate::devices::file_is_media(&c, file)).unwrap_or(false)) {
        return Err(AppError::Forbidden("apps show films and videos; photos stay on the web client at home".into()));
    }
    let answer = cast::play(&app, req, by).await?;
    if let Some(device) = &who.device {
        note_television(&app, device.id, file, &who);
    }
    Ok(Json(answer))
}

/// Writes down that a device played a film on a television, for the owner's list. The same film handed over again
/// within minutes from the same side, for other sound, subtitles or quality, is no new film.
fn note_television(app: &AppState, device: i64, file: i64, who: &Who) {
    let _ = blocking(|| -> Result<()> {
        let c = app.db.get()?;
        let item: Option<i64> = c.query_row("SELECT item_id FROM files WHERE id=?1", [file], |r| r.get(0)).ok();
        if item.is_some_and(|item| crate::devices::started_lately(&c, device, item, "television", &who.seen)) {
            return Ok(());
        }
        crate::devices::log(&c, device, "television", item, Some(file), &who.seen)
    });
}

#[derive(Deserialize)]
pub struct Control {
    tv: String,
    action: String,
    #[serde(default)]
    position: Option<f64>,
}

/// A phone away from home plays a film on a television near it, which it drives itself: the server cannot reach that
/// television, so the phone fetches the film here and hands it on.
pub async fn away_start(
    State(app): State<AppState>,
    Extension(who): Extension<Who>,
    Json(req): Json<cast::AwayStart>,
) -> Result<Json<Value>> {
    let device = who.device.as_ref().ok_or_else(|| AppError::Forbidden("only the apps play on a television through themselves".into()))?;
    // A television the server reaches itself is played on by the server, from wherever the phone is: the phone is
    // told which one it is, and hands the film to the server. Any other goes through the phone, at home too (on a
    // network the server does not see) or through a VPN.
    let reached = blocking(|| app.cast.reached(&app.db, req.tv_id.as_deref(), req.tv_address.as_deref(), who.seen.home));
    if let Some(tv) = reached {
        return Err(AppError::Conflict("the server plays on this television itself".into(), json!({ "tv": tv.id, "name": tv.name })));
    }
    let file = req.file;
    blocking(|| crate::pin::guard_file(&app, &who, file))?;
    if !blocking(|| app.db.get().map(|c| crate::devices::file_is_media(&c, file)).unwrap_or(false)) {
        return Err(AppError::Forbidden("apps show films and videos; photos stay on the web client at home".into()));
    }
    let answer = cast::away_start(&app, device.id, req).await?;
    note_television(&app, device.id, file, &who);
    Ok(Json(answer))
}

/// How the television a phone drives away from home plays, every few seconds and at each change.
pub async fn away_beat(
    State(app): State<AppState>,
    Extension(who): Extension<Who>,
    Path(key): Path<String>,
    Json(beat): Json<cast::AwayBeat>,
) -> Result<Json<Value>> {
    let device = who.device.as_ref().ok_or_else(|| AppError::not_found("no such film"))?;
    Ok(Json(blocking(|| cast::away_beat(&app, device.id, &key, beat))?))
}

/// The phone stopped the television it drove away from home.
pub async fn away_end(State(app): State<AppState>, Extension(who): Extension<Who>, Path(key): Path<String>) -> Result<Json<Value>> {
    let device = who.device.as_ref().ok_or_else(|| AppError::not_found("no such film"))?;
    Ok(Json(blocking(|| cast::away_end(&app, device.id, &key))))
}

pub async fn control(State(app): State<AppState>, Json(c): Json<Control>) -> Result<Json<Value>> {
    Ok(Json(app.cast.control(&app.hls, &c.tv, &c.action, c.position)?))
}

#[derive(Deserialize)]
pub struct AddTv {
    address: String,
    #[serde(default)]
    name: String,
}

pub async fn add(State(app): State<AppState>, Json(a): Json<AddTv>) -> Result<Json<Value>> {
    let tv = app.cast.add(&app.db, &a.address, &a.name).await?;
    Ok(Json(json!({ "tv": tv })))
}

pub async fn remove(State(app): State<AppState>, Path(id): Path<String>) -> Result<Json<Value>> {
    blocking(|| app.cast.remove(&app.db, &id))?;
    Ok(Json(json!({ "ok": true })))
}

/// What a television fetches with the key it was handed: the converted
/// stream, or the file as it is, and the film's poster and subtitles.
/// Google's player on the television reads them from a page of its own, so
/// they are open to every page.
///
/// A key handed to a phone away from home opens nothing without that phone's token: the phone's relay fetches the
/// film with it, and the television near the phone never comes here.
pub async fn media(
    State(app): State<AppState>,
    Extension(who): Extension<Who>,
    Path((key, name)): Path<(String, String)>,
    req: Request,
) -> Result<Response> {
    let asked = std::time::Instant::now();
    let handed = app.cast.handed(&key).filter(|h| h.device.is_none() || h.device == who.device.as_ref().map(|d| d.id));
    if let Some(h) = &handed {
        // Whatever it asks for first, the television reaches this server.
        h.fetched.store(true, std::sync::atomic::Ordering::Relaxed);
        if h.device.is_some() {
            app.cast.heard(&key);
        }
    }
    if req.method() == Method::OPTIONS {
        return Ok(open_to_all(StatusCode::NO_CONTENT.into_response()));
    }
    let handed = handed.ok_or_else(|| AppError::not_found("this address is no longer in use"))?;
    if let Some(online) = &handed.online {
        // A film of the provider's library. Relayed, the television asks for its parts by their numbers, as a browser
        // does of `/portal/relay`: the playlists name nothing else. (A conversion is answered below, like any.)
        if let (Some(relay), Ok(n)) = (&online.relay, name.parse::<usize>()) {
            let relay =
                app.portal.relays.get(relay).ok_or_else(|| AppError::not_found("this film is no longer being played: start it again"))?;
            let range = req.headers().get(header::RANGE).and_then(|v| v.to_str().ok()).map(str::to_string);
            // What goes out is counted by the relay itself.
            return Ok(open_to_all(crate::portal::relay::part(relay, n, range).await?));
        }
        if name == "poster.jpg" {
            let picture = match online.poster {
                Some(id) => crate::portal::picture_file(&app, id).await?,
                None => None,
            };
            let path = picture.ok_or_else(|| AppError::not_found("this film has no poster"))?;
            return Ok(open_to_all(play::serve_path(&path, Some("image/jpeg"), req, "max-age=600").await));
        }
    }
    let file = || -> Result<crate::model::FileRow> {
        blocking(|| crate::model::get_file(&*app.db.get()?, handed.file)?.ok_or_else(|| AppError::not_found("file not found")))
    };
    // The film itself is counted as it goes out: its segments, or the parts of the file; not the few words around it.
    let film = match &handed.session {
        None => name == "film",
        Some(_) => name.ends_with(".ts"),
    };
    let res = match (name.as_str(), &handed.session) {
        ("film", None) => {
            let file = file()?;
            if crate::cloud::is_cloud_str(&file.path) {
                // One kept with a storage service is asked of the service, by the range the television asks for.
                let range = req.headers().get(header::RANGE).and_then(|v| v.to_str().ok()).map(str::to_string);
                let mut res = super::cloud::serve(&app, &file.path, req.method(), range).await?;
                if let Ok(kind) = HeaderValue::from_str(handed.mime) {
                    res.headers_mut().insert(header::CONTENT_TYPE, kind);
                }
                res
            } else {
                play::serve_path(std::path::Path::new(&file.path), Some(handed.mime), req, "no-cache").await
            }
        }
        ("poster.jpg", _) => {
            let path = handed.poster.clone().ok_or_else(|| AppError::not_found("this film has no poster"))?;
            let r = app.images.resized(&play::picture_file(&app, &path).await?, 600).await?;
            play::serve_path(&r.path, Some(r.mime), req, "max-age=600").await
        }
        ("subtitles.vtt", _) => {
            let track = handed.subtitle.clone().ok_or_else(|| AppError::not_found("no subtitles were chosen"))?;
            let vtt = play::subtitle_vtt(&app, &file()?, &track).await?;
            play::text_response("text/vtt; charset=utf-8", vtt)
        }
        (_, Some(sid)) => play::hls_answer(&app, sid, &name).await?,
        // A conversion the phone holds every piece of: its playlists are all that is answered of it.
        ("master.m3u8" | "index.m3u8", None) if handed.lists.is_some() => {
            let (master, index) = handed.lists.clone().unwrap_or_default();
            play::text_response("application/vnd.apple.mpegurl", if name == "master.m3u8" { master } else { index })
        }
        _ => return Err(AppError::not_found("no such file here")),
    };
    let res = if film {
        handed.flow.asked(asked.elapsed());
        crate::flow::counted(res, &handed.flow)
    } else {
        res
    };
    Ok(open_to_all(res))
}

fn open_to_all(mut res: Response) -> Response {
    let h = res.headers_mut();
    h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    h.insert(header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("GET, HEAD, OPTIONS"));
    h.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, HeaderValue::from_static("Range, Content-Type"));
    h.insert(header::ACCESS_CONTROL_EXPOSE_HEADERS, HeaderValue::from_static("Content-Length, Content-Range, Accept-Ranges"));
    h.insert("cross-origin-resource-policy", HeaderValue::from_static("cross-origin"));
    res
}
