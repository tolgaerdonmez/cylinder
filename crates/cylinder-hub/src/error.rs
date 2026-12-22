//! The error answer of every call (contract 5.2).

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

/// Result of a hub operation.
pub type ApiResult<T> = Result<T, ApiError>;

/// One non-2xx answer: `{ "error": { "code", "message", "retry_after_ms" } }`.
#[derive(Debug, Clone)]
pub struct ApiError {
    /// HTTP status.
    pub status: u16,
    /// Stable code from the contract.
    pub code: &'static str,
    /// Text for people.
    pub message: String,
    /// When to try again.
    pub retry_after_ms: Option<i64>,
    /// The request as it stands, for `already_decided`.
    pub request: Option<Value>,
}

impl ApiError {
    /// An error with `status`, `code` and `message`.
    pub fn new(status: u16, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            retry_after_ms: None,
            request: None,
        }
    }

    /// `400 invalid`.
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(400, "invalid", message)
    }

    /// `404 not_found`.
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(404, "not_found", message)
    }

    /// `401 unauthenticated`.
    pub fn unauthenticated(message: impl Into<String>) -> Self {
        Self::new(401, "unauthenticated", message)
    }

    /// `401 bad_signature`.
    pub fn bad_signature(message: impl Into<String>) -> Self {
        Self::new(401, "bad_signature", message)
    }

    /// `403 device_revoked`.
    #[must_use]
    pub fn revoked() -> Self {
        Self::new(
            403,
            "device_revoked",
            "this device was removed: wipe its keys and pair again",
        )
    }

    fn internal(message: impl std::fmt::Display) -> Self {
        eprintln!("cy-hub: {message}");
        Self::new(500, "internal", "the hub failed; see its log")
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ApiError {}

impl From<rusqlite::Error> for ApiError {
    fn from(e: rusqlite::Error) -> Self {
        Self::internal(e)
    }
}

impl From<serde_json::Error> for ApiError {
    fn from(e: serde_json::Error) -> Self {
        Self::internal(e)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut body = json!({ "error": {
            "code": self.code, "message": self.message, "retry_after_ms": self.retry_after_ms,
        } });
        if let Some(request) = self.request {
            body["request"] = request;
        }
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        (status, Json(body)).into_response()
    }
}
