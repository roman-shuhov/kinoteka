//! Playback: negotiation, direct streaming, HLS, subtitles and images.

use super::{blocking, AppState};
use crate::error::{AppError, Result};
use crate::flow::counted;
use crate::images::Rendered;
use crate::media::decide::{decide, quality_options, quality_rates, refused, source_told, Method, PlayRequest, TranscodeSpec, ORIGINAL};
use crate::media::subs;
use crate::media::tools::{Converts, Tools};
use crate::model::{self, FileRow};
use crate::scan::probe::Probe;
use axum::body::Body;
use axum::extract::{Path, Query, Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use rusqlite::OptionalExtension;
use serde::Deserialize;
use serde_json::{json, Value};
use tower::ServiceExt;
use tower_http::services::ServeFile;

fn load_file(app: &AppState, id: i64) -> Result<FileRow> {
    blocking(|| -> Result<FileRow> { model::get_file(&*app.db.get()?, id)?.ok_or_else(|| AppError::not_found("file not found")) })
}

/// Serves a file from disk with Range and conditional-request support.
pub(crate) async fn serve_path(path: &std::path::Path, mime: Option<&str>, req: Request, cache: &'static str) -> Response {
    let service = match mime.and_then(|m| m.parse::<mime::Mime>().ok()) {
        Some(m) => ServeFile::new_with_mime(path, &m),
        None => ServeFile::new(path),
    };
    match service.oneshot(req).await {
        Ok(res) => {
            let mut res = res.into_response();
            res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
            res
        }
        Err(e) => match e {},
    }
}

/// The untouched file, for direct play and downloads. With `?play=` and the id its playback was given, what goes
/// out is counted for `GET /plays/{id}`.
pub async fn stream(State(app): State<AppState>, Path(id): Path<i64>, req: Request) -> Result<Response> {
    let asked = std::time::Instant::now();
    let play = req.uri().query().and_then(|q| q.split('&').find_map(|pair| pair.strip_prefix("play=")));
    let play = play.and_then(|p| app.plays.get(p)).filter(|p| p.file == id && p.session.is_none());
    // A playback handed out the address after the PIN was asked for, where the title needs one; asked for without
    // one, the file itself asks.
    if play.is_none() {
        if let Some(who) = req.extensions().get::<crate::auth::Who>() {
            blocking(|| crate::pin::guard_file(&app, who, id))?;
        }
    }
    let file = load_file(&app, id)?;
    // A demo's film kept on its media host is fetched from there.
    if let Some(url) = app.cfg.demo.as_ref().and_then(|d| d.media_url(&file.path)) {
        let mut res = StatusCode::FOUND.into_response();
        res.headers_mut().insert(header::LOCATION, HeaderValue::from_str(&url).map_err(|_| AppError::not_found("no such film"))?);
        res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=3600"));
        return Ok(res);
    }
    // A film kept with a storage service is asked of the service, by the range the player asks for.
    let res = if crate::cloud::is_cloud_str(&file.path) {
        let range = req.headers().get(header::RANGE).and_then(|v| v.to_str().ok()).map(str::to_string);
        super::cloud::serve(&app, &file.path, req.method(), range).await?
    } else {
        let path = std::path::Path::new(&file.path);
        // Browsers refuse QuickTime's own type even when they can play the content.
        let mime = match crate::scan::names::ext_of(path).as_str() {
            "mov" | "m4v" | "mp4" => Some("video/mp4"),
            "mkv" => Some("video/x-matroska"),
            "ts" | "m2ts" | "mts" => Some("video/mp2t"),
            // Theme music and soundtracks.
            "m4a" => Some("audio/mp4"),
            "mp3" => Some("audio/mpeg"),
            "ogg" | "oga" | "opus" => Some("audio/ogg"),
            "flac" => Some("audio/flac"),
            "wav" => Some("audio/wav"),
            "aac" => Some("audio/aac"),
            _ => None,
        };
        serve_path(path, mime, req, "private, no-cache").await
    };
    Ok(match play {
        Some(play) => {
            play.flow.asked(asked.elapsed());
            counted(res, &play.flow)
        }
        None => res,
    })
}

pub async fn playback(
    State(app): State<AppState>,
    Extension(who): Extension<crate::auth::Who>,
    Path(id): Path<i64>,
    Json(req): Json<PlayRequest>,
) -> Result<Json<Value>> {
    let file = load_file(&app, id)?;
    blocking(|| crate::pin::guard_file(&app, &who, id))?;
    // The owner sees which device watched what. Asking again to change sound or quality is no new film.
    note(&app, &who, &file, "play");
    Ok(Json(plan(&app, &file, &req, Some(who.seen.home)).await?))
}

/// `POST /files/{id}/keep`: a paired app takes a film with it, to watch where it cannot reach the server. It is
/// answered as for watching (the file as it is, or a conversion in the quality asked for) with what the whole of it
/// comes to, and fetches every piece of it in its own time: the file by ranges, a conversion segment by segment
/// (the playlist lists them all). Asked again with `start`, a conversion goes on from there under the same
/// `variant`, however long ago it was begun. Only for a device that may watch away from home: keeping a film is
/// taking it out of the house.
pub async fn keep(
    State(app): State<AppState>,
    Extension(who): Extension<crate::auth::Who>,
    Path(id): Path<i64>,
    Json(req): Json<PlayRequest>,
) -> Result<Json<Value>> {
    let device =
        who.device.as_ref().ok_or_else(|| AppError::Forbidden("only a paired app keeps films to watch without the server".into()))?;
    if !device.outside {
        return Err(AppError::Forbidden(
            "this device watches at home only: the owner lets it take films along in Settings, under Phones and other devices".into(),
        ));
    }
    let file = load_file(&app, id)?;
    // A film kept on a phone plays there without the server: its PIN is asked for once, now.
    blocking(|| crate::pin::guard_file(&app, &who, id))?;
    // A film to keep is the file as it is or a conversion, never the film's own picture repackaged: keeping was
    // built on a conversion's pieces, each as long as the next, and no app has kept a copy's pieces yet.
    let mut out = plan(&app, &file, &req, None).await?;
    // Nothing is counted as watched: the owner sees that the film was taken along, and by which device.
    note(&app, &who, &file, "kept");
    let (total, estimate) = match out.get("session").and_then(Value::as_str).and_then(|id| app.hls.peek(id)) {
        Some(session) => (session.whole(), true),
        None => (file.size.max(0) as u64, false),
    };
    out["total"] = json!(total);
    out["estimate"] = json!(estimate);
    Ok(Json(out))
}

/// Writes down that a device began `what` with a film (`play` here, `kept` to watch later), once for the few
/// minutes in which it may ask again.
fn note(app: &AppState, who: &crate::auth::Who, file: &FileRow, what: &str) {
    let Some(device) = &who.device else { return };
    let (item, seen) = (file.item_id, &who.seen);
    let _ = blocking(|| -> Result<()> {
        let c = app.db.get()?;
        if !crate::devices::started_lately(&c, device.id, item, what, seen) {
            crate::devices::log(&c, device.id, what, Some(item), Some(file.id), seen)?;
        }
        Ok(())
    });
}

/// Decides how a file is played (`decide`), wherever it is kept. One kept with a storage service is there while
/// the service lists it, and is converted from the server's own address for it: what a player asks for is asked of
/// the service, and nothing of where the server reads it is told or logged.
pub(crate) fn decide_for(
    app: &AppState,
    file: &FileRow,
    probe: &Probe,
    req: &PlayRequest,
    tools: &Tools,
    hw_allowed: bool,
) -> Result<crate::media::decide::Decision> {
    let path = std::path::Path::new(&file.path);
    let Some((before, address)) = crate::cloud::input(path) else {
        if crate::cloud::is_cloud(path) || !path.is_file() {
            return Err(AppError::not_found("the media file is missing on disk"));
        }
        return Ok(decide(probe, path, req, tools, hw_allowed));
    };
    blocking(|| app.cloud.stamp(&file.path))?;
    let mut decision = decide(probe, std::path::Path::new(&address), req, tools, hw_allowed);
    if let Method::Transcode(spec) = &mut decision.method {
        spec.input = before;
    }
    Ok(decision)
}

/// How a file reaches whoever asks for it: as it is, its picture as it is in another wrapping, or converted, with
/// what a player needs to know of each. `watched_from` says whether it is asked for at home, by someone who watches
/// it now: only then may the picture be passed on untouched (`pass_on`), away from home only that of a film no
/// larger than a conversion. `None` is a film asked for to keep.
async fn plan(app: &AppState, file: &FileRow, req: &PlayRequest, watched_from: Option<bool>) -> Result<Value> {
    let Some(probe) = file.probe.clone() else {
        return Err(AppError::unavailable("this file has not been analysed yet (or ffprobe could not read it)"));
    };
    let tools = app.probed_tools().await;
    let hw_allowed = blocking(|| app.db.setting_or("transcode.hwaccel", "auto")) != "off";
    let mut decision = decide_for(app, file, &probe, req, &tools, hw_allowed)?;
    if app.cfg.demo.is_some() {
        // A demo converts nothing: its films are made to be played as they are, by every player.
        decision.method = Method::Direct;
    }
    if let (Method::Transcode(spec), Some(home)) = (&mut decision.method, watched_from) {
        // A server that converts nothing has no smaller picture to send away from home than the film's own.
        let home = home || tools.converts == Converts::Nothing;
        if !pass_on(app, &tools, spec, &probe, file.id, home) && spec.may_copy && !spec.no_bigger && !home {
            decision.reasons.push("away from home a film this large is converted, so that no more is sent than before".into());
        }
    }
    if let Some(why) = refused(&tools, &decision) {
        return Err(AppError::unavailable(why));
    }

    let qualities = match (&probe.video, &app.cfg.demo) {
        (Some(v), None) => quality_options(v.height),
        _ => Vec::new(),
    };
    let mut out = json!({
        "file_id": file.id,
        "item_id": file.item_id,
        "duration": probe.duration,
        "audio": model::audio_list(file),
        "audio_selected": decision.audio_ord,
        "subtitles": model::subtitle_list(file),
        "chapters": probe.chapters,
        "quality_kbps": quality_rates(&qualities),
        "qualities": qualities,
        "source": source_told(&probe, file.size),
        "reasons": decision.reasons,
    });
    let o = out.as_object_mut().unwrap();
    match decision.method {
        Method::Direct => {
            // The id in the address is what the file's bytes are counted under as they go out.
            let play = crate::util::random_hex(8);
            app.plays.begin(&play, file.id, file.item_id, None, file.size);
            o.insert("method".into(), json!("direct"));
            o.insert("url".into(), json!(format!("/api/v1/files/{}/stream?play={play}", file.id)));
            o.insert("play".into(), json!(play));
            o.insert("variant".into(), json!(ORIGINAL));
        }
        Method::Transcode(spec) => {
            // A picture that is passed on untouched needs no encoder for it.
            if tools.ffmpeg.is_none() || (spec.copy.is_none() && !(tools.libx264 || tools.vaapi_device.is_some())) {
                return Err(AppError::unavailable(
                    "this file needs transcoding, but ffmpeg with H.264 encoding is not available on the server",
                ));
            }
            let info = spec.describe();
            let duration = spec.duration;
            o.insert("variant".into(), json!(spec.variant(file.id, file.size)));
            let session = app.hls.create(file.item_id, file.id, *spec, req.start.unwrap_or(0.0)).await;
            app.plays.begin(&session.id, file.id, file.item_id, Some(session.id.clone()), file.size);
            o.insert("method".into(), json!("hls"));
            o.insert("session".into(), json!(session.id));
            o.insert("play".into(), json!(session.id));
            o.insert("url".into(), json!(format!("/api/v1/hls/{}/master.m3u8", session.id)));
            o.insert("transcode".into(), info);
            o.insert("duration".into(), json!(duration));
        }
    }
    Ok(out)
}

/// Has the picture passed on untouched instead of converted, where the film, this ffmpeg and the owner allow it
/// (`transcode.copy`, on unless switched off). A device that is not at `home` gets it only for a film no larger
/// than a conversion may be: passing pictures on must not send more out of the house than converting them did.
/// Says whether the picture is passed on.
pub(crate) fn pass_on(app: &AppState, tools: &Tools, spec: &mut TranscodeSpec, probe: &Probe, file: i64, home: bool) -> bool {
    tools.remux
        && spec.may_copy
        && (home || spec.no_bigger)
        && blocking(|| app.db.setting_or("transcode.copy", "auto") != "off" && app.hls.pass_on(spec, probe, file))
}

pub(crate) fn text_response(mime: &'static str, body: impl Into<Body>) -> Response {
    let mut res = Response::new(body.into());
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    res
}

pub async fn hls_file(State(app): State<AppState>, Path((sid, file)): Path<(String, String)>) -> Result<Response> {
    let asked = std::time::Instant::now();
    let res = hls_answer(&app, &sid, &file).await?;
    // The segments are the film; the two playlists are a few words about it.
    Ok(match app.plays.get(&sid).filter(|_| file.ends_with(".ts")) {
        Some(play) => {
            play.flow.asked(asked.elapsed());
            counted(res, &play.flow)
        }
        None => res,
    })
}

/// `GET /plays/{id}`: how a film a browser or an app plays itself is going out, under the id its playback was
/// given. A player times this call for its own distance to the server.
pub async fn play_flow(State(app): State<AppState>, Path(id): Path<String>) -> Result<Json<Value>> {
    let play = app.plays.get(&id).ok_or_else(|| AppError::not_found("this film is not being counted (any more)"))?;
    Ok(Json(json!({
        "file": play.file,
        "item": play.item,
        "method": if play.session.is_some() { "hls" } else { "direct" },
        "flow": crate::flow::told(&play.flow, play.session.as_deref(), &app.hls, play.bytes),
    })))
}

/// A playlist or a segment of a conversion.
pub(crate) async fn hls_answer(app: &AppState, sid: &str, file: &str) -> Result<Response> {
    let session = app.hls.get(sid).ok_or_else(|| AppError::not_found("playback session expired"))?;
    match file {
        "master.m3u8" => Ok(text_response("application/vnd.apple.mpegurl", session.spec.master_playlist())),
        "index.m3u8" => Ok(text_response("application/vnd.apple.mpegurl", session.spec.media_playlist())),
        name => {
            let n: u32 = name
                .strip_prefix("seg-")
                .and_then(|s| s.strip_suffix(".ts"))
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| AppError::not_found("no such file in this session"))?;
            let path = session.segment(&app.hls, n).await?;
            let bytes = tokio::fs::read(&path).await?;
            Ok(text_response("video/mp2t", bytes))
        }
    }
}

