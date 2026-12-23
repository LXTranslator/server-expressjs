//! Export format routes under `/namespaces/{namespace}`.

use std::sync::LazyLock;

use axum::Router;
use axum::extract::{Path, State};
use axum::routing::{get, patch};
use regex::Regex;
use serde_json::json;

use super::service::{self, FIELD_NAME, Input};
use crate::app::{Reply, created, no_content, ok};
use crate::core::validate::{Boolean, Fields, Nullable, OneOf, Text, text};
use crate::infrastructure::models::LeafShape;
use crate::middleware::body::Body;
use crate::modules::namespaces::service::Access;
use crate::state::App;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/{namespace}/export_formats", get(list).post(create))
        .route("/{namespace}/export_formats/{id}", patch(change).delete(remove))
}

pub fn format_id() -> Text {
    static PATTERN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new("^[a-z0-9_]{2,50}$").expect("the format pattern compiles"));
    text()
        .lowercase()
        .matches(&PATTERN, "Use 2 to 50 lowercase letters, digits and underscores for the format identifier.")
}

fn field_name() -> Text {
    text()
        .lowercase()
        .matches(&FIELD_NAME, "A field name starts with a letter and holds lowercase letters, digits and underscores.")
}

fn read(fields: &mut Fields) -> Input {
    Input {
        name: None,
        description: fields.optional("description", &text().max(500)),
        leaf_shape: fields
            .optional("leaf_shape", &OneOf(&["OBJECT", "STRING"]))
            .and_then(|label| LeafShape::parse(&label)),
        value_field: fields.optional("value_field", &field_name()),
        hash_field: fields.optional("hash_field", &Nullable(field_name())),
        nested: fields.optional("nested", &Boolean),
    }
}

async fn list(State(app): State<App>, access: Access) -> Reply {
    ok(json!({ "export_formats": service::list(&app, access.namespace.id).await? }))
}

async fn create(State(app): State<App>, access: Access, body: Body) -> Reply {
    let mut fields = body.fields()?;
    let id = fields.required("format_id", &format_id());
    let name = fields.required("name", &text().min(1, "Name the format.").max(80));
    let input = read(&mut fields);
    fields.finish()?;
    access.require_admin()?;
    created(json!({ "export_format": service::create(&app, access.namespace.id, id, name, input).await? }))
}

async fn change(State(app): State<App>, access: Access, Path((_, id)): Path<(String, String)>, body: Body) -> Reply {
    let mut fields = body.fields()?;
    let rule = text().min(1, "Too small: expected string to have >=1 characters").max(80);
    let name = fields.optional("name", &rule);
    let input = Input { name, ..read(&mut fields) };
    fields.finish()?;
    access.require_admin()?;
    ok(json!({ "export_format": service::change(&app, access.namespace.id, &id, input).await? }))
}

async fn remove(State(app): State<App>, access: Access, Path((_, id)): Path<(String, String)>) -> Reply {
    access.require_admin()?;
    service::remove(&app, access.namespace.id, &id).await?;
    no_content()
}
