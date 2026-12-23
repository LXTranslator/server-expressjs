//! Adds, changes and orders the AI credentials of an account.

use serde_json::Value;

use super::credentials::IN_ORDER;
use crate::core::errors::{AppError, Result};
use crate::core::text::tail;
use crate::core::time::now;
use crate::infrastructure::ai::{Offer, Provider};
use crate::infrastructure::db::{Field, Id, Model, Val, count, update};
use crate::infrastructure::models::ApiKey;
use crate::state::State;
use crate::vals;

const MAX_KEYS_PER_ACCOUNT: i64 = 20;

/// Every field is optional here. Adding a key has checked the ones it needs.
#[derive(Default)]
pub struct Input {
    pub provider: Option<String>,
    pub chat_model: Option<String>,
    /// `Some(None)` removes the model.
    pub embedding_model: Option<Option<String>>,
    pub api_key: Option<String>,
    pub label: Option<String>,
    pub priority_order: Option<i64>,
    pub is_active: Option<bool>,
}

fn missing() -> AppError {
    AppError::not_found("That API key does not exist on this account.")
}

/// Checks a provider and a model, and gives the provider's default when no model is named.
pub fn provider_and_model(provider: &str, model: Option<&str>) -> Result<(&'static Offer, String)> {
    let offer = Provider::find(provider)
        .ok_or_else(|| AppError::bad_request(format!("The AI provider \"{provider}\" is not supported.")))?
        .offer();
    let model = model.unwrap_or(offer.default_model());
    if !offer.models.contains(&model) {
        return Err(AppError::bad_request(format!("The model \"{model}\" is not offered by {}.", offer.label)));
    }
    Ok((offer, model.to_owned()))
}

fn embedding_model(offer: &Offer, model: Option<String>) -> Result<Option<String>> {
    let Some(model) = model.filter(|model| !model.is_empty()) else { return Ok(None) };
    if offer.embedding_models.is_empty() {
        return Err(AppError::bad_request(format!(
            "{} does not serve embeddings. Leave the embedding model empty, or add a credential on a platform that does.",
            offer.label
        )));
    }
    if !offer.embedding_models.contains(&model.as_str()) {
        return Err(AppError::bad_request(format!(
            "The embedding model \"{model}\" is not offered by {}.",
            offer.label
        )));
    }
    Ok(Some(model))
}

async fn all(app: &State, account: Id) -> Result<Vec<ApiKey>> {
    Ok(ApiKey::find(&app.db, &format!("WHERE account_id = ? {IN_ORDER}"), vals![account]).await?)
}

pub async fn list(app: &State, account: Id) -> Result<Vec<Value>> {
    Ok(all(app, account).await?.iter().map(ApiKey::public).collect())
}

pub async fn add(app: &State, account: Id, provider: String, api_key: &str, input: Input) -> Result<Value> {
    let held = count(&app.db, "FROM account_api_keys WHERE account_id = ?", vals![account]).await?;
    if held >= MAX_KEYS_PER_ACCOUNT {
        return Err(AppError::bad_request(format!(
            "An account may hold {MAX_KEYS_PER_ACCOUNT} AI credentials. Remove one before adding another."
        )));
    }
    let (offer, chat_model) = provider_and_model(&provider, input.chat_model.as_deref())?;
    let at = now();
    let key = ApiKey {
        id: Id::new_v4(),
        account_id: account,
        embedding_model: embedding_model(offer, input.embedding_model.flatten())?,
        provider,
        chat_model,
        api_key: app.secrets.encrypt(api_key),
        label: input.label,
        last_four: Some(tail(api_key, 4)),
        priority_order: input.priority_order.unwrap_or(held + 1),
        is_active: input.is_active.unwrap_or(true),
        last_used_at: None,
        last_error_at: None,
        last_error_reason: None,
        created_at: at,
        updated_at: at,
    };
    key.insert(&app.db).await?;
    crate::info!("Account API key added.", { "account_id": account, "key_id": key.id });
    Ok(key.public())
}

pub async fn change(app: &State, account: Id, id: &str, input: Input) -> Result<Value> {
    const ONE: &str = "WHERE id = ? AND account_id = ?";
    let id = Id::parse_str(id).map_err(|_| missing())?;
    let mut key = ApiKey::first(&app.db, ONE, vals![id, account]).await?.ok_or_else(missing)?;

    let moved = input.provider.as_ref().is_some_and(|provider| *provider != key.provider);
    if input.provider.is_some() || input.chat_model.is_some() {
        let provider = input.provider.unwrap_or_else(|| key.provider.clone());
        let model = input.chat_model.or_else(|| (!moved).then(|| key.chat_model.clone()));
        key.chat_model = provider_and_model(&provider, model.as_deref())?.1;
        key.provider = provider;
    }
    if input.embedding_model.is_some() || moved {
        let (offer, _) = provider_and_model(&key.provider, Some(&key.chat_model))?;
        key.embedding_model = match input.embedding_model {
            Some(model) => embedding_model(offer, model)?,
            // The new platform may not offer the model the old one had.
            None => key.embedding_model.filter(|model| offer.embedding_models.contains(&model.as_str())),
        };
    }
    key.label = input.label.or(key.label);
    key.priority_order = input.priority_order.unwrap_or(key.priority_order);
    key.is_active = input.is_active.unwrap_or(key.is_active);

    let mut changes = vec![
        ("provider", key.provider.to_val()),
        ("chat_model", key.chat_model.to_val()),
        ("embedding_model", key.embedding_model.to_val()),
        ("label", key.label.to_val()),
        ("priority_order", key.priority_order.to_val()),
        ("is_active", key.is_active.to_val()),
    ];
    if let Some(secret) = input.api_key {
        key.last_four = Some(tail(&secret, 4));
        (key.last_error_at, key.last_error_reason) = (None, None);
        changes.extend([
            ("api_key", Val::Text(app.secrets.encrypt(&secret))),
            ("last_four", key.last_four.to_val()),
            ("last_error_at", Val::Null),
            ("last_error_reason", Val::Null),
        ]);
    }
    update(&app.db, ApiKey::TABLE, changes, ONE, vals![id, account]).await?;
    crate::info!("Account API key updated.", { "account_id": account, "key_id": id });
    Ok(key.public())
}

pub async fn reorder(app: &State, account: Id, order: &[String]) -> Result<Vec<Value>> {
    let ids: Vec<Id> = order.iter().filter_map(|id| Id::parse_str(id).ok()).collect();
    let held = all(app, account).await?;
    if ids.len() != held.len() || !held.iter().all(|key| ids.contains(&key.id)) {
        return Err(AppError::bad_request("The order must list every API key on this account exactly once."));
    }
    let mut tx = app.db.begin().await?;
    for (position, id) in (1i64..).zip(&ids) {
        let changes = vec![("priority_order", position.to_val())];
        update(&mut tx, ApiKey::TABLE, changes, "WHERE id = ?", vals![*id]).await?;
    }
    tx.commit().await?;
    crate::info!("Account API keys reordered.", { "account_id": account });
    list(app, account).await
}

pub async fn remove(app: &State, account: Id, id: &str) -> Result<()> {
    use crate::infrastructure::db::Exec;
    let id = Id::parse_str(id).map_err(|_| missing())?;
    let sql = "DELETE FROM account_api_keys WHERE id = ? AND account_id = ?";
    if (&app.db).run(sql, vals![id, account]).await? == 0 {
        return Err(missing());
    }
    crate::info!("Account API key removed.", { "account_id": account, "key_id": id });
    Ok(())
}
