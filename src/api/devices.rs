//! Pairing phones and televisions at home, and the owner's list of them (see `crate::devices`).

use super::{blocking, AppState};
use crate::auth::{Home, Role, Who};
use crate::devices;
use crate::error::{AppError, Result};
use crate::passes;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap};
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

/// `GET /devices/self`: what a paired app is told each time it is home: whether it may come in from outside, and how;
/// whether it hands out guest passes, or could let itself; and for a guest, when its pass ends.
pub async fn this_one(State(app): State<AppState>, Extension(who): Extension<Who>) -> Result<Json<Value>> {
    let device = who.device.as_ref().ok_or_else(|| AppError::bad("this is for a paired app"))?;
    let mut out = device_json(device);
    let may = may_let_itself_share(&app, &who);
    out["may_let_share"] = json!(may != Sharing::No);
    // With a settings PIN set, a phone not paired by an admin gives it to let itself hand out passes.
    out["share_needs_pin"] = json!(may == Sharing::WithPin);
    Ok(Json(json!({
        "device": out,
        "server": server_json(&app),
        "outside": app.outside.for_apps(&app),
    })))
}

/// Whether a phone may turn on its own sharing of guest passes: a household's phone paired by a signed-in admin, or
/// one at home where anybody may manage the server (the home network open); there, while a settings PIN is set, only
/// given the PIN. A guest's phone never does.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sharing {
    No,
    Yes,
    WithPin,
}

fn may_let_itself_share(app: &AppState, who: &Who) -> Sharing {
    let Some(device) = &who.device else { return Sharing::No };
    if device.guest {
        Sharing::No
    } else if device.user.as_ref().is_some_and(|u| u.role == Role::Admin) {
        Sharing::Yes
    } else if who.seen.home && app.auth.modes().home == Home::Open {
        if app.settings_pin.is_set() {
            Sharing::WithPin
        } else {
            Sharing::Yes
        }
    } else {
        Sharing::No
    }
}

#[derive(Deserialize)]
pub struct SelfBody {
    share: Option<bool>,
    /// The settings PIN, where letting this phone share asks for it.
    #[serde(default)]
    pin: Option<String>,
}

/// `PUT /devices/self {share}`: a phone turns its own sharing of guest passes on (where it may: see
/// `may_let_itself_share`) or off.
pub async fn this_one_update(State(app): State<AppState>, Extension(who): Extension<Who>, Json(b): Json<SelfBody>) -> Result<Json<Value>> {
    let device = who.device.as_ref().ok_or_else(|| AppError::bad("this is for a paired app"))?;
    if let Some(share) = b.share {
        let may = may_let_itself_share(&app, &who);
        if share && may == Sharing::No {
            return Err(AppError::Forbidden(
                "an admin lets a phone hand out guest passes: in Settings, Phones and other devices, or from this phone at home".into(),
            ));
        }
        blocking(|| -> Result<()> {
            if share && may == Sharing::WithPin {
                let given = b
                    .pin
                    .as_deref()
                    .ok_or_else(|| AppError::Forbidden("the settings PIN is needed to let this phone hand out guest passes".into()))?;
                app.settings_pin.check(&app.db, given)?;
            }
            devices::update(&*app.db.get()?, device.id, None, None, Some(share))
        })?;
        app.devices.forget();
        tracing::info!("\"{}\" {} guest passes", device.name, if share { "may now hand out" } else { "no longer hands out" });
    }
    Ok(Json(json!({ "ok": true })))
}

fn device_json(d: &devices::Device) -> Value {
    json!({
        "id": d.id, "name": d.name, "outside": d.outside, "user": d.user.as_ref().map(|u| &u.name),
        "share": d.share, "guest": d.guest, "ends_at": d.ends_at,
    })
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
    /// May hand out guest passes.
    share: Option<bool>,
}

