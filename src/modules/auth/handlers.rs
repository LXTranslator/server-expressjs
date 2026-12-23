//! Routes under `/auth`.

use axum::Router;
use axum::extract::{Path, State};
use axum::routing::{delete, get, post};
use serde_json::{Value, json};

use super::rules::{NOT_VALID, confirmed_password, second_factor_code, settings_token, user_id, user_id_format};
use super::service::SignIn;
use super::sessions::{self, SignedIn};
use super::{api_tokens, mfa, oauth, service};
use crate::app::{Reply, created, no_content, ok};
use crate::core::errors::Result;
use crate::core::validate::{Text, email, integer, query_integer, raw_text, text, uuid};
use crate::infrastructure::db::Id;
use crate::infrastructure::models::{Account, SessionKind};
use crate::middleware::auth::{Agent, Auth, Person};
use crate::middleware::body::{Body, Query};
use crate::middleware::rate_limit::{AUTH, AVAILABILITY, Limit};
use crate::modules::accounts::service::redeem_settings_token;
use crate::modules::usage;
use crate::state::App;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/availability", get(availability))
        .route("/register", post(register))
        .route("/login", post(login))
        .route("/login/mfa", post(login_second_factor))
        .route("/password/forgot", post(forgot_password))
        .route("/password/reset", post(reset_password))
        .route("/me", get(me))
        .route("/logout", post(logout))
        .route("/sessions", get(list_sessions))
        .route("/sessions/revoke_others", post(revoke_other_sessions))
        .route("/sessions/{id}", delete(revoke_session))
        .route("/api_tokens", get(list_api_tokens).post(create_api_token))
        .route("/api_tokens/{id}", delete(revoke_api_token))
        .route("/usage", get(list_usage))
        .route("/usage/summary", get(summarise_usage))
        .route("/mfa", get(mfa_status))
        .route("/mfa/setup", post(mfa_setup))
        .route("/mfa/enable", post(mfa_enable))
        .route("/mfa/recovery_codes", post(mfa_regenerate))
        .route("/mfa/disable", post(mfa_disable))
        .route("/oauth/providers", get(oauth_providers))
        .route("/oauth/{provider}/login/start", post(oauth_start_login))
        .route("/oauth/login/callback", post(oauth_complete_login))
        .route("/oauth/{provider}/link/start", post(oauth_start_link))
        .route("/oauth/link/callback", post(oauth_complete_link))
        .route("/oauth/identities", get(oauth_identities))
        .route("/oauth/{provider}", delete(oauth_unlink))
}

fn session_json(account: &Account, session: &SignedIn) -> Value {
    json!({
        "account": account.public(),
        "access_token": session.token,
        "token_type": "Bearer",
        "expires_in": session.expires_in,
    })
}

fn sign_in_reply(result: SignIn) -> Reply {
    ok(match result {
        SignIn::Done(account, session) => session_json(&account, &session),
        SignIn::NeedsSecondFactor(challenge) => json!({
            "mfa_required": true,
            "challenge_token": challenge.token,
            "expires_in": challenge.expires_in,
        }),
    })
}

async fn availability(State(app): State<App>, _: Limit<AVAILABILITY>, query: Query) -> Reply {
    let mut fields = query.fields()?;
    let user_id = fields.optional("user_id", &user_id_format());
    let email = fields.optional("email", &email());
    let any = user_id.is_some() || email.is_some();
    fields.ensure(any, None, "Provide a user id or an email address to check.");
    fields.finish()?;
    ok(service::availability(&app, user_id, email).await?)
}

async fn register(State(app): State<App>, _: Limit<AUTH>, Agent(agent): Agent, body: Body) -> Reply {
    let mut fields = body.fields()?;
    let user_id = fields.required("user_id", &user_id());
    let email = fields.required("email", &email());
    let password = confirmed_password(&mut fields);
    fields.finish()?;
    let (account, session) = service::register(&app, user_id, email, &password, agent.as_deref()).await?;
    created(session_json(&account, &session))
}

async fn login(State(app): State<App>, _: Limit<AUTH>, Agent(agent): Agent, body: Body) -> Reply {
    let mut fields = body.fields()?;
    let identifier = fields.required("identifier", &text().min(1, "Enter your user id or email address.").max(254));
    let password = fields.required("password", &raw_text().min(1, "Enter your password.").max(200));
    fields.finish()?;
    sign_in_reply(service::login(&app, &identifier, &password, agent.as_deref()).await?)
}

