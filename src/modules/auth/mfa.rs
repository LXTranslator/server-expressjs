//! The second factor: enrolment, codes from an app, and recovery codes.

use aws_lc_rs::rand;
use serde_json::{Value, json};

use crate::core::errors::{AppError, Result};
use crate::core::time::now;
use crate::core::totp;
use crate::infrastructure::db::{DbResult, Exec, Field, Id, Model, Val, count, update};
use crate::infrastructure::models::{Account, Mfa, RecoveryCode};
use crate::infrastructure::secret_box::sha256_hex;
use crate::state::State;
use crate::vals;

const RECOVERY_CODES: usize = 10;
const RECOVERY_GROUPS: usize = 5;
const RECOVERY_GROUP_SIZE: usize = 4;
/// No I, L, O, 0 or 1, which are easy to misread on paper.
const RECOVERY_ALPHABET: &[u8; 30] = b"ABCDEFGHJKMNPQRSTVWXYZ23456789";

async fn find(app: &State, account_id: Id) -> DbResult<Option<Mfa>> {
    Mfa::first(&app.db, "WHERE account_id = ?", vals![account_id]).await
}

async fn unused_codes(app: &State, account_id: Id) -> DbResult<i64> {
    let query = "FROM account_recovery_codes WHERE account_id = ? AND consumed_at IS NULL";
    count(&app.db, query, vals![account_id]).await
}

pub async fn describe(app: &State, account_id: Id) -> Result<Value> {
    let Some(record) = find(app, account_id).await? else {
        return Ok(json!({
            "enabled": false, "enrolled": false, "confirmed_at": null, "recovery_codes_remaining": 0,
        }));
    };
    Ok(json!({
        "enabled": record.confirmed_at.is_some(),
        "enrolled": true,
        "confirmed_at": record.confirmed_at.json(),
        "recovery_codes_remaining": unused_codes(app, account_id).await?,
    }))
}

pub async fn is_enabled(app: &State, account_id: Id) -> DbResult<bool> {
    Ok(find(app, account_id).await?.is_some_and(|record| record.confirmed_at.is_some()))
}

/// Creates a secret, or replaces one that was never confirmed.
pub async fn begin(app: &State, account: &Account) -> Result<Value> {
    let existing = find(app, account.id).await?;
    if existing.as_ref().is_some_and(|record| record.confirmed_at.is_some()) {
        return Err(AppError::conflict("This account already has a second factor. Remove it before adding another."));
    }
    let secret = totp::generate_secret();
    let sealed = app.secrets.encrypt(&secret);
    let at = now();
    match existing {
        None => {
            let record = Mfa {
                id: Id::new_v4(),
                account_id: account.id,
                secret: sealed,
                confirmed_at: None,
                last_used_counter: None,
                last_verified_at: None,
                created_at: at,
                updated_at: at,
            };
            record.insert(&app.db).await?;
        }
        Some(record) => {
            let changes =
                vec![("secret", sealed.to_val()), ("last_used_counter", Val::Null), ("last_verified_at", Val::Null)];
            update(&app.db, Mfa::TABLE, changes, "WHERE id = ?", vals![record.id]).await?;
        }
    }
    crate::info!("Second factor enrolment started.", { "accountId": account.id.to_string() });
    Ok(json!({
        "secret": secret,
        "otpauth_uri": totp::otpauth_uri(&app.config.mfa_issuer, &account.user_id, &secret),
    }))
}

/// Checks a code from the app and spends its time step, so the same code works once.
async fn verify_totp(app: &State, account_id: Id, code: &str) -> Result<bool> {
    let Some(record) = find(app, account_id).await? else { return Ok(false) };
    let secret = app.secrets.decrypt(&record.secret).map_err(AppError::internal)?;
    let secret = totp::base32_decode(&secret)
        .ok_or_else(|| AppError::internal("The stored second factor secret is not base32."))?;
    let at = now();
    let Some(counter) = totp::verify_code(&secret, code, at.timestamp()) else { return Ok(false) };
    let changes = vec![("last_used_counter", counter.to_val()), ("last_verified_at", at.to_val())];
    let rest = "WHERE account_id = ? AND (last_used_counter IS NULL OR last_used_counter < ?)";
    Ok(update(&app.db, Mfa::TABLE, changes, rest, vals![account_id, counter]).await? == 1)
}

fn recovery_hash(code: &str) -> String {
    let code: String = code.to_uppercase().chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
    sha256_hex(&code)
}

