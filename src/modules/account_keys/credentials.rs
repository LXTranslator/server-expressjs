//! Finds the keys a translation or an assistant turn may use, in the order to try them.

use crate::core::errors::Result;
use crate::core::time::now;
use crate::infrastructure::ai::Provider;
use crate::infrastructure::ai::fallback::{Attempt, Key};
use crate::infrastructure::db::{DbResult, Field, Id, Model, Val, update};
use crate::infrastructure::models::{Account, AccountType, ApiKey};
use crate::state::State;
use crate::vals;

pub const IN_ORDER: &str = "ORDER BY priority_order ASC, created_at ASC";

/// Whose keys apply: those of the organization, when there is one, then the person's own.
#[derive(Debug, Clone, Copy)]
pub struct Holder {
    pub organization: Option<Id>,
    pub person: Id,
}

impl Holder {
    pub fn new(namespace: &Account, actor: &Account) -> Self {
        Self { organization: (namespace.kind == AccountType::Org).then_some(namespace.id), person: actor.id }
    }

    fn accounts(self) -> impl Iterator<Item = Id> {
        self.organization.into_iter().chain([self.person])
    }
}

async fn active_keys(app: &State, account: Id) -> DbResult<Vec<ApiKey>> {
    ApiKey::find(&app.db, &format!("WHERE account_id = ? AND is_active = ? {IN_ORDER}"), vals![account, true]).await
}

/// Every supported provider with an active key, the preferred one first.
pub async fn configured_providers(app: &State, holder: Holder) -> Result<Vec<String>> {
    let mut found = Vec::new();
    for account in holder.accounts() {
        for key in active_keys(app, account).await? {
            if Provider::find(&key.provider).is_some() && !found.contains(&key.provider) {
                found.push(key.provider);
            }
        }
    }
    Ok(found)
}

/// Decrypts the keys to try, for one provider or for all of them.
pub async fn load(app: &State, holder: Holder, provider: Option<&str>) -> Result<Vec<Key>> {
    let mut keys = Vec::new();
    for account in holder.accounts() {
        for row in active_keys(app, account).await? {
            if provider.is_some_and(|wanted| wanted != row.provider) {
                continue;
            }
            match app.secrets.decrypt(&row.api_key) {
                Ok(secret) => keys.push(Key {
                    id: Some(row.id),
                    provider: row.provider,
                    chat_model: row.chat_model,
                    embedding_model: row.embedding_model,
                    secret,
                }),
                Err(message) => crate::error!("A stored account API key could not be decrypted.", {
                    "account_id": account, "key_id": row.id, "message": message,
                }),
            }
        }
    }
    if let (true, Some(secret)) = (keys.is_empty(), &app.config.ai.default_api_key) {
        keys.push(Key {
            id: None,
            provider: provider.unwrap_or(&app.config.ai.default_provider).to_owned(),
            chat_model: app.config.ai.default_model.clone(),
            embedding_model: None,
            secret: secret.clone(),
        });
    }
    Ok(keys)
}

/// Shows on each key when it last worked or why it last failed.
pub async fn record(app: &State, mut attempts: Vec<Attempt>) -> DbResult<()> {
    // One file sends many batches with the same key, and only a change of outcome matters.
    attempts.dedup();
    for attempt in attempts {
        let Some(id) = attempt.key_id else { continue };
        let changes = match attempt.failure {
            None => {
                vec![("last_used_at", now().to_val()), ("last_error_at", Val::Null), ("last_error_reason", Val::Null)]
            }
            Some(kind) => vec![("last_error_at", now().to_val()), ("last_error_reason", Val::from(kind.label()))],
        };
        update(&app.db, ApiKey::TABLE, changes, "WHERE id = ?", vals![id]).await?;
    }
    Ok(())
}