async fn login_second_factor(State(app): State<App>, _: Limit<AUTH>, Agent(agent): Agent, body: Body) -> Reply {
    let mut fields = body.fields()?;
    let token = fields.required("challenge_token", &raw_text().min(1, NOT_VALID));
    let code = fields.required("code", &second_factor_code());
    fields.finish()?;
    let (account, session) = service::complete_challenge(&app, &token, &code, agent.as_deref()).await?;
    ok(session_json(&account, &session))
}

async fn forgot_password(State(app): State<App>, _: Limit<AUTH>, body: Body) -> Reply {
    let mut fields = body.fields()?;
    let email = fields.required("email", &email());
    fields.finish()?;
    // The same answer either way, so this does not tell who has an account.
    let mut data = json!({
        "message": "If that address has an account, a reset link is on its way. The link expires in 10 minutes.",
    });
    if let Some(token) = service::request_reset(&app, &email).await? {
        data["development_token"] = token.into();
    }
    ok(data)
}

async fn reset_password(State(app): State<App>, _: Limit<AUTH>, body: Body) -> Reply {
    let mut fields = body.fields()?;
    let token = fields.required("token", &raw_text().min(1, "The reset token is missing.").max(4096));
    let password = confirmed_password(&mut fields);
    fields.finish()?;
    service::reset(&app, &token, &password).await?;
    ok(json!({ "message": "Your password has been updated. Sign in with your new password." }))
}

async fn me(auth: Auth) -> Reply {
    ok(json!({ "account": auth.account.public() }))
}

async fn logout(State(app): State<App>, auth: Auth) -> Reply {
    sessions::revoke(&app, auth.account.id, &auth.session.id.to_string(), auth.session.kind).await?;
    no_content()
}

async fn list_sessions(State(app): State<App>, auth: Auth) -> Reply {
    let rows = sessions::list(&app, auth.account.id, SessionKind::Session).await?;
    let sessions: Vec<Value> = rows
        .iter()
        .map(|session| {
            let mut entry = session.public();
            entry["current"] = (session.id == auth.session.id).into();
            entry
        })
        .collect();
    ok(json!({ "sessions": sessions }))
}

async fn revoke_session(State(app): State<App>, auth: Auth, Path(id): Path<String>) -> Reply {
    sessions::revoke(&app, auth.account.id, &id, SessionKind::Session).await?;
    no_content()
}

async fn revoke_other_sessions(State(app): State<App>, auth: Auth) -> Reply {
    let except = Some(auth.session.id);
    let revoked = sessions::revoke_all(&app, auth.account.id, Some(SessionKind::Session), except).await?;
    ok(json!({ "revoked": revoked }))
}

async fn create_api_token(State(app): State<App>, Person(auth): Person, _: Limit<AUTH>, body: Body) -> Reply {
    let mut fields = body.fields()?;
    let name = text().min(1, "Name the token, so you can recognise it later.").max(100);
    let name = fields.required("name", &name);
    let days = fields.optional("expires_in_days", &integer(1, api_tokens::MAX_EXPIRY_DAYS));
    fields.finish()?;
    let (token, record) = api_tokens::create(&app, auth.account.id, name, days).await?;
    created(json!({
        "api_token": record.public(),
        "token": token,
        "warning": "Copy this token now. It cannot be shown again.",
    }))
}

async fn list_api_tokens(State(app): State<App>, auth: Auth) -> Reply {
    let rows = sessions::list(&app, auth.account.id, SessionKind::Api).await?;
    ok(json!({ "api_tokens": sessions::public(&rows) }))
}

async fn revoke_api_token(State(app): State<App>, Person(auth): Person, Path(id): Path<String>) -> Reply {
    sessions::revoke(&app, auth.account.id, &id, SessionKind::Api).await?;
    no_content()
}

async fn list_usage(State(app): State<App>, auth: Auth, query: Query) -> Reply {
    let mut fields = query.fields()?;
    let limit = fields.optional("limit", &query_integer(1, 500));
    let session_id = fields.optional("session_id", &uuid());
    fields.finish()?;
    let session_id = session_id.and_then(|id| Id::parse_str(&id).ok());
    ok(json!({ "usage": usage::service::list(&app, auth.account.id, session_id, limit).await? }))
}

