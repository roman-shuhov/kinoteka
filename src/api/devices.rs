//! Pairing phones and televisions at home, and the owner's list of them (see `crate::devices`).

use super::{blocking, AppState};
use crate::auth::Who;
use crate::devices;
use crate::error::{AppError, Result};
use axum::extract::{Path, Query, State};
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
pub struct PairBody {
    #[serde(default)]
    name: String,
    #[serde(default)]
    platform: String,
}

/// `POST /devices`: an app at home pairs. Answers its token (once), and how to reach the server from outside.
pub async fn pair(State(app): State<AppState>, Extension(who): Extension<Who>, Json(b): Json<PairBody>) -> Result<Json<Value>> {
    if !who.seen.home {
        return Err(AppError::Forbidden("pair at home: a device can only be paired on the home network".into()));
    }
    if who.device.is_some() {
        return Err(AppError::bad("this app is paired already"));
    }
    let (device, token) = blocking(|| app.devices.pair(&b.name, &b.platform, who.user.as_ref(), &who.seen))?;
    tracing::info!(
        "paired \"{}\" ({}) from {}{}",
        device.name,
        b.platform,
        who.seen.ip,
        if device.outside { "; it may connect from outside" } else { "" }
    );
    app.events.emit(
        "device.paired",
        json!({ "id": device.id, "name": device.name, "platform": b.platform, "outside": device.outside, "address": who.seen.ip.to_string() }),
    );
    Ok(Json(json!({
        "token": token,
        "device": device_json(&device),
        "server": server_json(&app),
        "outside": app.outside.for_apps(&app),
    })))
}

/// `GET /devices/self`: what a paired app is told each time it is home: whether it may come in from outside, and how.
pub async fn this_one(State(app): State<AppState>, Extension(who): Extension<Who>) -> Result<Json<Value>> {
    let device = who.device.as_ref().ok_or_else(|| AppError::bad("this is for a paired app"))?;
    Ok(Json(json!({
        "device": device_json(device),
        "server": server_json(&app),
        "outside": app.outside.for_apps(&app),
    })))
}

fn device_json(d: &devices::Device) -> Value {
    json!({ "id": d.id, "name": d.name, "outside": d.outside, "user": d.user.as_ref().map(|u| &u.name) })
}

fn server_json(app: &AppState) -> Value {
    blocking(|| json!({ "id": app.db.setting("server.id"), "name": app.db.setting_or("server.name", crate::config::APP_NAME) }))
}

/// `GET /devices`: every paired device, with what it watched last, for the owner.
pub async fn list(State(app): State<AppState>) -> Result<Json<Value>> {
    let list = blocking(|| -> Result<_> { devices::list(&*app.db.get()?, 5) })?;
    Ok(Json(json!({ "devices": list, "outside": app.outside.status(&app) })))
}

#[derive(Deserialize)]
pub struct UpdateBody {
    name: Option<String>,
    outside: Option<bool>,
}

/// `PUT /devices/{id}`: renames a device, or allows it (or no longer) to connect from outside.
pub async fn update(
    State(app): State<AppState>,
    Extension(who): Extension<Who>,
    Path(id): Path<i64>,
    Json(b): Json<UpdateBody>,
) -> Result<Json<Value>> {
    blocking(|| -> Result<()> { devices::update(&*app.db.get()?, id, b.name.as_deref(), b.outside) })?;
    app.devices.forget();
    app.dlna.forget();
    if let Some(outside) = b.outside {
        tracing::info!(
            "device {id} {} from {}",
            if outside { "may now connect from outside" } else { "may no longer connect from outside" },
            who.seen.ip
        );
    }
    Ok(Json(json!({ "ok": true })))
}

/// `DELETE /devices/{id}`: unpairs a device; its token stops working at once.
pub async fn remove(State(app): State<AppState>, Extension(who): Extension<Who>, Path(id): Path<i64>) -> Result<Json<Value>> {
    blocking(|| -> Result<()> { devices::remove(&*app.db.get()?, id) })?;
    app.devices.forget();
    app.dlna.forget();
    tracing::info!("device {id} unpaired from {}", who.seen.ip);
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct LogQuery {
    limit: Option<i64>,
    offset: Option<i64>,
}

/// `GET /devices/{id}/log`: what a device played, newest first.
pub async fn log(State(app): State<AppState>, Path(id): Path<i64>, Query(q): Query<LogQuery>) -> Result<Json<Value>> {
    let (limit, offset) = (q.limit.unwrap_or(100).clamp(1, 500), q.offset.unwrap_or(0).max(0));
    let entries = blocking(|| -> Result<_> { devices::log_of(&*app.db.get()?, id, limit, offset) })?;
    Ok(Json(json!({ "log": entries })))
}