pub async fn hls_close(State(app): State<AppState>, Path(sid): Path<String>) -> Json<Value> {
    app.plays.end(&sid);
    app.hls.close(&sid).await;
    Json(json!({ "ok": true }))
}

pub async fn sessions(State(app): State<AppState>) -> Json<Value> {
    Json(json!({ "sessions": app.hls.list().await }))
}

pub async fn subtitle(State(app): State<AppState>, Path((id, track)): Path<(i64, String)>) -> Result<Response> {
    let file = load_file(&app, id)?;
    let vtt = subtitle_vtt(&app, &file, &track).await?;
    let mut res = text_response("text/vtt; charset=utf-8", vtt);
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=3600"));
    Ok(res)
}

/// A subtitle track of a file as WebVTT: `s<n>` a file beside it, `e<index>` one inside it.
pub(crate) async fn subtitle_vtt(app: &AppState, file: &FileRow, track: &str) -> Result<Vec<u8>> {
    let track = track.trim_end_matches(".vtt");
    let vtt = if let Some(n) = track.strip_prefix('s').and_then(|n| n.parse::<usize>().ok()) {
        let side = file.sidecars.get(n).ok_or_else(|| AppError::not_found("subtitle not found"))?;
        if crate::cloud::is_cloud_str(&side.path) {
            // One beside a film at a storage service is fetched from there, once.
            let stamp = blocking(|| app.cloud.stamp(&side.path))?;
            if stamp.size > subs::SIDECAR_MOST {
                return Err(AppError::bad("subtitle file is too large"));
            }
            let (cloud, at) = (app.cloud.clone(), side.path.clone());
            subs::sidecar_vtt_of(&app.cfg, std::path::Path::new(&side.path), stamp.mtime, stamp.size, || async move {
                tokio::task::spawn_blocking(move || cloud.bytes(&at, subs::SIDECAR_MOST)).await?
            })
            .await?
        } else {
            subs::sidecar_vtt(&app.cfg, std::path::Path::new(&side.path)).await?
        }
    } else if let Some(index) = track.strip_prefix('e').and_then(|n| n.parse::<u32>().ok()) {
        let ok = file.probe.as_ref().is_some_and(|p| p.subs.iter().any(|s| s.index == index && s.text));
        if !ok {
            return Err(AppError::not_found("subtitle track not found or not text-based"));
        }
        // Every text track of the film: read out together when the whole film must be read for one of them.
        let text: Vec<u32> = file.probe.as_ref().map(|p| p.subs.iter().filter(|s| s.text).map(|s| s.index).collect()).unwrap_or_default();
        let stored = match crate::cloud::is_cloud_str(&file.path) {
            true => Some(blocking(|| app.cloud.stamp(&file.path))?),
            false => None,
        };
        subs::embedded_vtt(&app.cfg, std::path::Path::new(&file.path), stored, index, &text).await?
    } else {
        return Err(AppError::not_found("subtitle not found"));
    };
    Ok(vtt)
}