async fn summarise_usage(State(app): State<App>, auth: Auth, query: Query) -> Reply {
    let mut fields = query.fields()?;
    let days = fields.optional("days", &query_integer(1, 90));
    fields.finish()?;
    ok(usage::service::summarise(&app, auth.account.id, days).await?)
}

async fn mfa_status(State(app): State<App>, auth: Auth) -> Reply {
    ok(mfa::describe(&app, auth.account.id).await?)
}

/// Reads a body that holds nothing but the settings token, and spends it.
async fn redeem_only(app: &App, account: &Account, body: &Body) -> Result<()> {
    let mut fields = body.fields()?;
    let token = fields.required("settings_token", &settings_token());
    fields.finish()?;
    redeem_settings_token(app, account.id, &token).await
}

async fn mfa_setup(State(app): State<App>, Person(auth): Person, _: Limit<AUTH>, body: Body) -> Reply {
    redeem_only(&app, &auth.account, &body).await?;
    let mut data = mfa::begin(&app, &auth.account).await?;
    data["warning"] = "Copy this secret now. It cannot be shown again.".into();
    created(data)
}

async fn mfa_enable(State(app): State<App>, Person(auth): Person, _: Limit<AUTH>, body: Body) -> Reply {
    let mut fields = body.fields()?;
    let token = fields.required("settings_token", &settings_token());
    let code = fields.required("code", &second_factor_code());
    fields.finish()?;
    redeem_settings_token(&app, auth.account.id, &token).await?;
    let codes = mfa::confirm(&app, auth.account.id, &code).await?;
    ok(json!({
        "enabled": true,
        "recovery_codes": codes,
        "warning": "Store these now. They cannot be shown again.",
    }))
}

async fn mfa_regenerate(State(app): State<App>, Person(auth): Person, _: Limit<AUTH>, body: Body) -> Reply {
    redeem_only(&app, &auth.account, &body).await?;
    let codes = mfa::regenerate(&app, auth.account.id).await?;
    ok(json!({ "recovery_codes": codes, "warning": "Store these now. They replace every earlier code." }))
}

async fn mfa_disable(State(app): State<App>, Person(auth): Person, _: Limit<AUTH>, body: Body) -> Reply {
    redeem_only(&app, &auth.account, &body).await?;
    mfa::disable(&app, auth.account.id).await?;
    no_content()
}

async fn oauth_providers(State(app): State<App>, _: Limit<AVAILABILITY>) -> Reply {
    ok(json!({ "providers": oauth::list_enabled(&app.config) }))
}

async fn oauth_start_login(State(app): State<App>, _: Limit<AUTH>, Path(provider): Path<String>, body: Body) -> Reply {
    body.fields()?.finish()?;
    ok(oauth::start(&app, &provider, None).await?)
}

async fn oauth_start_link(
    State(app): State<App>,
    Person(auth): Person,
    _: Limit<AUTH>,
    Path(provider): Path<String>,
    body: Body,
) -> Reply {
    body.fields()?.finish()?;
    ok(oauth::start(&app, &provider, Some(auth.account.id)).await?)
}

/// Reads the state and code the provider sent back.
fn callback(body: &Body) -> Result<(String, String)> {
    let within = |min: usize, max: usize| -> Text { text().min(min, NOT_VALID).max_or(max, NOT_VALID) };
    let mut fields = body.fields()?;
    let state = fields.required("state", &within(16, 128));
    let code = fields.required("code", &within(1, 2048));
    fields.finish()?;
    Ok((state, code))
}

async fn oauth_complete_login(State(app): State<App>, _: Limit<AUTH>, Agent(agent): Agent, body: Body) -> Reply {
    let (state, code) = callback(&body)?;
    sign_in_reply(oauth::complete_login(&app, &state, &code, agent.as_deref()).await?)
}

async fn oauth_complete_link(State(app): State<App>, Person(auth): Person, _: Limit<AUTH>, body: Body) -> Reply {
    let (state, code) = callback(&body)?;
    let identity = oauth::complete_link(&app, auth.account.id, &state, &code).await?;
    created(json!({ "identity": identity.public() }))
}

async fn oauth_identities(State(app): State<App>, auth: Auth) -> Reply {
    ok(json!({ "identities": oauth::list(&app, auth.account.id).await? }))
}

async fn oauth_unlink(State(app): State<App>, Person(auth): Person, Path(provider): Path<String>) -> Reply {
    oauth::unlink(&app, auth.account.id, &provider).await?;
    no_content()
}
