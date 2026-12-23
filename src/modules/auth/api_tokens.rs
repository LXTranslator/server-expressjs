//! Long lived credentials for scripts. The token is shown once and only its hash is kept.

use chrono::TimeDelta;

use crate::core::errors::{AppError, Result};
use crate::core::text::tail;
use crate::core::time::now;
use crate::infrastructure::db::{Id, Model, count};
use crate::infrastructure::models::{Session, SessionKind};
use crate::infrastructure::secret_box::{random_token, sha256_hex};
use crate::state::State;
use crate::vals;

const PREFIX: &str = "lxt_";
const MAX_PER_ACCOUNT: i64 = 20;
pub const MAX_EXPIRY_DAYS: i64 = 365;

pub fn is_api_token(token: &str) -> bool {
    token.starts_with(PREFIX)
}

pub async fn create(
    app: &State,
    account_id: Id,
    name: String,
    expires_in_days: Option<i64>,
) -> Result<(String, Session)> {
    let existing = count(
        &app.db,
        "FROM account_sessions WHERE account_id = ? AND kind = ? AND revoked_at IS NULL",
        vals![account_id, SessionKind::Api],
    )
    .await?;
    if existing >= MAX_PER_ACCOUNT {
        return Err(AppError::bad_request(format!(
            "An account may hold {MAX_PER_ACCOUNT} API tokens. Revoke one before creating another."
        )));
    }
    let token = format!("{PREFIX}{}", random_token::<32>());
    let at = now();
    let record = Session {
        id: Id::new_v4(),
        account_id,
        kind: SessionKind::Api,
        token_hash: sha256_hex(&token),
        name: Some(name),
        user_agent: None,
        last_four: Some(tail(&token, 4)),
        last_used_at: None,
        expires_at: expires_in_days.map(|days| at + TimeDelta::days(days)),
        revoked_at: None,
        created_at: at,
        updated_at: at,
    };
    record.insert(&app.db).await?;
    crate::info!("API token created.", {
        "accountId": account_id.to_string(), "tokenId": record.id.to_string(), "expiresInDays": expires_in_days,
    });
    Ok((token, record))
}
