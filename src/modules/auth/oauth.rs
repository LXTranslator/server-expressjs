//! Sign in and account linking through GitHub, GitLab or the development mock.

use serde_json::{Value, json};
use url::form_urlencoded;

use super::rules::NOT_VALID;
use super::service::{SignIn, complete};
use crate::config::Config;
use crate::core::errors::{AppError, Result};
use crate::core::time::{now, seconds_from_now};
use crate::infrastructure::db::{DbResult, Exec, Field, Id, Model, is_duplicate, update};
use crate::infrastructure::models::{Identity, OauthState};
use crate::infrastructure::oauth::{Exchange, Profile, Provider};
use crate::infrastructure::secret_box::{random_token, sha256_base64url, sha256_hex};
use crate::modules::accounts::service::find_by_id;
use crate::state::State;
use crate::vals;

const LOGIN: &str = "LOGIN";
const LINK: &str = "LINK";

fn unavailable() -> AppError {
    AppError::not_found("That sign in provider is not available.")
}

fn redirect_uri(config: &Config) -> String {
    format!("{}/oauth-callback", config.client_url.trim_end_matches('/'))
}

pub fn list_enabled(config: &Config) -> Vec<Value> {
    Provider::all(config)
        .iter()
        .filter(|provider| provider.credentials(config).is_some())
        .map(|provider| json!({ "name": provider.name(), "label": provider.label() }))
        .collect()
}

/// Prepares a visit to the provider. With `link_to`, the result is linked to that account.
pub async fn start(app: &State, provider: &str, link_to: Option<Id>) -> Result<Value> {
    let provider = Provider::find(&app.config, provider).ok_or_else(unavailable)?;
    let (client_id, _) = provider.credentials(&app.config).ok_or_else(unavailable)?;
    let state = random_token::<32>();
    let verifier = random_token::<32>();
    let expires_in = app.config.security.short_lived_token_ttl;
    let mode = if link_to.is_some() { LINK } else { LOGIN };
    let at = now();
    let record = OauthState {
        id: Id::new_v4(),
        provider: provider.name().to_owned(),
        mode: mode.to_owned(),
        state_hash: sha256_hex(&state),
        code_verifier: Some(app.secrets.encrypt(&verifier)),
        account_id: link_to,
        expires_at: seconds_from_now(expires_in),
        consumed_at: None,
        created_at: at,
        updated_at: at,
    };
    record.insert(&app.db).await?;
    let query = form_urlencoded::Serializer::new(String::new())
        .append_pair("client_id", client_id)
        .append_pair("redirect_uri", &redirect_uri(&app.config))
        .append_pair("response_type", "code")
        .append_pair("scope", provider.scope())
        .append_pair("state", &state)
        .append_pair("code_challenge", &sha256_base64url(&verifier))
        .append_pair("code_challenge_method", "S256")
        .finish();
    crate::info!("Provider sign in started.", { "provider": provider.name(), "mode": mode });
    Ok(json!({ "authorize_url": format!("{}?{query}", provider.authorize_url()), "expires_in": expires_in }))
}

/// Spends a state, so one visit to the provider can be completed once.
async fn consume_state(app: &State, state: &str, link_to: Option<Id>) -> Result<OauthState> {
    let invalid = || AppError::unauthorized(NOT_VALID);
    let mode = if link_to.is_some() { LINK } else { LOGIN };
    let hash = sha256_hex(state);
    let at = now();
    let spent = update(
        &app.db,
        OauthState::TABLE,
        vec![("consumed_at", at.to_val())],
        "WHERE state_hash = ? AND mode = ? AND consumed_at IS NULL AND expires_at > ?",
        vals![hash, mode, at],
    )
    .await?;
    if spent != 1 {
        return Err(invalid());
    }
    let record = OauthState::first(&app.db, "WHERE state_hash = ?", vals![hash]).await?.ok_or_else(invalid)?;
    if record.account_id != link_to {
        crate::warn!("Provider link refused: state belongs to another account.", { "provider": record.provider });
        return Err(AppError::unauthorized("That sign in attempt does not belong to this session."));
    }
    Ok(record)
}

