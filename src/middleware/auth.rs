//! Turns the bearer credential of a request into an account.

use axum::extract::FromRequestParts;
use axum::http::header::{AUTHORIZATION, USER_AGENT};
use axum::http::request::Parts;

use super::context::{Caller, Context};
use crate::core::errors::{AppError, Result};
use crate::infrastructure::models::{Account, Session, SessionKind};
use crate::modules::accounts::service::find_by_id;
use crate::modules::auth::{api_tokens, sessions};
use crate::state::App;

/// The signed in account and the session or API token it used.
#[derive(Clone)]
pub struct Auth {
    pub account: Account,
    pub session: Session,
}

fn bearer(parts: &Parts) -> Option<&str> {
    let mut words = parts.headers.get(AUTHORIZATION)?.to_str().ok()?.split(' ');
    let scheme = words.next()?;
    let token = words.next()?.trim();
    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then_some(token)
}

async fn resolve(app: &App, token: &str) -> Result<Auth> {
    let is_api_token = api_tokens::is_api_token(token);
    let session = if is_api_token {
        sessions::find_live_by_token(app, token)
            .await?
            .ok_or_else(|| AppError::unauthorized("This API token is invalid, revoked or expired."))?
    } else {
        let claims = app.tokens.verify_access(token)?;
        let session = sessions::find_live(app, claims.jti)
            .await?
            .ok_or_else(|| AppError::unauthorized("This session has ended. Sign in again."))?;
        if session.account_id != claims.sub {
            return Err(AppError::unauthorized("The session token is invalid or has expired."));
        }
        session
    };
    let account = find_by_id(&app.db, session.account_id).await?.ok_or_else(|| {
        let what = if is_api_token { "token" } else { "session" };
        AppError::unauthorized(format!("The account for this {what} no longer exists."))
    })?;
    if account.is_locked() {
        return Err(AppError::unauthorized("This account is temporarily locked."));
    }
    Ok(Auth { account, session })
}

impl FromRequestParts<App> for Auth {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        let token = bearer(parts).ok_or_else(|| AppError::unauthorized("A bearer token is required."))?;
        let auth = resolve(app, token).await?;
        sessions::touch(app, &auth.session);
        Context::of(parts).set_caller(Caller {
            account_id: auth.account.id,
            session_id: auth.session.id,
            kind: auth.session.kind,
        });
        Ok(auth)
    }
}

/// A person who signed in, not a script holding an API token.
pub struct Person(pub Auth);

impl FromRequestParts<App> for Person {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        let auth = Auth::from_request_parts(parts, app).await?;
        if auth.session.kind == SessionKind::Api {
            return Err(AppError::forbidden("Sign in to manage API tokens. A token cannot manage tokens."));
        }
        Ok(Self(auth))
    }
}

/// The browser or tool that sent the request, kept so a person can recognise a session.
pub struct Agent(pub Option<String>);

impl FromRequestParts<App> for Agent {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, _: &App) -> Result<Self> {
        Ok(Self(parts.headers.get(USER_AGENT).and_then(|value| value.to_str().ok()).map(str::to_owned)))
    }
}
