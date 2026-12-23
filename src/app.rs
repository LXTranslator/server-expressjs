//! Puts the routes together.

use axum::extract::Request;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router, middleware};
use serde_json::{Value, json};

use crate::core::errors::{AppError, Result};
use crate::core::time::now_json;
use crate::middleware::context;
use crate::modules::{accounts, auth, namespaces};
use crate::state::App;

/// What a handler returns: a success envelope or an error.
pub type Reply = Result<Response>;

pub fn ok(data: Value) -> Reply {
    Ok(Json(json!({ "data": data })).into_response())
}

pub fn created(data: Value) -> Reply {
    Ok((StatusCode::CREATED, Json(json!({ "data": data }))).into_response())
}

/// The work was accepted and continues in the background.
pub fn accepted(data: Value) -> Reply {
    Ok((StatusCode::ACCEPTED, Json(json!({ "data": data }))).into_response())
}

pub fn no_content() -> Reply {
    Ok(StatusCode::NO_CONTENT.into_response())
}

pub fn router(app: App) -> Router {
    let api = Router::new()
        .route("/health", get(health))
        .nest("/auth", auth::handlers::routes())
        .nest("/settings", accounts::handlers::routes())
        .nest("/namespaces", namespaces::handlers::routes());
    Router::new()
        .nest("/api/v1", api)
        .fallback(not_found)
        .method_not_allowed_fallback(not_found)
        .layer(middleware::from_fn_with_state(app.clone(), context::wrap))
        .with_state(app)
}

async fn health() -> Reply {
    ok(json!({ "status": "ok", "timestamp": now_json() }))
}

async fn not_found(request: Request) -> AppError {
    AppError::not_found(format!("No route matches {} {}.", request.method(), request.uri()))
}
