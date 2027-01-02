//! Live television: playlists, channels and their guide, watching and recording.

use super::play::{serve_path, text_response};
use super::{blocking, AppState};
use crate::auth::Who;
use crate::error::{AppError, Result};
use crate::flow::counted;
use crate::live::stream::Want;
use crate::live::{self, dvr, Filter, Given};
use crate::media::decide::{asked_height, Caps};
use crate::util::now;
use axum::extract::{Path, Query, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};

/// `GET /live`: whether there is any television here, and how its channels are grouped. What decides whether a
/// client shows its Live TV tab at all.
pub async fn summary(State(app): State<AppState>, Extension(who): Extension<Who>) -> Result<Json<Value>> {
    let mut out = blocking(|| live::summary(&app))?;
    // At home and away: a channel is fetched by the server, for the house it is paid for, and relayed from there.
    out["watchable"] = json!(!app.cfg.offline);
    // Who may add playlists and set recordings: whoever manages the server.
    out["can_manage"] = json!(who.is_admin());
    Ok(Json(out))
}

/// `GET /live/sources`: the playlists, how each was last read, and what is being fetched right now.
pub async fn sources(State(app): State<AppState>) -> Result<Json<Value>> {
    let streams = app.live.streams.list();
    let out = blocking(|| -> Result<Value> {
        let folder = dvr::folder(&app);
        Ok(json!({
            "enabled": !app.cfg.offline,
            "sources": live::sources_json(&app)?,
            "streams": streams,
            "recordings_folder": crate::util::path_str(&folder),
            "free_bytes": crate::util::free_space(if folder.exists() { &folder } else { &app.cfg.data_dir }),
        }))
    })?;
    Ok(Json(out))
}

#[derive(Deserialize)]
pub struct SourceBody {
    #[serde(default)]
    name: Option<String>,
    /// The playlist's link…
    #[serde(default)]
    url: Option<String>,
    /// …or the playlist itself, as the file behind such a link.
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    guide_url: Option<String>,
}

/// `POST /live/sources`: adds a playlist by its link or as a file. It is read before the answer, so that a link
/// that does not hold channels is refused with the reason; its guide follows in the background.
pub async fn source_add(State(app): State<AppState>, Json(body): Json<SourceBody>) -> Result<Json<Value>> {
    // A provider's line for its library of films, pasted where playlists go: it is that library that is set.
    if let Some(line) = body.url.as_deref().map(str::trim).filter(|u| u.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("portal::"))) {
        let set = blocking(|| crate::portal::set_link(&app, line))?;
        return Ok(Json(json!({ "portal": true, "host": set["host"] })));
    }
    let app2 = app.clone();
    let added = tokio::task::spawn_blocking(move || {
        let given = match (body.url.as_deref().map(str::trim).filter(|u| !u.is_empty()), body.text.as_deref()) {
            (Some(url), _) => Given::Link(url),
            (None, Some(text)) => Given::File(text),
            (None, None) => return Err(AppError::bad("give the playlist's link, or the playlist itself")),
        };
        live::add_source(&app2, body.name.as_deref(), given, body.guide_url.as_deref())
    })
    .await??;
    if let Some(id) = added["id"].as_i64() {
        live::refresh(&app, id, false);
    }
    app.events.emit("live.source_added", json!({ "name": added["name"], "channels": added["channels"] }));
    Ok(Json(added))
}

/// `PUT /live/sources/{id}`: another name, another link, or a guide given by hand (an empty one takes it away). A
/// new link or guide is read at once.
pub async fn source_update(State(app): State<AppState>, Path(id): Path<i64>, Json(body): Json<SourceBody>) -> Result<Json<Value>> {
    let again = body.url.as_deref().is_some_and(|u| !u.trim().is_empty());
    let guide = body.guide_url.is_some();
    blocking(|| live::update_source(&app, id, body.name.as_deref(), body.url.as_deref(), body.guide_url.as_deref()))?;
    if again || guide {
        live::refresh(&app, id, again);
    }
    Ok(Json(json!({ "ok": true })))
}