/// `PUT /devices/{id}`: renames a device, or allows it (or no longer) to connect from outside.
pub async fn update(
    State(app): State<AppState>,
    Extension(who): Extension<Who>,
    Path(id): Path<i64>,
    Json(b): Json<UpdateBody>,
) -> Result<Json<Value>> {
    blocking(|| -> Result<()> { devices::update(&*app.db.get()?, id, b.name.as_deref(), b.outside, b.share) })?;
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

// ───────────────────────────── guest passes (see `crate::passes`) ─────────────────────────────

/// Who may hand out passes, and whose they see: an admin all of them (`None`); a phone the owner lets share, the ones
/// it made (`Some(its id)`).
fn sharer(who: &Who) -> Result<Option<i64>> {
    if who.is_admin() {
        return Ok(None);
    }
    match &who.device {
        Some(d) if d.share && !d.guest => Ok(Some(d.id)),
        _ => Err(AppError::Forbidden("guest passes are handed out by an admin, or from a phone an admin lets share".into())),
    }
}

/// `GET /devices/passes`: the guest passes handed out, with the phone each paired.
pub async fn passes_list(State(app): State<AppState>, Extension(who): Extension<Who>) -> Result<Json<Value>> {
    let by = sharer(&who)?;
    let list = blocking(|| -> Result<_> { passes::list(&*app.db.get()?, by) })?;
    Ok(Json(json!({ "passes": list, "outside": app.outside.for_apps(&app) })))
}

#[derive(Deserialize)]
pub struct PassBody {
    /// hour, day, week or always.
    lasts: String,
    #[serde(default)]
    label: String,
}

/// `POST /devices/passes {lasts, label}`: makes a guest pass. Answers it with its key and its link (told this once):
/// the link opens the app on the guest's phone, or its store page first.
pub async fn pass_make(
    State(app): State<AppState>,
    Extension(who): Extension<Who>,
    headers: HeaderMap,
    Json(b): Json<PassBody>,
) -> Result<Json<Value>> {
    let by = sharer(&who)?;
    let maker = who.user.as_ref().map(|u| u.name.clone()).or_else(|| who.device.as_ref().map(|d| d.name.clone())).unwrap_or_default();
    let made = blocking(|| passes::make(&*app.db.get()?, &b.lasts, &b.label, &maker, by))?;
    // At home, the address it was made at: a guest at home reaches the server there, as the one who made it did.
    let home = who
        .seen
        .home
        .then(|| headers.get(header::HOST).and_then(|h| h.to_str().ok()))
        .flatten()
        .filter(|h| !h.is_empty())
        .map(|host| format!("{}://{host}", if who.seen.https { "https" } else { "http" }));
    let outside = app.outside.for_apps(&app);
    let link = passes::link(&server_json(&app), &made.key, made.ends_at, home.as_deref(), &outside);
    // The same link as a QR code, drawn here: the web client shows it without sending the key anywhere again.
    let qr = qrcode::QrCode::new(link.as_bytes())
        .map(|qr| {
            qr.render::<qrcode::render::svg::Color>()
                .min_dimensions(280, 280)
                .dark_color(qrcode::render::svg::Color("#0b1612"))
                .light_color(qrcode::render::svg::Color("#f1e9d6"))
                .quiet_zone(true)
                .build()
        })
        .ok();
    tracing::info!("{maker} made a guest pass ({}) from {}", b.lasts, who.seen.ip);
    app.events.emit("pass.made", json!({ "id": made.id, "lasts": b.lasts, "label": b.label, "by": maker }));
    Ok(Json(json!({
        "pass": { "id": made.id, "lasts": b.lasts, "label": b.label.trim(), "ends_at": made.ends_at, "redeem_by": made.redeem_by, "state": "waiting" },
        "key": made.key,
        "link": link,
        "qr": qr,
        "outside": outside,
    })))
}

/// `DELETE /devices/passes/{id}`: takes a pass back; the phone it paired is unpaired at once.
pub async fn pass_take_back(State(app): State<AppState>, Extension(who): Extension<Who>, Path(id): Path<i64>) -> Result<Json<Value>> {
    let by = sharer(&who)?;
    let unpaired = blocking(|| passes::take_back(&*app.db.get()?, id, by))?;
    app.devices.forget();
    tracing::info!("guest pass {id} taken back from {}{}", who.seen.ip, if unpaired { "; its phone is unpaired" } else { "" });
    Ok(Json(json!({ "ok": true, "unpaired": unpaired })))
}

#[derive(Deserialize)]
pub struct RedeemBody {
    key: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    platform: String,
}

/// `POST /devices/redeem {key, name, platform}`: a guest's phone redeems its pass, from wherever it is (from outside,
/// over the server's own TLS only). Answers as pairing does, with when the pass ends. Wrong keys count against the
/// same limits as wrong passwords.
pub async fn redeem(State(app): State<AppState>, Extension(who): Extension<Who>, Json(b): Json<RedeemBody>) -> Result<Json<Value>> {
    if who.device.is_some() {
        return Err(AppError::bad("this app is paired with this server already"));
    }
    app.auth.admit_attempt(&who.seen)?;
    let (device, token) = blocking(|| passes::redeem(&*app.db.get()?, &app.devices, &b.key, &b.name, &b.platform, &who.seen))?;
    app.auth.attempt_succeeded(&who.seen);
    tracing::info!("\"{}\" ({}) joined as a guest from {}", device.name, b.platform, who.seen.ip);
    app.events.emit(
        "device.paired",
        json!({ "id": device.id, "name": device.name, "platform": b.platform, "outside": true, "guest": true, "ends_at": device.ends_at,
                "address": who.seen.ip.to_string() }),
    );
    Ok(Json(json!({
        "token": token,
        "device": device_json(&device),
        "server": server_json(&app),
        "outside": app.outside.for_apps(&app),
    })))
}
