//! Routes under `/settings`.

use axum::Router;
use axum::extract::State;
use axum::routing::{get, patch, post};
use serde_json::json;

use super::service::{self, Profile};
use crate::app::{Reply, ok};
use crate::core::validate::{Text, email, raw_text, text, url};
use crate::middleware::auth::Auth;
use crate::middleware::body::Body;
use crate::middleware::rate_limit::{AUTH, Limit};
use crate::modules::auth::rules::{confirmed_password, user_id};
use crate::state::App;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/", get(show))
        .route("/confirm", post(confirm))
        .route("/identifier", patch(change_user_id))
        .route("/email", patch(change_email))
        .route("/password", patch(change_password))
        .route("/profile", patch(change_profile))
}

fn settings_token() -> Text {
    raw_text().min(1, "Confirm your password first.").max(4096)
}

async fn show(auth: Auth) -> Reply {
    ok(json!({ "account": auth.account.public() }))
}

async fn confirm(State(app): State<App>, auth: Auth, _: Limit<AUTH>, body: Body) -> Reply {
    let mut fields = body.fields()?;
    let password = fields.required("password", &raw_text().min(1, "Enter your current password.").max(200));
    fields.finish()?;
    let issued = service::issue_settings_token(&app, &auth.account, &password).await?;
    ok(json!({ "token": issued.token, "expires_in": issued.expires_in }))
}

async fn change_user_id(State(app): State<App>, mut auth: Auth, body: Body) -> Reply {
    let mut fields = body.fields()?;
    let token = fields.required("token", &settings_token());
    let user_id = fields.required("user_id", &user_id());
    fields.finish()?;
    service::change_user_id(&app, &mut auth.account, &token, user_id).await?;
    ok(json!({ "account": auth.account.public() }))
}

async fn change_email(State(app): State<App>, mut auth: Auth, body: Body) -> Reply {
    let mut fields = body.fields()?;
    let token = fields.required("token", &settings_token());
    let email = fields.required("email", &email());
    fields.finish()?;
    service::change_email(&app, &mut auth.account, &token, email).await?;
    ok(json!({ "account": auth.account.public() }))
}

async fn change_password(State(app): State<App>, auth: Auth, body: Body) -> Reply {
    let mut fields = body.fields()?;
    let token = fields.required("token", &settings_token());
    let password = confirmed_password(&mut fields);
    fields.finish()?;
    let message = match service::change_password(&app, auth.account.id, &token, &password, auth.session.id).await? {
        0 => "Your password has been updated.".to_owned(),
        1 => "Your password has been updated. 1 other session signed out.".to_owned(),
        count => format!("Your password has been updated. {count} other sessions signed out."),
    };
    ok(json!({ "message": message }))
}

async fn change_profile(State(app): State<App>, mut auth: Auth, body: Body) -> Reply {
    let mut fields = body.fields()?;
    let profile = Profile {
        display_name: fields.optional("display_name", &text().max(120)),
        description: fields.optional("description", &text().max(500)),
        website_url: fields.optional("website_url", &url()),
        email: None,
    };
    fields.finish()?;
    service::change_profile(&app, &mut auth.account, profile).await?;
    ok(json!({ "account": auth.account.public() }))
}
