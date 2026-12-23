//! The one error type a request can end with, and the envelope it is sent in.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

pub type Result<T, E = AppError> = std::result::Result<T, E>;

#[derive(Debug, Clone)]
pub struct AppError {
    pub status: StatusCode,
    pub code: &'static str,
    /// Safe to show a client, except on an internal error, where it is only logged.
    pub message: String,
    pub details: Option<Value>,
}

macro_rules! kinds {
    ($($name:ident $status:ident $code:literal)*) => {$(
        pub fn $name(message: impl Into<String>) -> Self {
            Self { status: StatusCode::$status, code: $code, message: message.into(), details: None }
        }
    )*};
}

impl AppError {
    kinds! {
        bad_request BAD_REQUEST "BAD_REQUEST"
        validation UNPROCESSABLE_ENTITY "VALIDATION_FAILED"
        unauthorized UNAUTHORIZED "UNAUTHORIZED"
        forbidden FORBIDDEN "FORBIDDEN"
        not_found NOT_FOUND "NOT_FOUND"
        conflict CONFLICT "CONFLICT"
        payload_too_large PAYLOAD_TOO_LARGE "PAYLOAD_TOO_LARGE"
        unsupported_media_type UNSUPPORTED_MEDIA_TYPE "UNSUPPORTED_MEDIA_TYPE"
        too_many_requests TOO_MANY_REQUESTS "TOO_MANY_REQUESTS"
        unavailable SERVICE_UNAVAILABLE "SERVICE_UNAVAILABLE"
        internal INTERNAL_SERVER_ERROR "INTERNAL_ERROR"
    }

    pub fn is_internal(&self) -> bool {
        self.code == "INTERNAL_ERROR"
    }
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for AppError {}

impl From<sqlx::Error> for AppError {
    fn from(error: sqlx::Error) -> Self {
        Self::internal(format!("Database error: {error}"))
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let mut body = json!({ "code": self.code, "message": self.message });
        if self.is_internal() {
            body["message"] = "An unexpected error occurred. The incident has been logged.".into();
        } else if let Some(details) = &self.details {
            body["details"] = details.clone();
        }
        let mut response = (self.status, Json(json!({ "error": body }))).into_response();
        // The request log reads the failure from here, internal detail included.
        response.extensions_mut().insert(self);
        response
    }
}