#[derive(Deserialize)]
pub struct ImageQuery {
    #[serde(default)]
    pub(crate) w: Option<u32>,
}

pub(crate) async fn send_rendered(r: Rendered, req: Request) -> Response {
    serve_path(&r.path, Some(r.mime), req, "private, max-age=600").await
}

/// An artwork row (poster, backdrop…) at the requested width.
pub async fn image(State(app): State<AppState>, Path(id): Path<i64>, Query(q): Query<ImageQuery>, req: Request) -> Result<Response> {
    let path: String = blocking(|| -> Result<Option<String>> {
        Ok(app.db.get()?.query_row("SELECT path FROM images WHERE id=?1", [id], |r| r.get(0)).optional()?)
    })?
    .ok_or_else(|| AppError::not_found("image not found"))?;
    let r = app.images.resized(&picture_file(&app, &path).await?, q.w.unwrap_or(780)).await?;
    Ok(send_rendered(r, req).await)
}

/// Where a picture is read from: the file itself, or, of one kept beside a film at a storage service, a copy of
/// it fetched once into the cache (and again when the service lists it as changed).
pub(crate) async fn picture_file(app: &AppState, path: &str) -> Result<std::path::PathBuf> {
    if !crate::cloud::is_cloud_str(path) {
        return Ok(std::path::PathBuf::from(path));
    }
    let stamp = blocking(|| app.cloud.stamp(path)).map_err(|_| AppError::not_found("image file is gone"))?;
    let ext = crate::scan::names::ext_of(std::path::Path::new(path));
    let name = crate::util::sha256_hex(format!("{path}|{}|{}", stamp.mtime, stamp.size).as_bytes());
    let kept = app.cfg.cache_dir().join("stored").join(&name[..2]).join(format!("{}.{ext}", &name[..32]));
    if tokio::fs::try_exists(&kept).await.unwrap_or(false) {
        return Ok(kept);
    }
    let (cloud, at) = (app.cloud.clone(), path.to_string());
    let bytes = tokio::task::spawn_blocking(move || cloud.bytes(&at, crate::cloud::SMALL)).await??;
    if let Some(parent) = kept.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let tmp = kept.with_extension(format!("tmp{}", crate::util::random_hex(4)));
    tokio::fs::write(&tmp, &bytes).await?;
    tokio::fs::rename(&tmp, &kept).await?;
    Ok(kept)
}

