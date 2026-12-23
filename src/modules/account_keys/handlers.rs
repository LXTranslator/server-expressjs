//! AI credential routes under `/namespaces/{namespace}/settings`. All of them need the ADMIN role.

use axum::Router;
use axum::extract::{Path, State};
use axum::routing::{get, patch, post};
use serde_json::json;

use super::service::{self, Input};
use crate::app::{Reply, created, no_content, ok};
use crate::core::validate::{Boolean, Fields, List, Nullable, integer, text, uuid};
use crate::middleware::body::Body;
use crate::modules::namespaces::service::Access;
use crate::state::App;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/{namespace}/settings/ai_keys", get(list).post(add))
        .route("/{namespace}/settings/ai_keys/reorder", post(reorder))
        .route("/{namespace}/settings/ai_keys/{id}", patch(change).delete(remove))
}

async fn list(State(app): State<App>, access: Access) -> Reply {
    access.require_admin()?;
    ok(json!({ "keys": service::list(&app, access.namespace.id).await? }))
}

fn models(fields: &mut Fields) -> Input {
    let model = || text().max(100);
    Input {
        chat_model: fields.optional("chat_model", &model()),
        embedding_model: fields.optional("embedding_model", &Nullable(model())),
        ..Input::default()
    }
}

fn settings(fields: &mut Fields, input: Input) -> Input {
    Input {
        label: fields.optional("label", &text().max(80)),
        priority_order: fields.optional("priority_order", &integer(1, 1000)),
        is_active: fields.optional("is_active", &Boolean),
        ..input
    }
}

async fn add(State(app): State<App>, access: Access, body: Body) -> Reply {
    access.require_admin()?;
    let mut fields = body.fields()?;
    let provider = fields.required("provider", &text().max(50));
    let input = models(&mut fields);
    let secret = text().min(8, "That does not look like a valid API key.").max_or(500, "The API key is too long.");
    let api_key = fields.required("api_key", &secret);
    let input = settings(&mut fields, input);
    fields.finish()?;
    created(json!({ "key": service::add(&app, access.namespace.id, provider, &api_key, input).await? }))
}

async fn change(State(app): State<App>, access: Access, Path((_, id)): Path<(String, String)>, body: Body) -> Reply {
    access.require_admin()?;
    let mut fields = body.fields()?;
    let provider = fields.optional("provider", &text().max(50));
    let input = models(&mut fields);
    let secret = text().min(8, "Too small: expected string to have >=8 characters").max(500);
    let api_key = fields.optional("api_key", &secret);
    let input = Input { provider, api_key, ..settings(&mut fields, input) };
    fields.finish()?;
    ok(json!({ "key": service::change(&app, access.namespace.id, &id, input).await? }))
}

async fn reorder(State(app): State<App>, access: Access, body: Body) -> Reply {
    access.require_admin()?;
    let mut fields = body.fields()?;
    let rule = List {
        item: uuid(),
        min: (1, "Too small: expected array to have >=1 items"),
        max: (50, "Too big: expected array to have <=50 items"),
    };
    let order = fields.required("ordered_key_ids", &rule);
    fields.finish()?;
    ok(json!({ "keys": service::reorder(&app, access.namespace.id, &order).await? }))
}

async fn remove(State(app): State<App>, access: Access, Path((_, id)): Path<(String, String)>) -> Reply {
    access.require_admin()?;
    service::remove(&app, access.namespace.id, &id).await?;
    no_content()
}
