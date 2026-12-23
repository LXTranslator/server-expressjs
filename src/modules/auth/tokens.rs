//! Signed tokens: the session a client carries, and the short lived ones behind a link.

use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, encode};
use serde::{Deserialize, Serialize};

use crate::config::Security;
use crate::core::errors::{AppError, Result};
use crate::core::time::{Time, now, seconds_from_now};
use crate::infrastructure::db::{DbResult, Exec, Field, Id, Model, update};
use crate::infrastructure::models::{Account, AuthToken, TokenPurpose};
use crate::infrastructure::secret_box::sha256_hex;
use crate::state::State;
use crate::vals;

const ACCESS: &str = "access";

pub struct TokenKeys {
    signing: EncodingKey,
    verifying: DecodingKey,
    validation: Validation,
    issuer: String,
    audience: String,
}

#[derive(Serialize)]
struct Signed<'a, T> {
    #[serde(flatten)]
    claims: T,
    sub: Id,
    iat: i64,
    exp: i64,
    aud: &'a str,
    iss: &'a str,
    jti: Id,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AccessClaims<'a> {
    user_id: &'a str,
    #[serde(rename = "type")]
    kind: &'static str,
    token_type: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ActionClaims {
    purpose: &'static str,
    token_type: &'static str,
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Claims {
    pub sub: Id,
    pub jti: Id,
    token_type: Option<String>,
    purpose: Option<String>,
}

impl TokenKeys {
    pub fn new(security: &Security) -> Result<Self, String> {
        let mut validation = Validation::new(Algorithm::HS256);
        validation.leeway = 0;
        validation.set_issuer(&[&security.jwt_issuer]);
        validation.set_audience(&[&security.jwt_audience]);
        validation.set_required_spec_claims(&["exp", "iss", "aud"]);
        let secret = security.jwt_secret.as_bytes();
        let refused = |error| format!("JWT_SECRET is not usable: {error}");
        Ok(Self {
            signing: EncodingKey::from_secret(secret).map_err(refused)?,
            verifying: DecodingKey::from_secret(secret).map_err(refused)?,
            validation,
            issuer: security.jwt_issuer.clone(),
            audience: security.jwt_audience.clone(),
        })
    }

    fn sign(&self, sub: Id, jti: Id, ttl: i64, claims: impl Serialize) -> Result<String> {
        let iat = now().timestamp();
        let signed = Signed { claims, sub, iat, exp: iat + ttl, aud: &self.audience, iss: &self.issuer, jti };
        encode(&Header::new(Algorithm::HS256), &signed, &self.signing)
            .map_err(|error| AppError::internal(format!("A token could not be signed: {error}")))
    }

    fn verify(&self, token: &str) -> Option<Claims> {
        decode(token, &self.verifying, &self.validation).ok().map(|data| data.claims)
    }

    pub fn sign_access(&self, account: &Account, session_id: Id, ttl: i64) -> Result<String> {
        let claims = AccessClaims { user_id: &account.user_id, kind: account.kind.label(), token_type: ACCESS };
        self.sign(account.id, session_id, ttl, claims)
    }

    pub fn verify_access(&self, token: &str) -> Result<Claims> {
        let claims =
            self.verify(token).ok_or_else(|| AppError::unauthorized("The session token is invalid or has expired."))?;
        if claims.token_type.as_deref() != Some(ACCESS) {
            return Err(AppError::unauthorized("This token cannot be used to authenticate a session."));
        }
        Ok(claims)
    }
}

pub struct ActionToken {
    pub token: String,
    pub expires_in: i64,
}

/// Signs a token that allows one action once.
pub async fn issue_action(app: &State, account_id: Id, purpose: TokenPurpose) -> Result<ActionToken> {
    let expires_in = app.config.security.short_lived_token_ttl;
    let id = Id::new_v4();
    let claims = ActionClaims { purpose: purpose.label(), token_type: purpose.label() };
    let token = app.tokens.sign(account_id, id, expires_in, claims)?;
    let at = now();
    let record = AuthToken {
        id,
        account_id,
        purpose,
        token_hash: sha256_hex(&token),
        payload: None,
        expires_at: seconds_from_now(expires_in),
        consumed_at: None,
        created_at: at,
        updated_at: at,
    };
    record.insert(&app.db).await?;
    Ok(ActionToken { token, expires_in })
}

/// Spends a token and returns the account it belongs to. A second use finds it spent.
pub async fn consume_action(app: &State, token: &str, purpose: TokenPurpose) -> Result<Id> {
    let invalid = || AppError::unauthorized("The link is invalid or has expired.");
    let claims = app.tokens.verify(token).ok_or_else(invalid)?;
    if claims.purpose.as_deref() != Some(purpose.label()) {
        return Err(AppError::unauthorized("This link cannot be used for that action."));
    }
    let at: Time = now();
    let spent = update(
        &app.db,
        AuthToken::TABLE,
        vec![("consumed_at", at.to_val())],
        "WHERE id = ? AND account_id = ? AND purpose = ? AND token_hash = ? AND consumed_at IS NULL AND expires_at > ?",
        vals![claims.jti, claims.sub, purpose, sha256_hex(token), at],
    )
    .await?;
    if spent != 1 {
        return Err(AppError::unauthorized("The link has already been used or has expired."));
    }
    Ok(claims.sub)
}

/// Spends every open token of an account, or only those for one purpose.
pub async fn revoke_actions(app: &State, account_id: Id, purpose: Option<TokenPurpose>) -> DbResult<u64> {
    let mut values = vals![account_id];
    let mut filter = "";
    if let Some(purpose) = purpose {
        filter = "AND purpose = ?";
        values.push(purpose.to_val());
    }
    let rest = format!("WHERE account_id = ? AND consumed_at IS NULL {filter}");
    update(&app.db, AuthToken::TABLE, vec![("consumed_at", now().to_val())], &rest, values).await
}

pub async fn purge_expired(app: &State) -> DbResult<u64> {
    (&app.db).run("DELETE FROM auth_tokens WHERE expires_at < ?", vals![now()]).await
}