async fn verify_recovery(app: &State, account_id: Id, code: &str) -> Result<bool> {
    let change = vec![("consumed_at", now().to_val())];
    let rest = "WHERE account_id = ? AND code_hash = ? AND consumed_at IS NULL";
    let values = vals![account_id, recovery_hash(code)];
    if update(&app.db, RecoveryCode::TABLE, change, rest, values).await? != 1 {
        return Ok(false);
    }
    let remaining = unused_codes(app, account_id).await?;
    if remaining <= 2 {
        crate::warn!("Recovery codes nearly exhausted.", { "accountId": account_id.to_string(), "remaining": remaining });
    }
    Ok(true)
}

/// Accepts a code from the app or a recovery code. Six digits can only be the first.
pub async fn verify_any(app: &State, account_id: Id, code: &str) -> Result<bool> {
    match totp::normalize_code(code) {
        Some(code) => verify_totp(app, account_id, &code).await,
        None => verify_recovery(app, account_id, code).await,
    }
}

fn recovery_code() -> String {
    let letters = RECOVERY_ALPHABET.len();
    // Bytes past the last whole multiple are drawn again, so every letter is equally likely.
    let fair = 256 - 256 % letters;
    let letter = || loop {
        let mut byte = [0u8];
        rand::fill(&mut byte).expect("the system random source works");
        if usize::from(byte[0]) < fair {
            break RECOVERY_ALPHABET[usize::from(byte[0]) % letters] as char;
        }
    };
    let groups: Vec<String> =
        (0..RECOVERY_GROUPS).map(|_| (0..RECOVERY_GROUP_SIZE).map(|_| letter()).collect()).collect();
    groups.join("-")
}

/// Replaces every recovery code. The new ones are returned once and kept only as hashes.
pub async fn regenerate(app: &State, account_id: Id) -> DbResult<Vec<String>> {
    let codes: Vec<String> = (0..RECOVERY_CODES).map(|_| recovery_code()).collect();
    let at = now();
    let rows: Vec<RecoveryCode> = codes
        .iter()
        .map(|code| RecoveryCode {
            id: Id::new_v4(),
            account_id,
            code_hash: recovery_hash(code),
            consumed_at: None,
            created_at: at,
            updated_at: at,
        })
        .collect();
    let mut tx = app.db.begin().await?;
    (&mut tx).run("DELETE FROM account_recovery_codes WHERE account_id = ?", vals![account_id]).await?;
    RecoveryCode::insert_all(&rows, &mut tx).await?;
    tx.commit().await?;
    crate::info!("Recovery codes regenerated.", { "accountId": account_id.to_string(), "count": codes.len() });
    Ok(codes)
}

pub async fn confirm(app: &State, account_id: Id, code: &str) -> Result<Vec<String>> {
    let record = find(app, account_id)
        .await?
        .ok_or_else(|| AppError::bad_request("Start the second factor setup before confirming a code."))?;
    if record.confirmed_at.is_some() {
        return Err(AppError::conflict("This account already has a second factor."));
    }
    if !verify_totp(app, account_id, code).await? {
        crate::warn!("Second factor confirmation failed.", { "accountId": account_id.to_string() });
        return Err(AppError::unauthorized("That code is not correct."));
    }
    update(&app.db, Mfa::TABLE, vec![("confirmed_at", now().to_val())], "WHERE id = ?", vals![record.id]).await?;
    let codes = regenerate(app, account_id).await?;
    crate::info!("Second factor enabled.", { "accountId": account_id.to_string() });
    Ok(codes)
}

pub async fn disable(app: &State, account_id: Id) -> Result<()> {
    if find(app, account_id).await?.is_none() {
        return Err(AppError::bad_request("This account has no second factor to remove."));
    }
    let mut tx = app.db.begin().await?;
    for table in ["account_recovery_codes", "mfa_challenges", "account_mfa"] {
        (&mut tx).run(&format!("DELETE FROM {table} WHERE account_id = ?"), vals![account_id]).await?;
    }
    tx.commit().await?;
    crate::info!("Second factor removed.", { "accountId": account_id.to_string() });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_codes_have_five_readable_groups_and_one_hash() {
        let code = recovery_code();
        assert_eq!(code.split('-').map(str::len).collect::<Vec<_>>(), [4; 5]);
        assert!(code.bytes().all(|b| b == b'-' || RECOVERY_ALPHABET.contains(&b)));
        assert_ne!(code, recovery_code());
        assert_eq!(recovery_hash(&code), recovery_hash(&code.to_lowercase().replace('-', " ")));
    }
}
