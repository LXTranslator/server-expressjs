//! Reads a JSON or form body, and the query, into one JSON value for the validators.

use axum::extract::{FromRequest, Request};
use axum::http::header::CONTENT_TYPE;
use axum::http::request::Parts;
use serde_json::{Map, Value};
use url::form_urlencoded;

use crate::core::errors::{AppError, Result};
use crate::core::validate::Fields;
use crate::state::App;

/// Largest JSON or form body. File uploads have their own limit.
pub const MAX_BODY_BYTES: usize = 1024 * 1024;

/// The body, or `None` when the request has none this API reads.
pub struct Body(Option<Value>);

impl Body {
    pub fn new(value: Value) -> Self {
        Self(Some(value))
    }

    pub fn fields(&self) -> Result<Fields<'_>> {
        Fields::body(self.0.as_ref())
    }
}

pub fn media_type(headers: &axum::http::HeaderMap) -> String {
    let raw = headers.get(CONTENT_TYPE).and_then(|value| value.to_str().ok()).unwrap_or_default();
    raw.split(';').next().unwrap_or_default().trim().to_lowercase()
}

impl FromRequest<App> for Body {
    type Rejection = AppError;

    async fn from_request(request: Request, _: &App) -> Result<Self> {
        let kind = media_type(request.headers());
        let is_json = kind == "application/json";
        if !is_json && kind != "application/x-www-form-urlencoded" {
            return Ok(Self(None));
        }
        let bytes = axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES)
            .await
            .map_err(|_| AppError::payload_too_large("The request body is larger than 1 MB."))?;
        if !is_json {
            return Ok(Self(Some(parse_form(&bytes))));
        }
        if bytes.is_empty() {
            return Ok(Self(Some(Map::new().into())));
        }
        serde_json::from_slice(&bytes)
            .map(|value| Self(Some(value)))
            .map_err(|error| AppError::bad_request(format!("The request body is not valid JSON: {error}.")))
    }
}

/// Reads `a=1&b=2`. A repeated name becomes a list, which no field here accepts.
fn parse_form(bytes: &[u8]) -> Value {
    let mut map = Map::new();
    for (name, value) in form_urlencoded::parse(bytes) {
        let value = Value::from(value.into_owned());
        match map.get_mut(name.as_ref()) {
            Some(Value::Array(list)) => list.push(value),
            Some(first) => *first = Value::Array(vec![first.take(), value]),
            None => drop(map.insert(name.into_owned(), value)),
        }
    }
    map.into()
}

/// The query string of a request.
pub struct Query(Value);

impl Query {
    pub fn fields(&self) -> Result<Fields<'_>> {
        Fields::query(&self.0)
    }
}

impl axum::extract::FromRequestParts<App> for Query {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, _: &App) -> Result<Self> {
        Ok(Self(parse_form(parts.uri.query().unwrap_or_default().as_bytes())))
    }
}
