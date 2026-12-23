//! Routes under `/namespaces`.

use axum::Router;
use axum::extract::State;
use axum::routing::get;
use serde_json::json;

use super::service::{self, Access};
use crate::app::{Reply, ok};
use crate::middleware::auth::Auth;
use crate::modules::{account_keys, chat, export_formats, orgs, projects};
use crate::state::App;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/", get(list))
        .route("/{namespace}", get(show).delete(orgs::handlers::delete))
        .merge(orgs::handlers::routes())
        .merge(account_keys::handlers::routes())
        .merge(export_formats::handlers::routes())
        .merge(projects::handlers::namespace_routes())
        .merge(chat::handlers::routes())
}

async fn list(State(app): State<App>, auth: Auth) -> Reply {
    ok(json!({ "namespaces": service::list(&app, &auth.account).await? }))
}

async fn show(access: Access) -> Reply {
    ok(json!({ "namespace": access.namespace.public(), "role": access.role.label() }))
}
