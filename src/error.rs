//! HTTP error type. Anything convertible to `anyhow::Error` becomes a 500.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;

pub type Result<T, E = AppError> = std::result::Result<T, E>;

#[derive(Debug)]
pub enum AppError {
    NotFound(String),
    BadRequest(String),
    Forbidden(String),
    /// Nobody is signed in, and this needs someone to be.
    Unauthorized(String),
    TooMany(String),
    Unavailable(String),
    /// Not done, as something else is the way: the answer says which (its fields go beside the message).
    Conflict(String, serde_json::Value),
    /// A title that asks for the adult PIN, by the title it is locked as (an episode's show): 403 with `pin: true`.
    Pin(String, i64),
    Internal(anyhow::Error),
}

impl AppError {
    pub fn not_found(what: impl Into<String>) -> Self {
        AppError::NotFound(what.into())
    }
    pub fn bad(msg: impl Into<String>) -> Self {
        AppError::BadRequest(msg.into())
    }
    pub fn unavailable(msg: impl Into<String>) -> Self {
        AppError::Unavailable(msg.into())
    }
    /// The plain sentence inside, for showing next to something that failed.
    pub fn message(&self) -> String {
        match self {
            AppError::NotFound(m)
            | AppError::BadRequest(m)
            | AppError::Forbidden(m)
            | AppError::Unauthorized(m)
            | AppError::TooMany(m)
            | AppError::Unavailable(m)
            | AppError::Conflict(m, _)
            | AppError::Pin(m, _) => m.clone(),
            AppError::Internal(e) => format!("{e:#}"),
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        if let AppError::Conflict(msg, extra) = self {
            let mut body = serde_json::json!({ "error": msg });
            if let (Some(body), serde_json::Value::Object(extra)) = (body.as_object_mut(), extra) {
                body.extend(extra);
            }
            return (StatusCode::CONFLICT, Json(body)).into_response();
        }
        if let AppError::Pin(msg, title) = self {
            return (StatusCode::FORBIDDEN, Json(serde_json::json!({ "error": msg, "pin": true, "item": title }))).into_response();
        }
        let (status, msg) = match self {
            AppError::NotFound(m) => (StatusCode::NOT_FOUND, m),
            AppError::BadRequest(m) => (StatusCode::BAD_REQUEST, m),
            AppError::Forbidden(m) => (StatusCode::FORBIDDEN, m),
            AppError::Unauthorized(m) => (StatusCode::UNAUTHORIZED, m),
            AppError::TooMany(m) => (StatusCode::TOO_MANY_REQUESTS, m),
            AppError::Unavailable(m) => (StatusCode::SERVICE_UNAVAILABLE, m),
            AppError::Conflict(m, _) => (StatusCode::CONFLICT, m),
            AppError::Pin(m, _) => (StatusCode::FORBIDDEN, m),
            AppError::Internal(e) => {
                tracing::error!("internal error: {e:#}");
                (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}"))
            }
        };
        (status, Json(serde_json::json!({ "error": msg }))).into_response()
    }
}

impl<E: Into<anyhow::Error>> From<E> for AppError {
    fn from(e: E) -> Self {
        AppError::Internal(e.into())
    }
}
