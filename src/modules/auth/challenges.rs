//! The step between a correct password and a correct second factor.

use crate::core::errors::{AppError, Result};
use crate::core::time::{now, seconds_from_now};
use crate::infrastructure::db::{DbResult, Exec, Field, Id, Model, update};
use crate::infrastructure::models::MfaChallenge;
use crate::infrastructure::secret_box::{random_token, sha256_hex};
use crate::modules::auth::rules::NOT_VALID;
use crate::state::State;
use crate::vals;

const MAX_ATTEMPTS: i64 = 5;

pub struct Issued {
    pub token: String,
    pub expires_in: i64,
}

pub async fn issue(app: &State, account_id: Id) -> DbResult<Issued> {
    let token = random_token::<32>();
    let expires_in = app.config.security.short_lived_token_ttl;
    let at = now();
    let challenge = MfaChallenge {
        id: Id::new_v4(),
        account_id,
        token_hash: sha256_hex(&token),
        attempts: 0,
        expires_at: seconds_from_now(expires_in),
        consumed_at: None,
        created_at: at,
        updated_at: at,
    };
    challenge.insert(&app.db).await?;
    Ok(Issued { token, expires_in })
}

pub async fn load(app: &State, token: &str) -> Result<MfaChallenge> {
    MfaChallenge::first(
        &app.db,
        "WHERE token_hash = ? AND consumed_at IS NULL AND expires_at > ? AND attempts < ?",
        vals![sha256_hex(token), now(), MAX_ATTEMPTS],
    )
    .await?
    .ok_or_else(|| AppError::unauthorized(NOT_VALID))
}

/// Spends the challenge. False when another request already has.
pub async fn consume(app: &State, id: Id) -> DbResult<bool> {
    let change = vec![("consumed_at", now().to_val())];
    let spent = update(&app.db, MfaChallenge::TABLE, change, "WHERE id = ? AND consumed_at IS NULL", vals![id]).await?;
    Ok(spent == 1)
}

pub async fn count_attempt(app: &State, id: Id) -> DbResult<()> {
    let sql = "UPDATE mfa_challenges SET attempts = attempts + 1, updated_at = ? WHERE id = ?";
    (&app.db).run(sql, vals![now(), id]).await.map(drop)
}

pub async fn revoke(app: &State, account_id: Id) -> DbResult<()> {
    let change = vec![("consumed_at", now().to_val())];
    let rest = "WHERE account_id = ? AND consumed_at IS NULL";
    update(&app.db, MfaChallenge::TABLE, change, rest, vals![account_id]).await.map(drop)
}

pub async fn purge_expired(app: &State) -> DbResult<u64> {
    (&app.db).run("DELETE FROM mfa_challenges WHERE expires_at < ?", vals![now()]).await
}
