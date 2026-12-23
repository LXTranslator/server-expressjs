//! Registration, sign in and password reset.

use chrono::TimeDelta;
use serde_json::{Value, json};

use super::challenges::Issued;
use super::rules::NOT_VALID;
use super::sessions::SignedIn;
use super::tokens::{consume_action, issue_action, revoke_actions};
use super::{challenges, mfa, password, sessions};
use crate::core::errors::{AppError, Result};
use crate::core::reserved::is_reserved;
use crate::core::time::now;
use crate::infrastructure::db::{DbResult, Field, Id, Val};
use crate::infrastructure::models::{Account, AccountType, TokenPurpose};
use crate::modules::accounts::service::{create, find_by_id, find_first, reset_password_changes, update_account};
use crate::state::State;
use crate::vals;

/// Where a sign in attempt ends.
pub enum SignIn {
    Done(Box<Account>, SignedIn),
    NeedsSecondFactor(Issued),
}

pub async fn availability(app: &State, user_id: Option<String>, email: Option<String>) -> Result<Value> {
    let mut result = json!({});
    if let Some(user_id) = user_id {
        let free = !is_reserved(&user_id) && find_first(&app.db, "user_id = ?", vals![user_id]).await?.is_none();
        result["user_id_available"] = free.into();
    }
    if let Some(email) = email {
        result["email_available"] = find_first(&app.db, "email = ?", vals![email]).await?.is_none().into();
    }
    Ok(result)
}

pub async fn register(
    app: &State,
    user_id: String,
    email: String,
    password: &str,
    user_agent: Option<&str>,
) -> Result<(Account, SignedIn)> {
    let hash = password::hash(password, app.config.security.bcrypt_rounds);
    let mut account = Account::new(AccountType::User, user_id, email, String::new());
    account.display_name = Some(account.user_id.clone());
    create(app, &mut account, hash).await?;
    crate::info!("Account registered.", { "accountId": account.id.to_string(), "userId": account.user_id });
    let session = sessions::start(app, &account, user_agent).await?;
    Ok((account, session))
}

fn refuse_locked(account: &Account) -> Result<()> {
    if account.is_locked() {
        return Err(AppError::unauthorized(
            "This account is temporarily locked after too many failed attempts. Try again later.",
        ));
    }
    Ok(())
}

/// Counts a failure, and locks the account at the limit. Returns whether it is now locked.
async fn count_failure(app: &State, account: &Account) -> DbResult<bool> {
    let security = &app.config.security;
    let attempts = account.failed_login_attempts + 1;
    let locks = attempts >= security.max_failed_logins;
    let changes = if locks {
        let until = now() + TimeDelta::minutes(security.lockout_minutes);
        crate::warn!("Account locked after repeated failures.", { "accountId": account.id.to_string() });
        vec![("failed_login_attempts", 0i64.to_val()), ("locked_until", until.to_val())]
    } else {
        vec![("failed_login_attempts", attempts.to_val())]
    };
    update_account(app, account.id, changes).await?;
    crate::warn!("Failed login attempt.", { "accountId": account.id.to_string(), "attempts": attempts });
    Ok(locks)
}

async fn clear_failures(app: &State, account: &Account) -> DbResult<()> {
    if account.failed_login_attempts != 0 || account.locked_until.is_some() {
        let changes = vec![("failed_login_attempts", 0i64.to_val()), ("locked_until", Val::Null)];
        update_account(app, account.id, changes).await?;
    }
    Ok(())
}

/// Signs in an account whose first factor was accepted, or asks for the second one.
pub async fn complete(app: &State, account: Account, user_agent: Option<&str>) -> Result<SignIn> {
    refuse_locked(&account)?;
    if mfa::is_enabled(app, account.id).await? {
        crate::info!("Second factor required.", { "accountId": account.id.to_string() });
        return Ok(SignIn::NeedsSecondFactor(challenges::issue(app, account.id).await?));
    }
    clear_failures(app, &account).await?;
    crate::info!("Login succeeded.", { "accountId": account.id.to_string() });
    let session = sessions::start(app, &account, user_agent).await?;
    Ok(SignIn::Done(Box::new(account), session))
}

pub async fn login(app: &State, identifier: &str, password: &str, user_agent: Option<&str>) -> Result<SignIn> {
    let identifier = identifier.to_lowercase();
    let wrong = || AppError::unauthorized("The credentials you entered are not correct.");
    let Some(account) = find_first(&app.db, "user_id = ? OR email = ?", vals![identifier, identifier]).await? else {
        // Takes as long as a real check, so timing does not tell which accounts exist.
        password::verify(password, &app.decoy_hash).await?;
        return Err(wrong());
    };
    refuse_locked(&account)?;
    if !password::verify(password, &account.password_hash).await? {
        count_failure(app, &account).await?;
        return Err(wrong());
    }
    complete(app, account, user_agent).await
}

pub async fn complete_challenge(
    app: &State,
    token: &str,
    code: &str,
    user_agent: Option<&str>,
) -> Result<(Account, SignedIn)> {
    let invalid = || AppError::unauthorized(NOT_VALID);
    let challenge = challenges::load(app, token).await?;
    let account = find_by_id(&app.db, challenge.account_id).await?.ok_or_else(invalid)?;
    refuse_locked(&account)?;
    if !mfa::verify_any(app, account.id, code).await? {
        challenges::count_attempt(app, challenge.id).await?;
        if count_failure(app, &account).await? {
            challenges::revoke(app, account.id).await?;
        }
        crate::warn!("Second factor rejected.", { "accountId": account.id.to_string() });
        return Err(AppError::unauthorized("That code is not correct."));
    }
    if !challenges::consume(app, challenge.id).await? {
        return Err(invalid());
    }
    clear_failures(app, &account).await?;
    crate::info!("Second factor accepted.", { "accountId": account.id.to_string() });
    let session = sessions::start(app, &account, user_agent).await?;
    Ok((account, session))
}

/// Emails a reset link. Returns the token in development only, where no email leaves.
pub async fn request_reset(app: &State, email: &str) -> Result<Option<String>> {
    let Some(account) = find_first(&app.db, "email = ?", vals![email]).await? else {
        crate::info!("Password reset requested for an unknown address.");
        return Ok(None);
    };
    revoke_actions(app, account.id, Some(TokenPurpose::PasswordReset)).await?;
    let issued = issue_action(app, account.id, TokenPurpose::PasswordReset).await?;
    app.mailer
        .send_password_reset(&app.config.client_url, &account.email, &account.user_id, &issued.token, issued.expires_in)
        .await
        .map_err(|error| AppError::internal(format!("The reset email could not be sent: {error}")))?;
    crate::info!("Password reset email dispatched.", { "accountId": account.id.to_string() });
    Ok((!app.config.is_production).then_some(issued.token))
}

pub async fn reset(app: &State, token: &str, password: &str) -> Result<()> {
    let account_id: Id = consume_action(app, token, TokenPurpose::PasswordReset).await?;
    let hash = password::hash(password, app.config.security.bcrypt_rounds).await?;
    update_account(app, account_id, reset_password_changes(&hash)).await?;
    revoke_actions(app, account_id, None).await?;
    sessions::revoke_all(app, account_id, None, None).await?;
    crate::info!("Password reset completed.", { "accountId": account_id.to_string() });
    Ok(())
}
