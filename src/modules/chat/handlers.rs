//! Assistant routes under `/namespaces/{namespace}/chat`.

use axum::Router;
use axum::extract::{Path, State};
use axum::routing::{get, post};
use serde_json::json;

use super::{Owner, embeddings, service, sessions};
use crate::app::{Reply, no_content, ok};
use crate::core::errors::Result;
use crate::core::validate::{integer, query_integer, text, uuid_or};
use crate::middleware::body::{Body, Query};
use crate::middleware::rate_limit::{CHAT, Limit};
use crate::modules::files::upload::Attachable;
use crate::modules::namespaces::service::Access;
use crate::state::App;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/{namespace}/chat", post(converse))
        .route("/{namespace}/chat/sessions", get(list))
        .route("/{namespace}/chat/sessions/{session}", get(show).patch(rename).delete(delete))
        .route("/{namespace}/chat/search", get(search))
        .route("/{namespace}/chat/embeddings", post(backfill))
        .route("/{namespace}/chat/log_buffer", get(log_buffer))
}

async fn converse(State(app): State<App>, access: Access, _: Limit<CHAT>, sent: Attachable) -> Reply {
    let max = app.config.chat.max_prompt_characters;
    let mut fields = sent.body.fields()?;
    let rule = text().min(1, "Type a message.").max_or(max, &format!("A message must be {max} characters or fewer."));
    let message = fields.required("message", &rule);
    let session = fields.optional("session_id", &uuid_or("That is not a session identifier."));
    fields.finish()?;
    ok(service::converse(&app, access, message, session, sent.file).await?)
}

/// Reads a query that holds nothing but `limit`.
fn limit(query: &Query) -> Result<Option<i64>> {
    let mut fields = query.fields()?;
    let limit = fields.optional("limit", &query_integer(1, 100));
    fields.finish()?;
    Ok(limit)
}

async fn list(State(app): State<App>, access: Access, query: Query) -> Reply {
    ok(json!({ "sessions": sessions::list(&app, Owner::of(&access), limit(&query)?).await? }))
}

async fn show(State(app): State<App>, access: Access, Path((_, id)): Path<(String, String)>, query: Query) -> Reply {
    ok(service::read(&app, Owner::of(&access), &id, limit(&query)?).await?)
}

async fn rename(State(app): State<App>, access: Access, Path((_, id)): Path<(String, String)>, body: Body) -> Reply {
    let mut fields = body.fields()?;
    let rule = text().max_or(sessions::MAX_TITLE, "A conversation name must be 120 characters or fewer.");
    let title = fields.required("title", &rule);
    fields.finish()?;
    ok(json!({ "session": sessions::rename(&app, Owner::of(&access), &id, title).await? }))
}

async fn delete(State(app): State<App>, access: Access, Path((_, id)): Path<(String, String)>) -> Reply {
    sessions::delete(&app, Owner::of(&access), &id).await?;
    no_content()
}

async fn search(State(app): State<App>, access: Access, query: Query) -> Reply {
    let mut fields = query.fields()?;
    let wanted = fields.required("q", &text().min(1, "Type something to search for.").max(500));
    let limit = fields.optional("limit", &query_integer(1, 20));
    fields.finish()?;
    ok(embeddings::search(&app, Owner::of(&access), &wanted, limit).await?)
}

async fn backfill(State(app): State<App>, access: Access, _: Limit<CHAT>, body: Body) -> Reply {
    let mut fields = body.fields()?;
    let limit = fields.optional("limit", &integer(1, app.config.chat.embedding_backfill_limit));
    fields.finish()?;
    ok(embeddings::backfill(&app, Owner::of(&access), limit).await?)
}

async fn log_buffer(State(app): State<App>, _: Access) -> Reply {
    ok(app.chat_log.state())
}