/// `DELETE /live/sources/{id}`: the playlist goes, with its channels and their guide. What was recorded stays.
pub async fn source_remove(State(app): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>> {
    blocking(|| live::remove_source(&app, id))?;
    Ok(Json(json!({ "ok": true })))
}

/// `POST /live/sources/{id}/refresh`: reads the playlist and its guide again now, in the background.
pub async fn source_refresh(State(app): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>> {
    live::check_online(&app.cfg)?;
    live::refresh(&app, id, true);
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize, Default)]
pub struct ChannelsQuery {
    #[serde(default)]
    group: Option<String>,
    #[serde(default)]
    ungrouped: Option<String>,
    #[serde(default)]
    favorites: Option<String>,
    #[serde(default)]
    q: Option<String>,
    /// `3,17,204`: these channels, for a page that is already drawn to be told what they show now.
    #[serde(default)]
    ids: Option<String>,
    #[serde(default)]
    hidden: Option<String>,
    #[serde(default)]
    offset: Option<i64>,
    #[serde(default)]
    limit: Option<i64>,
    /// A moment (Unix seconds) to tell what each channel shows at, instead of now: a slice through the schedules.
    #[serde(default)]
    at: Option<i64>,
}

fn on(flag: &Option<String>) -> bool {
    matches!(flag.as_deref(), Some("1" | "true"))
}

/// `GET /live/channels`: channels in the playlist's order, each with its logo and what it shows now and next.
pub async fn channels(State(app): State<AppState>, Extension(who): Extension<Who>, Query(q): Query<ChannelsQuery>) -> Result<Json<Value>> {
    let filter = Filter {
        ungrouped: on(&q.ungrouped),
        favorites: on(&q.favorites),
        // Hidden channels are shown to whoever can show them again: with the others (`hidden=1`) or alone (`only`).
        hidden: on(&q.hidden) && who.is_admin(),
        only_hidden: q.hidden.as_deref() == Some("only") && who.is_admin(),
        group: q.group,
        q: q.q,
        ids: q.ids.as_deref().unwrap_or("").split(',').filter_map(|id| id.trim().parse().ok()).take(500).collect(),
        offset: q.offset.unwrap_or(0),
        limit: q.limit.unwrap_or(60),
    };
    let clock = now();
    // As far as a guide reaches, either way: a week back (what is kept of it is less), a month ahead.
    let at = q.at.map_or(clock, |at| at.clamp(clock - 7 * 86_400, clock + 31 * 86_400));
    let mut out = blocking(|| live::channels(&*app.db.get()?, &filter, at))?;
    // The server's own clock, which the guide's times are told by, whatever moment was asked about.
    out["now"] = json!(clock);
    Ok(Json(out))
}

#[derive(Deserialize)]
pub struct FindQuery {
    #[serde(default)]
    q: String,
    #[serde(default)]
    limit: Option<i64>,
}

/// `GET /live/programmes?q=`: programmes of every listed channel whose name has these words, from what is on now
/// onwards, soonest first.
pub async fn find_programmes(State(app): State<AppState>, Query(q): Query<FindQuery>) -> Result<Json<Value>> {
    let words: String = q.q.chars().take(100).collect();
    Ok(Json(blocking(|| live::find_programmes(&*app.db.get()?, &words, now(), q.limit.unwrap_or(100)))?))
}

#[derive(Deserialize)]
pub struct HideBody {
    hidden: bool,
    /// One channel…
    #[serde(default)]
    channel: Option<i64>,
    /// …or every channel of a group (`null` with `ungrouped` for those in none).
    #[serde(default)]
    group: Option<String>,
    #[serde(default)]
    ungrouped: bool,
}

/// `POST /live/channels/hide`: hides a channel or a whole group from every list, or shows it again.
pub async fn hide(State(app): State<AppState>, Json(body): Json<HideBody>) -> Result<Json<Value>> {
    let changed = blocking(|| -> Result<usize> {
        let c = app.db.get()?;
        Ok(match (body.channel, &body.group, body.ungrouped) {
            (Some(id), _, _) => c.execute("UPDATE live_channels SET hidden=?2 WHERE id=?1", params![id, body.hidden])?,
            (None, Some(group), _) => c.execute("UPDATE live_channels SET hidden=?2 WHERE grp=?1", params![group, body.hidden])?,
            (None, None, true) => c.execute("UPDATE live_channels SET hidden=?1 WHERE grp IS NULL", [body.hidden])?,
            (None, None, false) => return Err(AppError::bad("say which channel or which group")),
        })
    })?;
    if changed > 0 && !body.hidden && !app.cfg.offline {
        // No guide is kept for a hidden channel: one that is shown again gets its guide at the next reading, which
        // is asked for now.
        let sources = blocking(|| -> Result<Vec<i64>> {
            let c = app.db.get()?;
            c.execute("UPDATE live_sources SET guide_at=NULL, guide_tried_at=NULL", [])?;
            let mut stmt = c.prepare("SELECT id FROM live_sources")?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })?;
        for id in sources {
            live::refresh(&app, id, false);
        }
    }
    Ok(Json(json!({ "ok": true, "channels": changed })))
}

/// `GET /live/groups`: every group with how many of its channels are shown and hidden, for whoever chooses.
pub async fn groups(State(app): State<AppState>) -> Result<Json<Value>> {
    let out = blocking(|| -> Result<Vec<Value>> {
        let c = app.db.get()?;
        let mut stmt = c.prepare("SELECT grp, COUNT(*), SUM(hidden) FROM live_channels GROUP BY grp ORDER BY MIN(source_id), MIN(ord)")?;
        let rows = stmt.query_map([], |r| {
            Ok(json!({ "name": r.get::<_, Option<String>>(0)?, "channels": r.get::<_, i64>(1)?, "hidden": r.get::<_, i64>(2)? }))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    })?;
    Ok(Json(json!({ "groups": out })))
}

async fn set_favorite(app: &AppState, id: i64, favorite: bool) -> Result<Json<Value>> {
    let found = blocking(|| -> Result<usize> {
        Ok(app.db.get()?.execute("UPDATE live_channels SET favorite=?2 WHERE id=?1", params![id, favorite])?)
    })?;
    if found == 0 {
        return Err(AppError::not_found("no such channel"));
    }
    Ok(Json(json!({ "ok": true, "favorite": favorite })))
}

/// `POST /live/channels/{id}/favorite` and `DELETE`: a channel among the household's favourites, or no longer.
pub async fn favorite(State(app): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>> {
    set_favorite(&app, id, true).await
}

pub async fn unfavorite(State(app): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>> {
    set_favorite(&app, id, false).await
}

/// `GET /live/channels/{id}/logo`: the channel's logo, fetched the first time it is asked for and kept.
pub async fn logo(State(app): State<AppState>, Path(id): Path<i64>, req: Request) -> Result<Response> {
    match live::logo(&app, id).await? {
        Some(path) => Ok(serve_path(&path, Some("image/png"), req, "private, max-age=86400").await),
        None => {
            // Said so that a browser does not ask again for every card it draws.
            let mut res = StatusCode::NOT_FOUND.into_response();
            res.headers_mut().insert(axum::http::header::CACHE_CONTROL, axum::http::HeaderValue::from_static("private, max-age=3600"));
            Ok(res)
        }
    }
}

#[derive(Deserialize)]
pub struct GuideQuery {
    #[serde(default)]
    from: Option<i64>,
    #[serde(default)]
    to: Option<i64>,
}

/// `GET /live/channels/{id}/guide?from=&to=`: what a channel shows between two moments (a day, as the client
/// counts days), and how far its guide reaches either way.
pub async fn guide(State(app): State<AppState>, Path(id): Path<i64>, Query(q): Query<GuideQuery>) -> Result<Json<Value>> {
    let at = now();
    let from = q.from.unwrap_or(at - 2 * 3600);
    let to = q.to.unwrap_or(from + 86_400).min(from + 8 * 86_400);
    Ok(Json(blocking(|| live::guide(&*app.db.get()?, id, from, to, at))?))
}

#[derive(Deserialize, Default)]
pub struct PlayBody {
    #[serde(default)]
    caps: Option<Caps>,
    /// "auto" (the channel's own picture where the device plays it) or a height such as "720".
    #[serde(default)]
    quality: Option<String>,
    /// The picture as it comes did not play on this device: have it converted.
    #[serde(default)]
    force_transcode: bool,
}

/// Tunes in to a channel, for a device or for a television the server plays on: the channel checked as fetching it
/// is allowed here, then a viewer of the stream that fits whoever watches, begun if nobody watches it yet.
pub(crate) async fn tune(app: &AppState, id: i64, want: &Want) -> Result<(live::Channel, std::sync::Arc<live::stream::Viewer>)> {
    live::check_online(&app.cfg)?;
    let ch = blocking(|| live::channel(&*app.db.get()?, id))?;
    let (source, target) = (ch.source_url.clone(), ch.url.clone());
    if !tokio::task::spawn_blocking(move || live::may_fetch(&source, &target)).await? {
        return Err(AppError::Forbidden(
            "this channel's address is on the home network, which only a playlist read from the home network may name".into(),
        ));
    }
    let tools = app.probed_tools().await;
    if tools.ffmpeg.is_none() {
        return Err(AppError::unavailable("ffmpeg is not available on the server, so no channel can be fetched"));
    }
    let hw_allowed = blocking(|| app.db.setting_or("transcode.hwaccel", "auto")) != "off";
    let viewer =
        app.live.streams.watch(&ch, want, &tools, hw_allowed, |probe| blocking(|| live::remember_probe(&app.db, ch.id, probe))).await?;
    Ok((ch, viewer))
}

/// `POST /live/channels/{id}/play`: tunes in. Answers with the address of a live HLS stream that is this viewer's
/// own, though the channel behind it is fetched once for everyone who watches it. The first time a channel is
/// watched the answer takes a few seconds: what it is made of is only known once some of it has arrived.
pub async fn play(
    State(app): State<AppState>,
    Extension(who): Extension<Who>,
    Path(id): Path<i64>,
    Json(body): Json<PlayBody>,
) -> Result<Json<Value>> {
    let want = Want { caps: body.caps, quality: asked_height(body.quality.as_deref()), force: body.force_transcode, tv: false };
    let (ch, viewer) = tune(&app, id, &want).await?;
    let mut out = app.live.streams.told(&viewer);
    out["play"] = json!(viewer.id);
    out["method"] = json!("hls");
    out["url"] = json!(format!("/api/v1/live/play/{}/index.m3u8", viewer.id));
    out["quality"] = json!(want.quality.map(|h| h.to_string()).unwrap_or_else(|| "auto".into()));
    out["channel"] = blocking(|| live::channel_json(&*app.db.get()?, id, now()))?;
    // The server's clock, which the guide is told by: a client's own may be minutes off.
    out["at"] = json!(now());
    app.events.emit("live.started", json!({ "channel": { "id": ch.id, "name": ch.name }, "address": who.seen.ip.to_string() }));
    Ok(Json(out))
}

fn viewer(app: &AppState, id: &str) -> Result<std::sync::Arc<live::stream::Viewer>> {
    app.live.streams.viewer(id).ok_or_else(|| AppError::not_found("this channel is no longer being watched here: tune in again"))
}

/// `GET /live/play/{id}`: how a viewer's stream is going, with what the channel shows now. Asking counts as
/// watching.
pub async fn play_status(State(app): State<AppState>, Path(id): Path<String>) -> Result<Json<Value>> {
    let viewer = viewer(&app, &id)?;
    let mut out = app.live.streams.told(&viewer);
    out["channel"] = blocking(|| live::channel_json(&*app.db.get()?, viewer.channel, now())).unwrap_or(Value::Null);
    out["at"] = json!(now());
    Ok(Json(out))
}

/// `GET /live/play/{id}/{file}`: the stream's playlist (`index.m3u8`) and the pieces it lists.
pub async fn play_file(State(app): State<AppState>, Path((id, file)): Path<(String, String)>) -> Result<Response> {
    let viewer = viewer(&app, &id)?;
    if file == "index.m3u8" {
        return Ok(text_response("application/vnd.apple.mpegurl", app.live.streams.playlist(&viewer).await?));
    }
    let asked = std::time::Instant::now();
    let path = app.live.streams.piece(&viewer, &file)?;
    let bytes = tokio::fs::read(&path).await.map_err(|_| AppError::not_found("this moment of the channel has gone by"))?;
    viewer.flow.asked(asked.elapsed());
    Ok(counted(text_response("video/mp2t", bytes), &viewer.flow))
}

/// `DELETE /live/play/{id}`: the viewer leaves. With nobody else on the channel, it stops being fetched at once.
pub async fn play_leave(State(app): State<AppState>, Path(id): Path<String>) -> Json<Value> {
    if let Some(viewer) = app.live.streams.viewer(&id) {
        app.events.emit("live.stopped", json!({ "channel": { "id": viewer.channel, "name": viewer.stream.channel_name } }));
    }
    app.live.streams.leave(&id).await;
    Json(json!({ "ok": true }))
}

/// `GET /live/recordings`: what is to be recorded, is being recorded, and was.
pub async fn recordings(State(app): State<AppState>, Extension(who): Extension<Who>) -> Result<Json<Value>> {
    let mut out = blocking(|| dvr::list(&app))?;
    if who.is_admin() {
        // The libraries a finished recording can be moved into.
        out["move_to"] = blocking(|| live::moves::places(&*app.db.get()?))?;
    } else if let Some(o) = out.as_object_mut() {
        // Where on the server they are kept is the admin's business.
        o.remove("folder");
        o.remove("free_bytes");
    }
    Ok(Json(out))
}

#[derive(Deserialize)]
pub struct RecordBody {
    channel: i64,
    /// When the programme starts, as the guide told it. Without it: what is on now.
    #[serde(default)]
    start: Option<i64>,
    /// Where the guide says nothing: the channel's next so many minutes.
    #[serde(default)]
    minutes: Option<i64>,
}

/// `POST /live/recordings`: records a programme. That is all there is to say; the server sees to the rest.
pub async fn record(State(app): State<AppState>, Json(body): Json<RecordBody>) -> Result<Json<Value>> {
    let app2 = app.clone();
    let made = tokio::task::spawn_blocking(move || dvr::schedule(&app2, body.channel, body.start, body.minutes)).await??;
    app.events.emit(
        "recording.scheduled",
        json!({ "id": made["id"], "title": made["title"], "channel": made["channel_name"], "start": made["start"], "stop": made["stop"] }),
    );
    Ok(Json(made))
}

#[derive(Deserialize)]
pub struct MoveBody {
    /// "movies" or "shows".
    to: String,
    /// Which library of that kind; the first when left out.
    #[serde(default)]
    library: Option<i64>,
}

/// `POST /live/recordings/{id}/move`: a finished recording goes into a library of films or of shows, named as the
/// guide named it. It is moved in the background ("moving"), and its details are fetched once the scan has seen it.
pub async fn recording_move(State(app): State<AppState>, Path(id): Path<i64>, Json(body): Json<MoveBody>) -> Result<Json<Value>> {
    let shelf = live::moves::Shelf::parse(&body.to)?;
    let app2 = app.clone();
    let out = tokio::task::spawn_blocking(move || live::moves::ask(&app2, id, shelf, body.library)).await??;
    Ok(Json(out))
}

/// `POST /live/recordings/{id}/stop`: ends a recording in progress and keeps what there is.
pub async fn recording_stop(State(app): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>> {
    blocking(|| dvr::stop(&app, id))?;
    Ok(Json(json!({ "ok": true })))
}

/// `DELETE /live/recordings/{id}`: one that is due is not made; one in progress is thrown away; one that is done
/// is deleted from disk.
pub async fn recording_remove(State(app): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>> {
    let app2 = app.clone();
    tokio::task::spawn_blocking(move || dvr::remove(&app2, id)).await??;
    Ok(Json(json!({ "ok": true })))
}

/// `GET /live/series`: the series recorded every week, each with its airings to come and whether one is missing.
pub async fn series(State(app): State<AppState>) -> Result<Json<Value>> {
    Ok(Json(blocking(|| live::series::list(&app))?))
}

#[derive(Deserialize)]
pub struct SeriesBody {
    channel: i64,
    /// When a programme of it starts, as the guide tells it: its name, day and time are what is looked for.
    start: i64,
}

/// `POST /live/series`: records a programme every week from now on, starting with this airing.
pub async fn series_add(State(app): State<AppState>, Json(body): Json<SeriesBody>) -> Result<Json<Value>> {
    let app2 = app.clone();
    let out = tokio::task::spawn_blocking(move || live::series::create(&app2, body.channel, body.start)).await??;
    Ok(Json(out))
}

/// `PUT /live/series/{id}`: its days, time, how far an airing may move, and where its recordings are filed.
pub async fn series_change(
    State(app): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<live::series::Change>,
) -> Result<Json<Value>> {
    let app2 = app.clone();
    let out = tokio::task::spawn_blocking(move || live::series::change(&app2, id, body)).await??;
    Ok(Json(out))
}

/// `DELETE /live/series/{id}`: no longer recorded. What waits to be recorded of it goes; what was recorded stays.
pub async fn series_remove(State(app): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>> {
    blocking(|| live::series::remove(&app, id))?;
    Ok(Json(json!({ "ok": true })))
}
