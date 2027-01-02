//! The provider's library of films and series (what providers call a VPortal): browsing it, playing from it, and
//! setting it up. Everything of it goes through the server: the portal's address and key, and the addresses it
//! gives for films and pictures, never reach a client.

use super::play::serve_path;
use super::{blocking, AppState};
use crate::auth::Who;
use crate::error::{AppError, Result};
use crate::portal::{self, relay};
use axum::extract::{Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::{json, Value};

/// The library is the house's subscription: it is opened on the home network.
/// Leaves out of a list what the portal marks as for adults, unless the owner has them listed.
fn without_adult(app: &AppState, mut v: Value, key: &str) -> Value {
    if !blocking(|| portal::adult_shown(&app.db)) {
        if let Some(items) = v[key].as_array_mut() {
            items.retain(|i| i["adult"] != json!(true));
        }
    }
    v
}

/// Refuses a film or a series that is for adults while those are not listed.
pub(super) fn not_hidden(app: &AppState, id: i64) -> Result<()> {
    let hidden = blocking(|| -> Result<bool> {
        if portal::adult_shown(&app.db) {
            return Ok(false);
        }
        let c = app.db.get()?;
        let adult: Option<bool> = c
            .query_row(
                "SELECT i.adult OR COALESCE(s.adult, 0) FROM portal_items i LEFT JOIN portal_items s ON s.ref=i.series WHERE i.ref=?1",
                [id],
                |r| r.get(0),
            )
            .ok();
        Ok(adult == Some(true))
    })?;
    if hidden {
        return Err(AppError::Forbidden("this is for adults, which the owner has not listed (Settings, Online library)".into()));
    }
    Ok(())
}

/// Runs a step that asks the portal, away from the async threads.
async fn asking<T: Send + 'static>(app: &AppState, step: impl FnOnce(&crate::api::App) -> Result<T> + Send + 'static) -> Result<T> {
    let app = app.clone();
    tokio::task::spawn_blocking(move || step(&app)).await?
}

/// `GET /portal`: whether there is a provider's library here, and whether it can be opened from where this is
/// asked. What decides whether a client shows its Online tab.
pub async fn summary(State(app): State<AppState>, Extension(who): Extension<Who>) -> Result<Json<Value>> {
    let (link, adult) = blocking(|| (portal::link(&app.db), portal::adult_shown(&app.db)));
    let mut out = json!({
        "set": link.is_some(),
        // Away from home too: the server fetches and relays it, so the provider sees only the house.
        "watchable": link.is_some() && !app.cfg.offline,
        "at_home": who.seen.home,
        "offline": app.cfg.offline,
        "can_manage": who.is_admin(),
    });
    if who.is_admin() {
        // Where it is, by its host only: the rest of the address, and the key, stay on the server.
        out["host"] = json!(link.as_ref().map(portal::host));
        out["adult"] = json!(adult);
    }
    if !who.is_guest() {
        // The libraries of films a film can be saved into, the first by default: for the household, an app included,
        // not for a guest's phone.
        let libraries = blocking(|| -> Result<Vec<Value>> {
            Ok(portal::save::libraries(&*app.db.get()?)?.into_iter().map(|(id, name, _)| json!({ "id": id, "name": name })).collect())
        })?;
        out["can_save"] = json!(link.is_some() && !libraries.is_empty() && !app.cfg.offline);
        out["libraries"] = json!(libraries);
    }
    Ok(Json(out))
}

#[derive(Deserialize)]
pub struct SourceBody {
    /// The line the provider gives: `portal::[key:…]http://…/api/v1/`.
    #[serde(default)]
    line: Option<String>,
    /// Whether what the portal marks as for adults is listed.
    #[serde(default)]
    adult: Option<bool>,
}

/// `PUT /portal/source`: sets the provider's library (its line), and whether what it marks as for adults is listed.
pub async fn source_set(State(app): State<AppState>, Json(body): Json<SourceBody>) -> Result<Json<Value>> {
    let mut out = json!({ "ok": true });
    if let Some(line) = body.line.as_deref().map(str::trim).filter(|l| !l.is_empty()) {
        out = blocking(|| portal::set_link(&app, line))?;
    }
    if let Some(adult) = body.adult {
        blocking(|| app.db.set_setting(portal::ADULT, if adult { "on" } else { "off" }))?;
    }
    Ok(Json(out))
}

