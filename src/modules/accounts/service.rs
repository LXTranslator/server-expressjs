//! Reads and changes accounts, whether they belong to a person or an organization.

use crate::core::errors::{AppError, Result};
use crate::core::time::now;
use crate::infrastructure::db::{DbResult, Exec, Field, Id, Model, Val, is_duplicate, update};
use crate::infrastructure::models::{Account, SessionKind, TokenPurpose};
use crate::modules::auth::tokens::{ActionToken, consume_action, issue_action, revoke_actions};
use crate::modules::auth::{password, sessions};
use crate::state::State;
use crate::vals;

pub async fn find_first(exec: impl Exec, condition: &str, values: Vec<Val>) -> DbResult<Option<Account>> {
    Account::first(exec, &format!("WHERE {condition}"), values).await
}

pub async fn find_by_id(exec: impl Exec, id: Id) -> DbResult<Option<Account>> {
    find_first(exec, "id = ?", vals![id]).await
}

/// Stores a new account once its names are known to be free. `hash` is awaited only then.
pub async fn create(app: &State, account: &mut Account, hash: impl Future<Output = Result<String>>) -> Result<()> {
    let taken = |field: &str| AppError::conflict(format!("That {field} is already registered."));
    let names = vals![account.user_id, account.email];
    if let Some(existing) = find_first(&app.db, "user_id = ? OR email = ?", names).await? {
        let same_id = existing.user_id == account.user_id;
        return Err(taken(if same_id { "user id" } else { "email address" }));
    }
    account.password_hash = hash.await?;
    account.insert(&app.db).await.map_err(|error| {
        // Somebody else took the name while the password was being hashed.
        if is_duplicate(&error) { taken("user id or email address") } else { error.into() }
    })
}

pub async fn update_account(app: &State, id: Id, changes: Vec<(&str, Val)>) -> DbResult<()> {
    update(&app.db, Account::TABLE, changes, "WHERE id = ?", vals![id]).await.map(drop)
}

/// What setting a new password changes, which includes lifting a lock.
pub fn reset_password_changes(hash: &str) -> Vec<(&'static str, Val)> {
    vec![
        ("password_hash", hash.into()),
        ("credentials_changed_at", now().to_val()),
        ("failed_login_attempts", 0i64.to_val()),
        ("locked_until", Val::Null),
    ]
}

/// Proof, good for ten minutes and one change, that the password was entered again.
pub async fn issue_settings_token(app: &State, account: &Account, password: &str) -> Result<ActionToken> {
    if !password::verify(password, &account.password_hash).await? {
        crate::warn!("Settings token denied: wrong password.", { "accountId": account.id.to_string() });
        return Err(AppError::unauthorized("That password is not correct."));
    }
    issue_action(app, account.id, TokenPurpose::SettingsUpdate).await
}

pub async fn redeem_settings_token(app: &State, account_id: Id, token: &str) -> Result<()> {
    if consume_action(app, token, TokenPurpose::SettingsUpdate).await? != account_id {
        return Err(AppError::unauthorized("That confirmation token does not belong to this session."));
    }
    Ok(())
}

/// Refuses a value another account already has. `column` is one of our own names.
pub async fn ensure_free(app: &State, column: &str, value: &str, own_id: Id, message: &str) -> Result<()> {
    let condition = format!("{column} = ? AND id <> ?");
    if find_first(&app.db, &condition, vals![value, own_id]).await?.is_some() {
        return Err(AppError::conflict(message));
    }
    Ok(())
}

pub async fn change_user_id(app: &State, account: &mut Account, token: &str, user_id: String) -> Result<()> {
    redeem_settings_token(app, account.id, token).await?;
    ensure_free(app, "user_id", &user_id, account.id, "That user id is already taken.").await?;
    update_account(app, account.id, vec![("user_id", user_id.to_val())]).await?;
    account.user_id = user_id;
    crate::info!("User id changed.", { "accountId": account.id.to_string() });
    Ok(())
}

pub async fn change_email(app: &State, account: &mut Account, token: &str, email: String) -> Result<()> {
    redeem_settings_token(app, account.id, token).await?;
    ensure_free(app, "email", &email, account.id, "That email address is already registered.").await?;
    let changes = vec![("email", email.to_val()), ("credentials_changed_at", now().to_val())];
    update_account(app, account.id, changes).await?;
    account.email = email;
    crate::info!("Email address changed.", { "accountId": account.id.to_string() });
    Ok(())
}

/// Sets a new password and signs every other session out. Returns how many there were.
pub async fn change_password(app: &State, account_id: Id, token: &str, password: &str, keep: Id) -> Result<u64> {
    redeem_settings_token(app, account_id, token).await?;
    let hash = password::hash(password, app.config.security.bcrypt_rounds).await?;
    update_account(app, account_id, reset_password_changes(&hash)).await?;
    revoke_actions(app, account_id, None).await?;
    let revoked = sessions::revoke_all(app, account_id, Some(SessionKind::Session), Some(keep)).await?;
    crate::info!("Password changed from settings.", { "accountId": account_id.to_string(), "revoked": revoked });
    Ok(revoked)
}

/// The parts of a profile a request may change. What is `None` stays as it was.
#[derive(Default)]
pub struct Profile {
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub website_url: Option<String>,
    pub email: Option<String>,
}

pub async fn change_profile(app: &State, account: &mut Account, profile: Profile) -> DbResult<()> {
    let mut changes = Vec::new();
    if let Some(name) = profile.display_name {
        changes.push(("display_name", name.to_val()));
        account.display_name = Some(name);
    }
    if let Some(description) = profile.description {
        changes.push(("description", description.to_val()));
        account.description = Some(description);
    }
    if let Some(url) = profile.website_url {
        changes.push(("website_url", url.to_val()));
        account.website_url = Some(url);
    }
    if let Some(email) = profile.email {
        changes.push(("email", email.to_val()));
        account.email = email;
    }
    if changes.is_empty() {
        return Ok(());
    }
    update_account(app, account.id, changes).await
}
