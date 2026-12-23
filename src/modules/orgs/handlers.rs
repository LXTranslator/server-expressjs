//! Organization routes under `/namespaces`.

use axum::Router;
use axum::extract::{Path, State};
use axum::routing::{get, patch, post};
use serde_json::json;

use super::service;
use crate::app::{Reply, created, no_content, ok};
use crate::core::validate::{OneOf, email, text, url};
use crate::infrastructure::models::{Account, AccountType, Role};
use crate::middleware::auth::Auth;
use crate::middleware::body::Body;
use crate::modules::accounts::service::Profile;
use crate::modules::auth::rules::user_id;
use crate::modules::namespaces::service::Access;
use crate::state::App;

const ROLES: OneOf = OneOf(&["OWNER", "ADMIN", "MEMBER"]);

pub fn routes() -> Router<App> {
    Router::new()
        .route("/organizations", post(create))
        .route("/{namespace}/settings", patch(change_profile))
        .route("/{namespace}/settings/members", get(list_members).post(add_member))
        .route("/{namespace}/settings/members/{id}", patch(change_role).delete(remove_member))
}

async fn create(State(app): State<App>, auth: Auth, body: Body) -> Reply {
    let mut fields = body.fields()?;
    let user_id = fields.required("user_id", &user_id());
    let email = fields.required("email", &email());
    let display_name = fields.optional("display_name", &display_name());
    let description = fields.optional("description", &text().max(500));
    fields.finish()?;
    let mut organization = Account::new(AccountType::Org, user_id, email, String::new());
    organization.display_name = display_name.or_else(|| Some(organization.user_id.clone()));
    organization.description = description;
    let organization = service::create(&app, auth.account.id, organization).await?;
    created(json!({ "namespace": organization.public() }))
}

fn display_name() -> crate::core::validate::Text {
    text().min(1, "Too small: expected string to have >=1 characters").max(120)
}

async fn change_profile(State(app): State<App>, mut access: Access, body: Body) -> Reply {
    let mut fields = body.fields()?;
    let profile = Profile {
        display_name: fields.optional("display_name", &display_name()),
        description: fields.optional("description", &text().max(500)),
        website_url: fields.optional("website_url", &url()),
        email: fields.optional("email", &email()),
    };
    fields.finish()?;
    service::change_profile(&app, &mut access, profile).await?;
    ok(json!({ "namespace": access.namespace.public() }))
}

pub async fn delete(State(app): State<App>, access: Access, body: Body) -> Reply {
    let mut fields = body.fields()?;
    let rule = text().min(1, "Type the organization id to confirm.").max(32);
    let confirmation = fields.required("confirm_user_id", &rule);
    fields.finish()?;
    service::delete(&app, &access, &confirmation).await?;
    no_content()
}

async fn list_members(State(app): State<App>, access: Access) -> Reply {
    ok(json!({ "members": service::list_members(&app, &access).await? }))
}

async fn add_member(State(app): State<App>, access: Access, body: Body) -> Reply {
    let mut fields = body.fields()?;
    let rule = text().min(1, "Enter the user id or email address of the person to invite.").max(254);
    let identifier = fields.required("identifier", &rule);
    let role = fields.optional("role", &ROLES);
    fields.finish()?;
    let role = role.as_deref().and_then(Role::parse);
    created(json!({ "member": service::add_member(&app, &access, &identifier, role).await? }))
}

async fn change_role(
    State(app): State<App>,
    access: Access,
    Path((_, id)): Path<(String, String)>,
    body: Body,
) -> Reply {
    let mut fields = body.fields()?;
    let role = fields.required("role", &ROLES);
    fields.finish()?;
    let role = Role::parse(&role).unwrap_or(Role::Member);
    ok(json!({ "member": service::change_role(&app, &access, &id, role).await? }))
}

async fn remove_member(State(app): State<App>, access: Access, Path((_, id)): Path<(String, String)>) -> Reply {
    service::remove_member(&app, &access, &id).await?;
    no_content()
}