pub async fn person_image(State(app): State<AppState>, Path(id): Path<i64>, Query(q): Query<ImageQuery>, req: Request) -> Result<Response> {
    let path: String = blocking(|| -> Result<Option<String>> {
        Ok(app.db.get()?.query_row("SELECT image FROM people WHERE id=?1", [id], |r| r.get::<_, Option<String>>(0)).optional()?.flatten())
    })?
    .ok_or_else(|| AppError::not_found("no image for this person"))?;
    let r = app.images.resized(std::path::Path::new(&path), q.w.unwrap_or(320)).await?;
    Ok(send_rendered(r, req).await)
}

async fn frame_of(app: &AppState, file: &FileRow, w: u32) -> Result<Rendered> {
    let (duration, hdr) = file.probe.as_ref().map(|p| (p.duration, p.video.as_ref().is_some_and(|v| v.hdr))).unwrap_or((0.0, false));
    let tonemap = hdr && app.probed_tools().await.tonemap;
    app.images.frame(std::path::Path::new(&file.path), duration, tonemap, w).await
}

/// A still of a file's video, for an extra's card: cut once and kept.
pub async fn file_frame(State(app): State<AppState>, Path(id): Path<i64>, Query(q): Query<ImageQuery>, req: Request) -> Result<Response> {
    let file = load_file(&app, id)?;
    let r = frame_of(&app, &file, q.w.unwrap_or(480)).await?;
    Ok(send_rendered(r, req).await)
}

