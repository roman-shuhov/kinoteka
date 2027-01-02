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

pub async fn play_on(State(app): State<AppState>, Extension(who): Extension<Who>, Json(mut req): Json<PlayOn>) -> Result<Json<Value>> {
    let by = who.user.as_ref().map(|u| u.name.clone()).or_else(|| who.device.as_ref().map(|d| d.name.clone()));
    if [req.file != 0, req.portal.is_some(), req.channel.is_some(), req.clip.is_some()].iter().filter(|given| **given).count() > 1 {
        return Err(AppError::bad("one thing at a time: a file, a film of the provider's library, a channel or a video by its address"));
    }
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
    if req.channel.is_some() {
        // A channel of live television: whoever may tune in may put it on a television.
        return Ok(Json(cast::play(&app, req, by).await?));
    }
    if let Some(address) = req.clip.clone() {
        // One of the server's own short videos, found by the rule its own address answers by.
        req.found = Some(clip_of(&app, &address).await?);
        return Ok(Json(cast::play(&app, req, by).await?));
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

/// One of the server's own short videos, by the address a client plays it from: a video of a collection's page
/// (`/api/v1/collections/{id}/media/{n}`), or the trailer the calendar pulled for a title it was looked at
/// (`/api/v1/calendar/films/{tmdb}/trailer`, with `kind=show` for a show's). Whatever stands before `/api/v1/` in
/// the address, and whatever else follows its `?`, is not looked at. What plays is told of by the address as it was
/// given, from `/api/v1/` on, so that whoever asked knows it again.
async fn clip_of(app: &AppState, address: &str) -> Result<cast::Clip> {
    let no = || AppError::bad("only a video this server plays by that address goes to a television");
    let rest = address.find("/api/v1/").map(|at| &address[at + "/api/v1/".len()..]).ok_or_else(no)?;
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let parts: Vec<&str> = path.trim_end_matches('/').split('/').collect();
    let number = |text: &str| text.parse::<i64>().map_err(|_| no());
    match parts.as_slice() {
        ["collections", collection, "media", media] => {
            let (collection, media) = (number(collection)?, number(media)?);
            let (path, title, line) = blocking(|| -> Result<(std::path::PathBuf, String, Option<String>)> {
                let c = app.db.get()?;
                let (path, what, _) = crate::subjects::media_file(&c, collection, media)?;
                if !matches!(what.as_str(), "trailer" | "interview" | "documentary") {
                    return Err(AppError::bad("only video can be played on a television"));
                }
                let label: Option<String> =
                    c.query_row("SELECT label FROM subject_media WHERE id=?1", [media], |r| r.get(0)).unwrap_or(None);
                let whose = crate::subjects::of_collection(&c, collection)?.map(|s| s.name);
                let title = label.map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).unwrap_or_else(|| {
                    let mut word = what.clone();
                    if let Some(first) = word.get_mut(..1) {
                        first.make_ascii_uppercase();
                    }
                    word
                });
                Ok((path, title, whose))
            })?;
            if !path.is_file() {
                return Err(AppError::not_found("the file is missing in the data folder"));
            }
            Ok(cast::Clip { address: format!("/api/v1/{rest}"), path, title, line })
        }
        ["calendar", "films", tmdb, "trailer"] => {
            let tmdb = number(tmdb)?;
            let show = query.split('&').any(|pair| matches!(pair, "kind=show" | "kind=shows" | "kind=tv"));
            let (path, title, line) = super::calendar::trailer_on_tv(app, tmdb, show).await?;
            Ok(cast::Clip { address: format!("/api/v1/{rest}"), path, title, line })
        }
        _ => Err(no()),
    }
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
    if let Some(live) = &handed.live {
        // A channel: its playlist as it grows, and the pieces it lists. Asking is watching, as for any viewer.
        let viewer = app
            .live
            .streams
            .viewer(&live.viewer)
            .ok_or_else(|| AppError::not_found("this channel is no longer being watched here: play it again"))?;
        if name == "index.m3u8" {
            return Ok(open_to_all(play::text_response("application/vnd.apple.mpegurl", app.live.streams.playlist(&viewer).await?)));
        }
        if name == "poster.jpg" {
            let logo = crate::live::logo(&app, live.channel).await?.ok_or_else(|| AppError::not_found("this channel has no picture"))?;
            return Ok(open_to_all(play::serve_path(&logo, Some("image/png"), req, "max-age=600").await));
        }
        let piece = app.live.streams.piece(&viewer, &name)?;
        let bytes = tokio::fs::read(&piece).await.map_err(|_| AppError::not_found("this moment of the channel has gone by"))?;
        viewer.flow.asked(asked.elapsed());
        return Ok(open_to_all(crate::flow::counted(play::text_response("video/mp2t", bytes), &viewer.flow)));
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
        // One of the server's own short videos, as it is.
        ("film", None) if handed.clip.is_some() => {
            let path = handed.clip.clone().unwrap_or_default();
            play::serve_path(&path, Some(handed.mime), req, "no-cache").await
        }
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