/// `DELETE /portal/source`: forgets the provider's library. What was watched of it is kept, for when it is back.
pub async fn source_remove(State(app): State<AppState>) -> Result<Json<Value>> {
    blocking(|| portal::remove_link(&app))?;
    Ok(Json(json!({ "ok": true })))
}

/// `POST /portal/check`: what the portal answers, a step at a time, in words that hold neither its key nor an
/// address.
pub async fn check(State(app): State<AppState>) -> Result<Json<Value>> {
    let app2 = app.clone();
    Ok(Json(tokio::task::spawn_blocking(move || portal::check(&app2)).await?))
}

/// `GET /portal/root`: the library's sections, its filters, and whether it searches.
pub async fn root(State(app): State<AppState>) -> Result<Json<Value>> {
    Ok(Json(asking(&app, portal::root).await?))
}

#[derive(Deserialize)]
pub struct ListQuery {
    id: i64,
    /// The series a list of episodes or seasons belongs to…
    #[serde(default)]
    series: Option<i64>,
    /// …and the season a list of episodes is.
    #[serde(default)]
    season: Option<i64>,
}

/// `GET /portal/list?id=`: a page of a section, a filter's choice, a folder or a season.
pub async fn list(State(app): State<AppState>, Query(q): Query<ListQuery>) -> Result<Json<Value>> {
    if let Some(series) = q.series {
        not_hidden(&app, series)?;
    }
    let within = portal::Within { series: q.series, season: q.season };
    let out = asking(&app, move |app| portal::list(app, q.id, within)).await?;
    Ok(Json(without_adult(&app, out, "items")))
}

#[derive(Deserialize)]
pub struct SearchQuery {
    #[serde(default)]
    q: String,
}

/// `GET /portal/search?q=`: films and series found by their names.
pub async fn search(State(app): State<AppState>, Query(q): Query<SearchQuery>) -> Result<Json<Value>> {
    let out = asking(&app, move |app| portal::search(app, &q.q)).await?;
    Ok(Json(without_adult(&app, out, "items")))
}

/// `GET /portal/item/{id}`: a film's or a series' own page.
pub async fn item(State(app): State<AppState>, Extension(who): Extension<Who>, Path(id): Path<i64>) -> Result<Json<Value>> {
    not_hidden(&app, id)?;
    let mut out = asking(&app, move |app| portal::card(app, id)).await?;
    // A card can say more than its list did, adult included.
    not_hidden(&app, id)?;
    if !who.is_guest() && out["kind"] == "film" {
        // Whether it was saved into a library of films, or is being.
        out["save"] =
            blocking(|| -> Result<Value> { Ok(portal::save::of_film(&*app.db.get()?, id, &app.portal.saver)?.unwrap_or(Value::Null)) })?;
    }
    Ok(Json(without_adult(&app, out, "children")))
}

#[derive(Deserialize)]
pub struct SaveBody {
    id: i64,
    #[serde(default)]
    version: Option<String>,
    /// The library of films to save it into; the first when left out.
    #[serde(default)]
    library: Option<i64>,
}

/// `POST /portal/save`: saves a film of the provider's library into a library of films, after those already
/// waiting. Its details, trailer and extras follow once it is there. Whoever may watch, but a guest's phone.
pub async fn save(State(app): State<AppState>, Extension(who): Extension<Who>, Json(body): Json<SaveBody>) -> Result<Json<Value>> {
    who.not_a_guest()?;
    not_hidden(&app, body.id)?;
    let out = blocking(|| portal::save::ask(&app, body.id, body.version.as_deref(), body.library))?;
    Ok(Json(out))
}

/// `GET /portal/saves`: what is being saved, what waits, and what was saved lately.
pub async fn saves(State(app): State<AppState>, Extension(who): Extension<Who>) -> Result<Json<Value>> {
    who.not_a_guest()?;
    Ok(Json(blocking(|| portal::save::list(&*app.db.get()?, &app.portal.saver))?))
}

