//! Every credential an account can sign in with is one row: a session or an API token.

use chrono::TimeDelta;
use serde_json::Value;

use crate::core::errors::{AppError, Result};
use crate::core::text::truncate;
use crate::core::time::{Time, now, seconds_from_now};
use crate::infrastructure::db::{DbResult, Field, Id, Model, update};
use crate::infrastructure::models::{Account, Session, SessionKind};
use crate::infrastructure::secret_box::sha256_hex;
use crate::state::{App, State};
use crate::vals;

/// How stale `last_used_at` may be, so a busy client does not write on every request.
const LAST_USED_REFRESH: TimeDelta = TimeDelta::seconds(60);
const MAX_USER_AGENT: usize = 200;

pub struct SignedIn {
    pub token: String,
    pub expires_in: i64,
}

/// Starts a session and returns the token that carries it.
pub async fn start(app: &State, account: &Account, user_agent: Option<&str>) -> Result<SignedIn> {
    let id = Id::new_v4();
    let expires_in = app.config.security.access_token_ttl;
    let token = app.tokens.sign_access(account, id, expires_in)?;
    let at = now();
    let session = Session {
        id,
        account_id: account.id,
        kind: SessionKind::Session,
        token_hash: sha256_hex(&token),
        name: None,
        user_agent: user_agent.map(|agent| truncate(agent, MAX_USER_AGENT).to_owned()),
        last_four: None,
        last_used_at: None,
        expires_at: Some(seconds_from_now(expires_in)),
        revoked_at: None,
        created_at: at,
        updated_at: at,
    };
    session.insert(&app.db).await?;
    Ok(SignedIn { token, expires_in })
}

const LIVE: &str = "revoked_at IS NULL AND (expires_at IS NULL OR expires_at > ?)";

pub async fn find_live(app: &State, id: Id) -> DbResult<Option<Session>> {
    Session::first(&app.db, &format!("WHERE id = ? AND {LIVE}"), vals![id, now()]).await
}

pub async fn find_live_by_token(app: &State, token: &str) -> DbResult<Option<Session>> {
    Session::first(&app.db, &format!("WHERE token_hash = ? AND {LIVE}"), vals![sha256_hex(token), now()]).await
}

/// Notes that a credential was used, without making the request wait.
pub fn touch(app: &App, session: &Session) {
    let at = now();
    if session.last_used_at.is_some_and(|last: Time| at - last < LAST_USED_REFRESH) {
        return;
    }
    let (app, id) = (app.clone(), session.id);
    tokio::spawn(async move {
        let change = vec![("last_used_at", at.to_val())];
        if let Err(error) = update(&app.db, Session::TABLE, change, "WHERE id = ?", vals![id]).await {
            crate::warn!("A session timestamp could not be refreshed.", {
                "sessionId": id.to_string(), "message": error.to_string(),
            });
        }
    });
}

pub async fn list(app: &State, account_id: Id, kind: SessionKind) -> DbResult<Vec<Session>> {
    let rest = format!("WHERE account_id = ? AND kind = ? AND {LIVE} ORDER BY created_at DESC");
    Session::find(&app.db, &rest, vals![account_id, kind, now()]).await
}

pub fn public(sessions: &[Session]) -> Vec<Value> {
    sessions.iter().map(Session::public).collect()
}

/// Ends one credential of the account. `id` comes from the client, so it may be anything.
pub async fn revoke(app: &State, account_id: Id, id: &str, kind: SessionKind) -> Result<()> {
    let missing = || AppError::not_found("That credential does not exist on this account.");
    let id = Id::parse_str(id).map_err(|_| missing())?;
    let session = Session::first(&app.db, "WHERE id = ? AND account_id = ? AND kind = ?", vals![id, account_id, kind])
        .await?
        .ok_or_else(missing)?;
    if session.revoked_at.is_none() {
        let change = vec![("revoked_at", now().to_val())];
        update(&app.db, Session::TABLE, change, "WHERE id = ?", vals![id]).await?;
        crate::info!("Credential revoked.", {
            "accountId": account_id.to_string(), "sessionId": id.to_string(), "kind": kind.label(),
        });
    }
    Ok(())
}

/// Ends every sign in session but `except`. With no `kind`, API tokens end too.
pub async fn revoke_all(app: &State, account_id: Id, kind: Option<SessionKind>, except: Option<Id>) -> DbResult<u64> {
    let mut rest = "WHERE account_id = ? AND revoked_at IS NULL".to_owned();
    let mut values = vals![account_id];
    if let Some(kind) = kind {
        rest.push_str(" AND kind = ?");
        values.push(kind.to_val());
    }
    if let Some(except) = except {
        rest.push_str(" AND id <> ?");
        values.push(except.to_val());
    }
    let count = update(&app.db, Session::TABLE, vec![("revoked_at", now().to_val())], &rest, values).await?;
    if count > 0 {
        crate::info!("Credentials revoked in bulk.", {
            "accountId": account_id.to_string(), "count": count, "kind": kind.map_or("ALL", SessionKind::label),
        });
    }
    Ok(count)
}