async fn read_profile(app: &State, record: &OauthState, code: &str) -> Result<Profile> {
    let provider = Provider::find(&app.config, &record.provider).ok_or_else(unavailable)?;
    let (client_id, client_secret) = provider.credentials(&app.config).ok_or_else(unavailable)?;
    let verifier = match &record.code_verifier {
        Some(sealed) => Some(app.secrets.decrypt(sealed).map_err(AppError::internal)?),
        None => None,
    };
    let exchange = Exchange {
        code,
        redirect_uri: &redirect_uri(&app.config),
        client_id,
        client_secret,
        code_verifier: verifier.as_deref(),
    };
    let access_token = provider.exchange_code(&app.http, exchange).await?;
    provider.read_profile(&app.http, &access_token).await
}

pub async fn complete_link(app: &State, account_id: Id, state: &str, code: &str) -> Result<Identity> {
    let record = consume_state(app, state, Some(account_id)).await?;
    let profile = read_profile(app, &record, code).await?;
    let at = now();
    let identity = Identity {
        id: Id::new_v4(),
        account_id,
        provider: record.provider,
        provider_user_id: profile.id,
        provider_username: profile.username,
        provider_email: profile.email,
        linked_at: at,
        last_login_at: None,
        created_at: at,
        updated_at: at,
    };
    identity.insert(&app.db).await.map_err(|error| {
        if is_duplicate(&error) {
            AppError::conflict("That account is already linked, here or elsewhere.")
        } else {
            error.into()
        }
    })?;
    crate::info!("Provider account linked.", { "accountId": account_id.to_string(), "provider": identity.provider });
    Ok(identity)
}

pub async fn complete_login(app: &State, state: &str, code: &str, user_agent: Option<&str>) -> Result<SignIn> {
    let record = consume_state(app, state, None).await?;
    let profile = read_profile(app, &record, code).await?;
    let rest = "WHERE provider = ? AND provider_user_id = ?";
    let Some(identity) = Identity::first(&app.db, rest, vals![record.provider, profile.id]).await? else {
        crate::warn!("Provider sign in refused: identity is not linked.", { "provider": record.provider });
        return Err(AppError::unauthorized(
            "That account is not linked yet. Sign in with your password, then link it from your settings.",
        ));
    };
    let account = find_by_id(&app.db, identity.account_id).await?.ok_or_else(|| AppError::unauthorized(NOT_VALID))?;
    let changes = vec![
        ("last_login_at", now().to_val()),
        ("provider_username", profile.username.to_val()),
        ("provider_email", profile.email.to_val()),
    ];
    update(&app.db, Identity::TABLE, changes, "WHERE id = ?", vals![identity.id]).await?;
    complete(app, account, user_agent).await
}

pub async fn list(app: &State, account_id: Id) -> DbResult<Vec<Value>> {
    let rows = Identity::find(&app.db, "WHERE account_id = ? ORDER BY linked_at", vals![account_id]).await?;
    Ok(rows.iter().map(Identity::public).collect())
}

pub async fn unlink(app: &State, account_id: Id, provider: &str) -> Result<()> {
    let provider = Provider::find(&app.config, provider).ok_or_else(unavailable)?.name();
    let sql = "DELETE FROM account_identities WHERE account_id = ? AND provider = ?";
    if (&app.db).run(sql, vals![account_id, provider]).await? == 0 {
        return Err(AppError::not_found("No linked account was found for that provider."));
    }
    crate::info!("Provider account unlinked.", { "accountId": account_id.to_string(), "provider": provider });
    Ok(())
}

pub async fn purge_expired(app: &State) -> DbResult<u64> {
    (&app.db).run("DELETE FROM oauth_states WHERE expires_at < ?", vals![now()]).await
}