/// `DELETE /portal/saves/{id}`: a save is called off, or forgotten once it is over.
pub async fn save_drop(State(app): State<AppState>, Extension(who): Extension<Who>, Path(id): Path<i64>) -> Result<Json<Value>> {
    who.not_a_guest()?;
    blocking(|| portal::save::drop_save(&app, id))?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct MatchBody {
    films: Vec<portal::matches::Film>,
    /// `show` where these are shows, as the calendar of shows lists them: the provider's series are looked through.
    #[serde(default)]
    kind: Option<String>,
}

/// `POST /portal/match`: which of these films TMDB knows the provider's library has; of these shows, with
/// `kind: "show"`.
pub async fn find_films(State(app): State<AppState>, Json(body): Json<MatchBody>) -> Result<Json<Value>> {
    let series = matches!(body.kind.as_deref().map(str::trim), Some("show" | "shows" | "tv"));
    Ok(Json(asking(&app, move |app| portal::matches::find(app, &body.films, series)).await?))
}

/// `GET /portal/continue`: what was left off, newest first.
pub async fn to_continue(State(app): State<AppState>) -> Result<Json<Value>> {
    let out = blocking(|| portal::to_continue(&app))?;
    Ok(Json(without_adult(&app, out, "items")))
}

/// `GET /portal/picture/{id}`: a picture of the library, kept on the server.
pub async fn picture(State(app): State<AppState>, Path(id): Path<i64>, req: Request) -> Result<Response> {
    match portal::picture_file(&app, id).await? {
        Some(path) => Ok(serve_path(&path, Some("image/jpeg"), req, "private, max-age=604800").await),
        None => {
            // Said so that a browser does not ask again for every tile it draws.
            let mut res = StatusCode::NOT_FOUND.into_response();
            res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=3600"));
            Ok(res)
        }
    }
}

/// `POST /portal/play`: plays a film or an episode, the cheapest way this device can.
pub async fn play(State(app): State<AppState>, Extension(who): Extension<Who>, Json(body): Json<relay::PlayBody>) -> Result<Json<Value>> {
    not_hidden(&app, body.id)?;
    let id = body.id;
    let out = relay::play(&app, body).await?;
    let (title, series) = blocking(|| {
        app.db
            .get()
            .ok()
            .and_then(|c| {
                c.query_row(
                    "SELECT i.title, s.title FROM portal_items i LEFT JOIN portal_items s ON s.ref=i.series WHERE i.ref=?1",
                    [id],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
                )
                .ok()
            })
            .unwrap_or_default()
    });
    app.events.emit(
        "portal.started",
        json!({ "id": id, "title": title, "series": series, "how": out["how"], "address": who.seen.ip.to_string() }),
    );
    Ok(Json(out))
}

#[derive(Deserialize)]
pub struct ProgressBody {
    id: i64,
    position: f64,
    #[serde(default)]
    duration: f64,
}

/// `POST /portal/progress`: where a film or an episode was left off.
pub async fn progress(State(app): State<AppState>, Json(body): Json<ProgressBody>) -> Result<Json<Value>> {
    blocking(|| portal::remember(&app, body.id, body.position, body.duration))?;
    Ok(Json(json!({ "ok": true })))
}

/// `POST /portal/item/{id}/aside`: the film, or the series, is taken out of "Continue watching".
pub async fn set_aside(State(app): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>> {
    let changed = blocking(|| portal::set_aside(&app, id, true))?;
    Ok(Json(json!({ "ok": true, "aside": changed })))
}

/// `DELETE /portal/item/{id}/aside`: it is put back.
pub async fn put_back(State(app): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>> {
    blocking(|| portal::set_aside(&app, id, false))?;
    Ok(Json(json!({ "ok": true, "aside": false })))
}

/// `GET /portal/relay/{id}/{n}`: a part of a film being relayed: its playlists, its pieces, or the file.
pub async fn relay_part(State(app): State<AppState>, Path((id, n)): Path<(String, usize)>, headers: HeaderMap) -> Result<Response> {
    let relay = app.portal.relays.get(&id).ok_or_else(|| AppError::not_found("this film is no longer being played: start it again"))?;
    // Counted as the film being watched, for the page of what the server is doing.
    let _ = app.plays.get(&id);
    let range = headers.get(header::RANGE).and_then(|v| v.to_str().ok()).map(str::to_string);
    relay::part(relay, n, range).await
}

/// `DELETE /portal/relay/{id}`: the film was closed.
pub async fn relay_close(State(app): State<AppState>, Path(id): Path<String>) -> Json<Value> {
    app.portal.relays.close(&id);
    app.plays.end(&id);
    Json(json!({ "ok": true }))
}
