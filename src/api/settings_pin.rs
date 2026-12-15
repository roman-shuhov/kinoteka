//! The settings PIN's requests (see `crate::settings_pin`): `PUT` and `DELETE /settings-pin` for an admin, `POST
//! /settings-pin/enter`, with which a browser at home opens the settings, and `POST /settings-pin/leave`, which locks
//! them again.

use super::{blocking, AppState};
use crate::auth::{Home, Role, Who};
use crate::error::{AppError, Result};
use crate::settings_pin::{clear_cookie, set_cookie, Gate, SETTING};
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
pub struct SetPin {
    /// The new PIN, 4 to 8 digits.
    pin: String,
    /// The PIN that is set: needed to change it, but from an admin signed in with a password.
    #[serde(default)]
    current: Option<String>,
}

/// Whether this request comes from an admin who signed in with a password: they are never asked for the PIN.
fn signed_in_admin(who: &Who) -> bool {
    who.device.is_none() && who.user.as_ref().is_some_and(|u| u.role == Role::Admin)
}

/// Whether this request is a browser at home where the home network may manage: the settings PIN is what lets it.
fn home_browser(app: &AppState, who: &Who) -> bool {
    who.device.is_none() && who.user.is_none() && who.seen.home && app.auth.modes().home == Home::Open
}

/// `PUT /settings-pin {pin, current}`: sets the settings PIN, or changes it. Set where there was none, it also stops
/// every phone not paired by a signed-in admin from handing out guest passes, until the PIN is given on it: a phone
/// that let itself share while anyone at home could manage may be a guest's. Says how many stopped. A browser at home
/// that sets or changes it goes on managing, as if it had entered the new one.
pub async fn put(State(app): State<AppState>, Extension(who): Extension<Who>, Json(body): Json<SetPin>) -> Result<Response> {
    let answer = blocking(|| -> Result<Value> {
        crate::pin::check_code(&body.pin)?;
        let set = app.settings_pin.is_set();
        if set && !signed_in_admin(&who) {
            let current = body.current.as_deref().ok_or_else(|| AppError::bad("the PIN that is set is needed to change it"))?;
            app.settings_pin.check(&app.db, current)?;
        }
        let hash = crate::auth::hash_password(body.pin.trim()).map_err(AppError::Internal)?;
        let c = app.db.get()?;
        app.db.set_setting(SETTING, &hash)?;
        let stopped = if set {
            0
        } else {
            c.execute(
                "UPDATE devices SET share=0 WHERE share=1 AND (user_id IS NULL OR user_id NOT IN (SELECT id FROM users WHERE role='admin'))",
                [],
            )?
        };
        app.devices.forget();
        app.settings_pin.changed(&app.db);
        let stopped_note = if stopped > 0 { format!("; {stopped} phones stopped handing out guest passes") } else { String::new() };
        tracing::info!("the settings PIN was {}{stopped_note}", if set { "changed" } else { "set" });
        Ok(json!({ "set": true, "stopped_sharing": stopped }))
    })?;
    let mut res = Json(answer).into_response();
    if home_browser(&app, &who) {
        let token = app.settings_pin.enter()?;
        res.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_str(&set_cookie(&token, who.seen.https)).expect("cookie is ASCII"));
    }
    Ok(res)
}

#[derive(Deserialize)]
pub struct GivenPin {
    #[serde(default)]
    pin: Option<String>,
}

/// `DELETE /settings-pin {pin}`: takes the settings PIN off, given the PIN (an admin signed in with a password needs
/// none).
pub async fn delete(State(app): State<AppState>, Extension(who): Extension<Who>, Json(body): Json<GivenPin>) -> Result<Json<Value>> {
    blocking(|| -> Result<Value> {
        if app.settings_pin.is_set() {
            if !signed_in_admin(&who) {
                let given = body.pin.as_deref().ok_or_else(|| AppError::bad("the PIN is needed to take it off"))?;
                app.settings_pin.check(&app.db, given)?;
            }
            app.db.set_setting(SETTING, "")?;
            app.settings_pin.changed(&app.db);
            tracing::info!("the settings PIN was taken off");
        }
        Ok(json!({ "set": false }))
    })
    .map(Json)
}

/// `POST /settings-pin/enter {pin}`: a browser at home, with the home network allowed to manage, opens the settings
/// with the PIN: a cookie keeps it so until the browser is closed, it locks them again, or it is quiet for twelve hours.
pub async fn enter(State(app): State<AppState>, Extension(who): Extension<Who>, Json(body): Json<GivenPin>) -> Result<Response> {
    if !home_browser(&app, &who) {
        return Err(AppError::bad("the settings PIN opens the settings in a browser at home, where the home network may manage"));
    }
    if !app.settings_pin.is_set() {
        return Err(AppError::bad("there is no settings PIN"));
    }
    let given = body.pin.unwrap_or_default();
    let token = blocking(|| -> Result<String> {
        app.settings_pin.check(&app.db, &given)?;
        app.settings_pin.enter()
    })?;
    tracing::info!("the settings were opened with the PIN from {}", who.seen.ip);
    let mut res = Json(json!({ "ok": true })).into_response();
    res.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_str(&set_cookie(&token, who.seen.https)).expect("cookie is ASCII"));
    Ok(res)
}

/// `POST /settings-pin/leave`: this browser locks the settings again.
pub async fn leave(State(app): State<AppState>, Extension(who): Extension<Who>, headers: HeaderMap) -> Response {
    if who.gate == Some(Gate::Entered) {
        app.settings_pin.leave(&headers);
    }
    let mut res = Json(json!({ "ok": true })).into_response();
    res.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_str(&clear_cookie()).expect("cookie is ASCII"));
    res
}