enum ThumbSource {
    Image(String),
    Photo(FileRow),
    Frame(FileRow),
    None,
}

/// Picks what represents an item visually: its artwork, the photo itself, a
/// frame of an episode or a home video, or for an album one of the things in it.
///
/// Nothing is cut out of a film, nor shown for a show or a season. Picking a
/// frame takes a second or two a title, more from a network share, and a page
/// of films without artwork held up every page asked for after it. Such a title
/// has no picture, and a client writes its name on an empty card. An episode is
/// another matter: one of its moments is what tells it from the next, and its
/// frame is cut once, on the show's page, and kept.
fn thumb_source(conn: &rusqlite::Connection, id: i64, depth: u8) -> rusqlite::Result<ThumbSource> {
    let Some(kind) = conn.query_row("SELECT kind FROM items WHERE id=?1", [id], |r| r.get::<_, String>(0)).optional()? else {
        return Ok(ThumbSource::None);
    };
    // The wide picture it was given before its background, and a poster, which is upright, only after both.
    let art = |kinds: &str| -> rusqlite::Result<Option<String>> {
        conn.query_row(
            &format!(
                "SELECT path FROM images m WHERE item_id=?1 AND kind IN ({kinds})
                 ORDER BY (kind='thumb') DESC, (kind='backdrop') DESC, selected DESC, prio, {}, ord, id LIMIT 1",
                crate::model::IN_ITS_LANGUAGE
            ),
            [id],
            |r| r.get(0),
        )
        .optional()
    };
    match kind.as_str() {
        "photo" => Ok(model::main_file(conn, id)?.map(ThumbSource::Photo).unwrap_or(ThumbSource::None)),
        // A home video has nothing but itself to show; an episode its own moment, where it has no thumbnail.
        "video" | "episode" => {
            if let Some(p) = art("'thumb'")? {
                return Ok(ThumbSource::Image(p));
            }
            Ok(model::main_file(conn, id)?.map(ThumbSource::Frame).unwrap_or(ThumbSource::None))
        }
        // Each by its own artwork: `model::summary_from_row` says by the same rules whether there is any.
        "movie" => Ok(art("'thumb','backdrop'")?.map_or(ThumbSource::None, ThumbSource::Image)),
        "show" | "season" => Ok(art("'thumb','backdrop','poster'")?.map_or(ThumbSource::None, ThumbSource::Image)),
        _ => {
            if let Some(p) = art("'thumb','backdrop','poster'")? {
                return Ok(ThumbSource::Image(p));
            }
            if depth >= 3 {
                return Ok(ThumbSource::None);
            }
            // An album's cover: its newest photo, or home video.
            let child: Option<i64> = conn
                .query_row(
                    "SELECT id FROM items WHERE parent_id=?1 ORDER BY (kind='photo') DESC,
                       CASE WHEN kind IN ('photo','video') THEN -COALESCE(taken_at, 0) ELSE COALESCE(index_number, 0) END, id LIMIT 1",
                    [id],
                    |r| r.get(0),
                )
                .optional()?;
            match child {
                Some(c) => thumb_source(conn, c, depth + 1),
                None => Ok(ThumbSource::None),
            }
        }
    }
}

