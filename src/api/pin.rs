//! The adult PIN's requests (see `crate::pin`): `GET /pin` for anyone who may watch, `PUT` and `DELETE` for an admin,
//! and `POST /pin/unlock`, with which whoever is watching opens one title.

use super::{blocking, AppState};
use crate::auth::Who;
use crate::error::{AppError, Result};
use crate::pin;
use crate::util::now;
use axum::extract::{Query, State};
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
pub struct Asked {
    #[serde(default)]
    item: Option<i64>,
    #[serde(default)]
    file: Option<i64>,
}

/// `GET /pin`: whether there is a PIN, the age above which titles ask for it, and how many films and shows do now.
/// With `?item=` or `?file=`, also whether that title plays for whoever asks without the PIN now (`open`): a title
/// that needs none, or one they opened lately.
pub async fn get(State(app): State<AppState>, Extension(who): Extension<Who>, Query(q): Query<Asked>) -> Result<Json<Value>> {
    blocking(|| -> Result<Value> {
        let mut out = state(&app)?;
        if q.item.is_some() || q.file.is_some() {
            let c = app.db.get()?;
            let title = match (q.item, q.file) {
                (Some(item), _) => pin::locked_title(&c, item)?,
                (None, Some(file)) => pin::locked_file(&c, file)?,
                _ => None,
            };
            let open = title.is_none_or(|title| app.pins.is_open(&pin::who_key(&who), title, now()));
            out["open"] = json!(open);
            out["item"] = json!(title);
        }
        Ok(out)
    })
    .map(Json)
}

fn state(app: &AppState) -> Result<Value> {
    let limit = pin::limit();
    let age = limit.unwrap_or_else(|| app.db.setting("pin.age").and_then(|a| a.trim().parse::<u8>().ok()).unwrap_or(pin::DEFAULT_AGE));
    let titles: i64 = match limit {
        Some(_) => app.db.get()?.query_row(
            &format!("SELECT COUNT(*) FROM items i WHERE i.kind IN ('movie','show','video') AND i.hidden=0 AND {}", pin::LOCKED_SQL),
            [],
            |r| r.get(0),
        )?,
        None => 0,
    };
    Ok(json!({ "on": limit.is_some(), "age": age, "titles": titles, "unlocked_for": pin::UNLOCKED_FOR }))
}

#[derive(Deserialize)]
pub struct SetPin {
    /// A new PIN: to set one, or to change it.
    #[serde(default)]
    pin: Option<String>,
    #[serde(default)]
    age: Option<u8>,
    /// The PIN that is set: needed for any change while there is one.
    #[serde(default)]
    current: Option<String>,
}

/// `PUT /pin`: sets a PIN, or, given the one that is set as `current`, changes the PIN or the age.
pub async fn put(State(app): State<AppState>, Json(body): Json<SetPin>) -> Result<Json<Value>> {
    blocking(|| -> Result<Value> {
        if let Some(age) = body.age {
            if age > pin::OLDEST_AGE {
                return Err(AppError::bad(format!("an age is 0 to {}", pin::OLDEST_AGE)));
            }
        }
        let set = app.db.setting("pin.hash").is_some_and(|h| !h.is_empty());
        if set {
            let current = body.current.as_deref().ok_or_else(|| AppError::bad("the PIN that is set is needed to change it"))?;
            app.pins.check(&app.db, current, now())?;
        } else if body.pin.is_none() {
            return Err(AppError::bad("there is no PIN yet: give one, 4 to 8 digits"));
        } else {
            // A new PIN where there was none: wrong ones guessed at an earlier one count for nothing.
            app.pins.forget_tries();
        }
        if let Some(code) = body.pin.as_deref() {
            pin::check_code(code)?;
            let hash = crate::auth::hash_password(code).map_err(AppError::Internal)?;
            app.db.set_setting("pin.hash", &hash)?;
        }
        if let Some(age) = body.age.or(if set { None } else { Some(pin::DEFAULT_AGE) }) {
            app.db.set_setting("pin.age", &age.to_string())?;
        }
        pin::reload(&app.db);
        // What was opened with the old PIN, or under the old age, is closed again.
        app.pins.close_all();
        state(&app)
    })
    .map(Json)
}

#[derive(Deserialize)]
pub struct GivenPin {
    pin: String,
}

/// `DELETE /pin`: takes the PIN off, given the PIN.
pub async fn delete(State(app): State<AppState>, Json(body): Json<GivenPin>) -> Result<Json<Value>> {
    blocking(|| -> Result<Value> {
        if !app.db.setting("pin.hash").is_some_and(|h| !h.is_empty()) {
            return state(&app);
        }
        app.pins.check(&app.db, &body.pin, now())?;
        app.db.set_setting("pin.hash", "")?;
        pin::reload(&app.db);
        app.pins.close_all();
        state(&app)
    })
    .map(Json)
}

#[derive(Deserialize)]
pub struct Unlock {
    pin: String,
    /// The title, or one of its files: an episode opens its whole show.
    #[serde(default)]
    item: Option<i64>,
    #[serde(default)]
    file: Option<i64>,
}

/// `POST /pin/unlock`: opens a title for whoever entered its PIN, for `unlocked_for` seconds. A title that needs no PIN
/// is answered as opened.
pub async fn unlock(State(app): State<AppState>, Extension(who): Extension<Who>, Json(body): Json<Unlock>) -> Result<Json<Value>> {
    blocking(|| -> Result<Value> {
        let title = {
            let c = app.db.get()?;
            match (body.item, body.file) {
                (Some(item), _) => pin::locked_title(&c, item)?,
                (None, Some(file)) => pin::locked_file(&c, file)?,
                (None, None) => return Err(AppError::bad("say which title: item or file")),
            }
        };
        let Some(title) = title else { return Ok(json!({ "ok": true })) };
        let t = now();
        app.pins.check(&app.db, &body.pin, t)?;
        app.pins.open(&pin::who_key(&who), title, t);
        Ok(json!({ "ok": true, "item": title, "until": t + pin::UNLOCKED_FOR }))
    })
    .map(Json)
}
