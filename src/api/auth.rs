//! Sign-in, accounts and the access switches.

use super::{blocking, AppState};
use crate::auth::{self, Home, Modes, Outside, Role, Who, COOKIE};
use crate::config::APP_NAME;
use crate::error::{AppError, Result};
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};

fn zone(who: &Who) -> &'static str {
    if who.seen.home {
        "home"
    } else {
        "outside"
    }
}

/// Who the server thinks you are. Open to everyone it talks to at all, so a
/// client can find out whether it has to show a sign-in form.
pub async fn me(State(app): State<AppState>, Extension(who): Extension<Who>) -> Json<Value> {
    let modes = app.auth.modes();
    let (name, users) =
        blocking(|| (app.db.setting_or("server.name", APP_NAME), app.db.get().map(|c| auth::count_users(&c).0).unwrap_or(0)));
    Json(json!({
        "product": "kinoteka",
        "name": name,
        "zone": zone(&who),
        "address": who.seen.ip.to_string(),
        "user": who.user,
        "role": who.role,
        // A paired app: which device the server takes it for.
        "device": who.device.as_ref().map(|d| json!({
            "id": d.id, "name": d.name, "outside": d.outside, "share": d.share, "guest": d.guest, "ends_at": d.ends_at,
        })),
        "sign_in_required": who.role.is_none(),
        "can_sign_in": users > 0,
        // At home in "watch" mode an admin can still sign in to manage.
        "can_manage": who.is_admin(),
        // Whether this visitor may delete a title's files from disk: the owner has switched that on, and they may manage.
        "can_delete": who.is_admin() && blocking(|| app.db.setting_bool("files.delete", false)),
        // The language of the menus, which every visitor needs before anything is drawn.
        "ui_language": blocking(|| super::system::ui_language(&app.db)),
        // How the home network is set up is nobody's business before sign-in.
        "home_mode": who.role.map(|_| modes.home_str()),
        "secure": who.seen.https,
        // A new server with an empty library offers its setup wizard to whoever may manage it.
        "setup_needed": who.is_admin() && blocking(|| crate::setup::needed(&app.db)),
        // A public demo: everyone may look and watch, and nothing can be changed.
        "demo": app.cfg.demo.is_some(),
        // For the screens an app carries inside itself: what they put in a picture's or a film's address (`pass=`).
        "pass": who.role.map(|_| app.pass.as_str()),
        // The settings PIN, for whoever may watch: whether one is set, and for a browser at home with the home network
        // open, whether it keeps this one to watching ("locked") or was entered here ("entered").
        "settings_pin": who.role.map(|_| json!({ "set": app.settings_pin.is_set(), "here": who.gate })),
    }))
}

fn session_cookie(token: &str, secure: bool, max_age: i64) -> HeaderValue {
    let secure = if secure { "; Secure" } else { "" };
    HeaderValue::from_str(&format!("{COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}{secure}")).expect("cookie is ASCII")
}

#[derive(Deserialize)]
pub struct LoginBody {
    name: String,
    password: String,
    /// Native apps ask for the token itself instead of a cookie.
    #[serde(default)]
    token: bool,
}

pub async fn login(
    State(app): State<AppState>,
    Extension(who): Extension<Who>,
    headers: HeaderMap,
    Json(b): Json<LoginBody>,
) -> Result<Response> {
    let agent = headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or("");
    let label = auth::device_label(agent);
    match app.auth.sign_in(&b.name, &b.password, &who.seen, &label).await {
        Ok((user, token, _)) => {
            tracing::info!("{} signed in from {} ({}, {label})", user.name, who.seen.ip, zone(&who));
            app.events.emit(
                "auth.signed_in",
                json!({ "user": user.name, "role": user.role, "address": who.seen.ip.to_string(), "zone": zone(&who), "device": label }),
            );
            let mut res = if b.token {
                Json(json!({ "ok": true, "user": user, "token": token })).into_response()
            } else {
                let mut res = Json(json!({ "ok": true, "user": user })).into_response();
                // The server ends idle sessions itself; the cookie just has to outlive that.
                res.headers_mut().insert(header::SET_COOKIE, session_cookie(&token, who.seen.https, 400 * 24 * 3600));
                res
            };
            res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            Ok(res)
        }
        Err(e) => {
            if matches!(e, AppError::Unauthorized(_)) {
                tracing::warn!("failed sign-in from {} ({})", who.seen.ip, zone(&who));
                app.events.emit("auth.failed", json!({ "address": who.seen.ip.to_string(), "zone": zone(&who), "device": label }));
            }
            Err(e)
        }
    }
}