/// The picture that stands for an item, at most `w` pixels wide: its artwork, the photo, a frame of a home video,
/// or an album's cover; `None` when there is nothing to show.
pub(crate) async fn thumb_of(app: &AppState, id: i64, w: u32) -> Result<Option<Rendered>> {
    let source = blocking(|| -> Result<ThumbSource> { Ok(thumb_source(&*app.db.get()?, id, 0)?) })?;
    Ok(Some(match source {
        ThumbSource::Image(p) => app.images.resized(&picture_file(app, &p).await?, w).await?,
        ThumbSource::Photo(f) => app.images.resized(std::path::Path::new(&f.path), w).await?,
        ThumbSource::Frame(f) => frame_of(app, &f, w).await?,
        ThumbSource::None => return Ok(None),
    }))
}

pub async fn item_thumb(State(app): State<AppState>, Path(id): Path<i64>, Query(q): Query<ImageQuery>, req: Request) -> Result<Response> {
    match thumb_of(&app, id, q.w.unwrap_or(480)).await? {
        Some(r) => Ok(send_rendered(r, req).await),
        None => Ok(StatusCode::NOT_FOUND.into_response()),
    }
}

/// A photo at the requested width; `w=0` is the full-resolution image in a
/// format every browser can show.
pub async fn item_photo(State(app): State<AppState>, Path(id): Path<i64>, Query(q): Query<ImageQuery>, req: Request) -> Result<Response> {
    let file = blocking(|| -> Result<Option<FileRow>> { Ok(model::main_file(&*app.db.get()?, id)?) })?
        .ok_or_else(|| AppError::not_found("photo not found"))?;
    let r = app.images.resized(std::path::Path::new(&file.path), q.w.unwrap_or(1920)).await?;
    Ok(send_rendered(r, req).await)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;

    /// What a list of titles says about a title's picture, and what the picture's address then sends, are decided in
    /// two places: here and in `model::summary_from_row`. They agree for every kind of title, with artwork and
    /// without, and only a home video or an episode is ever shown by a frame cut out of it, never a film.
    #[test]
    fn a_title_says_it_has_a_picture_exactly_when_there_is_one_to_send() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::db::Db::open(&dir.path().join("k.db")).unwrap();
        let c = db.get().unwrap();
        c.execute("INSERT INTO libraries(id, name, kind, created_at) VALUES(1, 'L', 'movies', 0)", []).unwrap();
        let next = std::cell::Cell::new(0i64);
        let title = |kind: &str, parent: Option<i64>, art: &[&str], file: bool| -> i64 {
            let id = next.get() + 1;
            next.set(id);
            c.execute(
                "INSERT INTO items(id, library_id, parent_id, root_id, kind, path, title, sort_title, search, taken_at, added_at, updated_at)
                 VALUES(?1, 1, ?2, ?2, ?3, ?4, 't', 't', 't', ?1, 0, 0)",
                params![id, parent, kind, format!("p{id}")],
            )
            .unwrap();
            for a in art {
                c.execute(
                    "INSERT INTO images(item_id, kind, source, path) VALUES(?1, ?2, 'local', ?3)",
                    params![id, a, format!("/art/{id}-{a}.jpg")],
                )
                .unwrap();
            }
            if file {
                c.execute("INSERT INTO files(item_id, path, size, mtime) VALUES(?1, ?2, 1, 1)", params![id, format!("/m/{id}.mkv")])
                    .unwrap();
            }
            id
        };
        let sends = |id: i64| match thumb_source(&c, id, 0).unwrap() {
            ThumbSource::Image(path) => path,
            ThumbSource::Photo(_) => "the photo".to_string(),
            ThumbSource::Frame(_) => "a frame".to_string(),
            ThumbSource::None => "nothing".to_string(),
        };
        let says = |id: i64| model::select_items(&c, "WHERE i.id=?", &[id.into()]).unwrap().remove(0).images;

        let show = title("show", None, &["poster", "backdrop"], false);
        let bare_show = title("show", None, &[], false);
        let cases = [
            // A film: its own thumbnail before its background, and never its poster, which is no wide picture.
            (title("movie", None, &[], true), "nothing"),
            (title("movie", None, &["poster"], true), "nothing"),
            (title("movie", None, &["backdrop", "poster"], true), "/art/5-backdrop.jpg"),
            (title("movie", None, &["backdrop", "thumb"], true), "/art/6-thumb.jpg"),
            // An episode: its own thumbnail, or else one of its moments, however well its show is pictured.
            (title("episode", Some(show), &[], true), "a frame"),
            (title("episode", Some(show), &["thumb"], true), "/art/8-thumb.jpg"),
            // A show or a season: its own artwork, not what an episode of it has.
            (show, "/art/1-backdrop.jpg"),
            (bare_show, "nothing"),
            (title("episode", Some(bare_show), &["thumb"], true), "/art/9-thumb.jpg"),
            (title("season", Some(show), &[], false), "nothing"),
            (title("season", Some(show), &["poster"], false), "/art/11-poster.jpg"),
            // What has nothing but itself to show: a home video, a photo, an album of them.
            (title("video", None, &[], true), "a frame"),
            (title("video", None, &["thumb"], true), "/art/13-thumb.jpg"),
            (title("photo", None, &[], true), "the photo"),
        ];
        let album = title("album", None, &[], false);
        let in_album = title("video", Some(album), &[], true);
        for (id, sent) in cases.into_iter().chain([(album, "a frame"), (in_album, "a frame")]) {
            assert_eq!(sends(id), sent, "what stands for title {id}");
            assert_eq!(says(id).thumb.is_some(), sent != "nothing", "what title {id} says of its picture");
        }
        // A frame is a home video's background too; a film or an episode without a background of its own, or of its
        // show, has none.
        assert_eq!(says(12).backdrop.as_deref().and_then(|b| b.split("?v=").next()), Some("/api/v1/items/12/thumb"));
        assert_eq!((says(2 + 1).backdrop, says(4).backdrop), (None, None));
        assert!(says(7).backdrop.is_some() && says(7).poster.is_some() && says(9).backdrop.is_none(), "an episode borrows its show's");
    }
}