pub async fn logout(State(app): State<AppState>, Extension(who): Extension<Who>) -> Result<Response> {
    if let Some(session) = who.session {
        blocking(|| -> Result<()> {
            app.db.get()?.execute("DELETE FROM auth_sessions WHERE id=?1", [session])?;
            Ok(())
        })?;
        app.auth.forget();
    }
    let mut res = Json(json!({ "ok": true })).into_response();
    res.headers_mut().insert(header::SET_COOKIE, session_cookie("", who.seen.https, 0));
    Ok(res)
}

#[derive(Deserialize)]
pub struct PasswordBody {
    current: String,
    new: String,
}

/// Changing your own password signs every other device out.
pub async fn change_password(
    State(app): State<AppState>,
    Extension(who): Extension<Who>,
    Json(b): Json<PasswordBody>,
) -> Result<Json<Value>> {
    let user = who.require_user()?.clone();
    auth::check_password(&b.new, &user.name)?;
    app.auth.confirm_password(user.id, &b.current, &who.seen).await?;
    let (app2, session) = (app.clone(), who.session);
    tokio::task::spawn_blocking(move || auth::user_set_password(&*app2.db.get()?, user.id, &b.new, session)).await??;
    app.auth.forget();
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct SessionsQuery {
    /// `1` or `true`: everyone's devices (admins only).
    all: Option<String>,
}

/// Devices that are signed in: your own, or everyone's for an admin who asks.
pub async fn sessions(State(app): State<AppState>, Extension(who): Extension<Who>, Query(q): Query<SessionsQuery>) -> Result<Json<Value>> {
    let everyone = matches!(q.all.as_deref(), Some("1" | "true")) && who.is_admin();
    let me = who.user.as_ref().map(|u| u.id);
    if !everyone && me.is_none() {
        return Ok(Json(json!({ "sessions": [] })));
    }
    let list = blocking(|| -> Result<Vec<Value>> {
        let c = app.db.get()?;
        let mut stmt = c.prepare(
            "SELECT s.id, u.name, s.label, s.address, s.created_at, s.last_seen FROM auth_sessions s JOIN users u ON u.id=s.user_id
             WHERE (?1 OR s.user_id=?2) AND s.expires_at >= ?3 ORDER BY s.last_seen DESC",
        )?;
        let rows = stmt.query_map(params![everyone, me, crate::util::now()], |r| {
            let id: i64 = r.get(0)?;
            Ok(json!({ "id": id, "user": r.get::<_, String>(1)?, "device": r.get::<_, Option<String>>(2)?, "address": r.get::<_, Option<String>>(3)?,
                       "created_at": r.get::<_, i64>(4)?, "last_seen": r.get::<_, i64>(5)?, "current": Some(id) == who.session }))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    })?;
    Ok(Json(json!({ "sessions": list })))
}

pub async fn session_revoke(State(app): State<AppState>, Extension(who): Extension<Who>, Path(id): Path<i64>) -> Result<Json<Value>> {
    let me = who.user.as_ref().map(|u| u.id);
    let n = blocking(|| -> Result<usize> {
        Ok(app.db.get()?.execute("DELETE FROM auth_sessions WHERE id=?1 AND (?2 OR user_id=?3)", params![id, who.is_admin(), me])?)
    })?;
    app.auth.forget();
    if n == 0 {
        return Err(AppError::not_found("no such session"));
    }
    Ok(Json(json!({ "ok": true })))
}

// ───────────────────────────── access switches ─────────────────────────────

pub async fn access_get(State(app): State<AppState>, Extension(who): Extension<Who>) -> Result<Json<Value>> {
    let modes = app.auth.modes();
    let (users, admins) = blocking(|| app.db.get().map(|c| auth::count_users(&c))).unwrap_or((0, 0));
    let local = app.access.local();
    Ok(Json(json!({
        "outside": modes.outside_str(),
        "home": modes.home_str(),
        "accounts": users,
        "admins": admins,
        "you": { "address": who.seen.ip.to_string(), "zone": zone(&who), "why": who.seen.reason.explain(), "user": who.user },
        "home_ranges": app.access.home_ranges(),
        "gateways": local.gateways.iter().map(|g| g.to_string()).collect::<Vec<_>>(),
        "trusted_proxies": app.access.policy.trusted_proxies.iter().map(|n| n.to_string()).collect::<Vec<_>>(),
        "listening_on": app.cfg.bind.to_string(),
        // How apps reach the server from outside: the addresses they are given, the port, the certificate they trust.
        "from_outside": app.outside.status(&app),
        "min_password": auth::MIN_PASSWORD,
    })))
}

#[derive(Deserialize)]
pub struct AccessBody {
    outside: Option<String>,
    home: Option<String>,
}

/// The owner's **Look up** button: which address the home's connection has, asked of the internet once (Cloudflare,
/// then ipify). Nothing is saved; the page puts it in the field.
pub async fn outside_lookup(State(app): State<AppState>) -> Result<Json<Value>> {
    if app.cfg.offline {
        return Err(AppError::Forbidden("the server runs in offline mode, so nothing is fetched from the internet".into()));
    }
    let services = app.cfg.ip_lookup.clone();
    let ip = tokio::task::spawn_blocking(move || crate::outside::look_up(&services))
        .await
        .map_err(|e| AppError::unavailable(e.to_string()))?
        .map_err(|e| AppError::unavailable(format!("the home's address could not be looked up: {e}")))?;
    Ok(Json(json!({ "address": ip.to_string() })))
}

pub async fn access_put(State(app): State<AppState>, Extension(who): Extension<Who>, Json(b): Json<AccessBody>) -> Result<Json<Value>> {
    let mut modes = app.auth.modes();
    if let Some(o) = &b.outside {
        modes.outside = Modes::parse_outside(o).ok_or_else(|| AppError::bad("outside is \"off\", \"devices\" or \"signin\""))?;
    }
    if let Some(h) = &b.home {
        modes.home = Modes::parse_home(h).ok_or_else(|| AppError::bad("home is \"open\", \"watch\" or \"signin\""))?;
    }
    blocking(|| app.auth.set_modes(modes))?;
    tracing::info!("access changed from {}: outside connections {}, home network {}", who.seen.ip, modes.outside_str(), modes.home_str());
    app.events
        .emit("access.changed", json!({ "outside": modes.outside_str(), "home": modes.home_str(), "address": who.seen.ip.to_string() }));
    Ok(Json(json!({ "ok": true, "outside": modes.outside_str(), "home": modes.home_str() })))
}

// ───────────────────────────── accounts ─────────────────────────────

pub async fn users(State(app): State<AppState>) -> Result<Json<Value>> {
    let list = blocking(|| -> Result<Vec<Value>> {
        let c = app.db.get()?;
        let mut stmt = c.prepare(
            "SELECT u.id, u.name, u.role, u.created_at,
                    (SELECT COUNT(*) FROM auth_sessions s WHERE s.user_id=u.id AND s.expires_at >= ?1),
                    (SELECT MAX(last_seen) FROM auth_sessions s WHERE s.user_id=u.id)
             FROM users u ORDER BY u.role, u.name COLLATE NOCASE",
        )?;
        let rows = stmt.query_map([crate::util::now()], |r| {
            Ok(json!({ "id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "role": r.get::<_, String>(2)?, "created_at": r.get::<_, i64>(3)?,
                       "devices": r.get::<_, i64>(4)?, "last_seen": r.get::<_, Option<i64>>(5)? }))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    })?;
    Ok(Json(json!({ "users": list })))
}

#[derive(Deserialize)]
pub struct UserBody {
    name: Option<String>,
    password: Option<String>,
    role: Option<String>,
}

fn parse_role(role: Option<&str>) -> Result<Option<Role>> {
    role.map(|r| Role::parse(r).ok_or_else(|| AppError::bad("role is \"admin\" or \"viewer\""))).transpose()
}

pub async fn user_create(State(app): State<AppState>, Json(b): Json<UserBody>) -> Result<Json<Value>> {
    let name = b.name.ok_or_else(|| AppError::bad("an account needs a name"))?;
    let password = b.password.ok_or_else(|| AppError::bad("an account needs a password"))?;
    let role = parse_role(b.role.as_deref())?.unwrap_or(Role::Viewer);
    let app2 = app.clone();
    let id = tokio::task::spawn_blocking(move || -> Result<i64> {
        let c = app2.db.get()?;
        // The first account is the one that manages the server.
        let role = if auth::count_users(&c).0 == 0 { Role::Admin } else { role };
        auth::user_add(&c, &name, &password, role)
    })
    .await??;
    Ok(Json(json!({ "ok": true, "id": id })))
}

pub async fn user_update(
    State(app): State<AppState>,
    Extension(who): Extension<Who>,
    Path(id): Path<i64>,
    Json(b): Json<UserBody>,
) -> Result<Json<Value>> {
    let role = parse_role(b.role.as_deref())?;
    let modes = app.auth.modes();
    // An admin who resets their own password stays signed in on this device.
    let keep = who.session.filter(|_| who.user.as_ref().map(|u| u.id) == Some(id));
    let app2 = app.clone();
    tokio::task::spawn_blocking(move || -> Result<()> {
        let mut c = app2.db.get()?;
        let tx = c.transaction()?;
        auth::user_get(&tx, id)?;
        if let Some(name) = &b.name {
            let name = auth::check_name(name)?;
            let taken: bool =
                tx.query_row("SELECT EXISTS(SELECT 1 FROM users WHERE name=?1 AND id<>?2)", params![name, id], |r| r.get(0))?;
            if taken {
                return Err(AppError::bad(format!("there is already an account called \"{name}\"")));
            }
            tx.execute("UPDATE users SET name=?1, updated_at=?2 WHERE id=?3", params![name, crate::util::now(), id])?;
        }
        if let Some(role) = role {
            tx.execute("UPDATE users SET role=?1, updated_at=?2 WHERE id=?3", params![role.as_str(), crate::util::now(), id])?;
            auth::check_modes(&tx, modes).map_err(|_| AppError::bad("this is the last admin account; make another one first"))?;
        }
        if let Some(password) = &b.password {
            auth::user_set_password(&tx, id, password, keep)?;
        }
        tx.commit()?;
        Ok(())
    })
    .await??;
    app.auth.forget();
    Ok(Json(json!({ "ok": true })))
}

pub async fn user_delete(State(app): State<AppState>, Path(id): Path<i64>) -> Result<Json<Value>> {
    let modes = app.auth.modes();
    blocking(|| -> Result<()> {
        let mut c = app.db.get()?;
        let tx = c.transaction()?;
        auth::user_get(&tx, id)?;
        tx.execute("DELETE FROM users WHERE id=?1", [id])?;
        auth::check_modes(&tx, modes).map_err(|_| match (modes.outside, modes.home) {
            (Outside::SignIn, Home::Open) => {
                AppError::bad("outside connections sign in with this account; turn outside access off or add another account first")
            }
            _ => AppError::bad("this is the last admin account; make another one first"),
        })?;
        tx.commit()?;
        Ok(())
    })?;
    app.auth.forget();
    Ok(Json(json!({ "ok": true })))
}
