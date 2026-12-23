//! Finds past conversations by meaning, or by text when no embedding model is set.

use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::Owner;
use crate::core::errors::{AppError, Result};
use crate::core::text::truncate;
use crate::infrastructure::ai::fallback::{Key, with_keys};
use crate::infrastructure::ai::{Link, Provider};
use crate::infrastructure::db::{DbResult, Field, Model, count, update};
use crate::infrastructure::models::ChatLog;
use crate::modules::account_keys::credentials;
use crate::state::{App, State};
use crate::vals;

/// Newest rows compared with a query.
///
/// shortcut: the ranking happens in memory, move it to a vector index when people keep more
/// conversations than this.
const MAX_RANKED: i64 = 300;
const DEFAULT_MATCHES: i64 = 5;

struct Embedding {
    vector: Vec<f64>,
    model: String,
}

impl Embedding {
    async fn store(&self, app: &State, log_id: i64) -> DbResult<()> {
        let changes =
            vec![("embedding", json!(self.vector).to_string().to_val()), ("embedding_model", self.model.to_val())];
        update(&app.db, ChatLog::TABLE, changes, "WHERE id = ?", vals![log_id]).await?;
        Ok(())
    }
}

/// The first key that names an embedding model.
async fn find_key(app: &State, owner: Owner) -> Result<Option<(Key, String)>> {
    let keys = credentials::load(app, owner.holder, None).await?;
    Ok(keys.into_iter().find_map(|key| {
        let model = key.embedding_model.clone().filter(|model| !model.is_empty())?;
        Some((key, model))
    }))
}

/// Gives `None` when nothing is set up to embed text.
async fn embed(app: &State, owner: Owner, input: &str) -> Result<Option<Embedding>> {
    let Some((key, model)) = find_key(app, owner).await? else { return Ok(None) };
    let provider = Provider::find(&key.provider).filter(|provider| !provider.offer().embedding_models.is_empty());
    let Some(provider) = provider else { return Ok(None) };
    let ai = &app.config.ai;
    let link = Link { http: &app.http, timeout: Duration::from_millis(ai.request_timeout_ms) };
    let mut attempts = Vec::new();
    let result = with_keys(std::slice::from_ref(&key), ai.max_attempts_per_key, "", &mut attempts, |key| {
        provider.embed(&link, &key.secret, &model, input)
    })
    .await;
    let vector = result.map_err(|error| AppError::unavailable(error.message))?.0;
    credentials::record(app, attempts).await?;
    Ok(Some(Embedding { vector, model }))
}

fn input(app: &State, prompt: &str, answer: &str) -> String {
    truncate(&format!("{prompt}\n\n{answer}"), app.config.chat.max_prompt_characters).to_owned()
}

/// Embeds an answer in the background, once it is stored.
pub fn attach(app: &App, owner: Owner, written: oneshot::Receiver<i64>, prompt: &str, answer: &str) {
    let (app, input) = (app.clone(), input(app, prompt, answer));
    tokio::spawn(async move {
        let work = async {
            let id = written.await.map_err(|_| AppError::internal("The answer was never stored."))?;
            if let Some(embedding) = embed(&app, owner, &input).await? {
                embedding.store(&app, id).await?;
            }
            Ok::<_, AppError>(())
        };
        if let Err(error) = work.await {
            crate::warn!("A chat log could not be embedded; it will be picked up by a backfill.", {
                "account_id": owner.namespace, "message": error.message,
            });
        }
    });
}

/// How alike two vectors are, from -1 to 1. Vectors of different models give 0.
fn similarity(left: &[f64], right: &[f64]) -> f64 {
    if left.len() != right.len() {
        return 0.0;
    }
    let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
    let size = (dot(left, left) * dot(right, right)).sqrt();
    if size == 0.0 { 0.0 } else { dot(left, right) / size }
}

async fn rank(app: &State, owner: Owner, vector: &[f64], limit: i64) -> Result<Vec<Value>> {
    let rest = format!("WHERE {} AND embedding IS NOT NULL ORDER BY id DESC LIMIT ?", Owner::FILTER);
    let mut values = owner.values();
    values.push(MAX_RANKED.to_val());
    let rows = ChatLog::find(&app.db, &rest, values).await?;
    let mut ranked: Vec<(f64, &ChatLog)> = rows
        .iter()
        .filter_map(|row| {
            let stored: Vec<f64> = serde_json::from_str(row.embedding.as_deref()?).ok()?;
            Some((similarity(vector, &stored), row))
        })
        .filter(|(score, _)| *score > 0.0)
        .collect();
    ranked.sort_by(|(left, _), (right, _)| right.total_cmp(left));
    ranked.truncate(limit as usize);
    let public = |(score, row): (f64, &ChatLog)| {
        let mut entry = row.public();
        entry.insert("score".into(), ((score * 10_000.0).round() / 10_000.0).into());
        entry.into()
    };
    Ok(ranked.into_iter().map(public).collect())
}

pub async fn search(app: &State, owner: Owner, query: &str, limit: Option<i64>) -> Result<Value> {
    let limit = limit.unwrap_or(DEFAULT_MATCHES);
    match embed(app, owner, query).await {
        Ok(Some(embedding)) => {
            let matches = rank(app, owner, &embedding.vector, limit).await?;
            if !matches.is_empty() {
                return Ok(json!({ "method": "EMBEDDING", "matches": matches }));
            }
        }
        Ok(None) => {}
        Err(error) => crate::warn!("The search query could not be embedded; falling back to text.", {
            "account_id": owner.namespace, "message": error.message,
        }),
    }
    let pattern = format!("%{query}%");
    let mut values = owner.values();
    values.extend([pattern.to_val(), pattern.to_val(), limit.to_val()]);
    let rest = format!("WHERE {} AND (user_prompt LIKE ? OR ai_answer LIKE ?) ORDER BY id DESC LIMIT ?", Owner::FILTER);
    let rows = ChatLog::find(&app.db, &rest, values).await?;
    Ok(json!({ "method": "TEXT", "matches": rows.iter().map(ChatLog::public).collect::<Vec<_>>() }))
}

/// Embeds stored answers that have no embedding yet, the oldest first.
pub async fn backfill(app: &State, owner: Owner, limit: Option<i64>) -> Result<Value> {
    let missing = format!("WHERE {} AND embedding IS NULL", Owner::FILTER);
    let mut values = owner.values();
    values.push(limit.unwrap_or(app.config.chat.embedding_backfill_limit).to_val());
    let rows = ChatLog::find(&app.db, &format!("{missing} ORDER BY id ASC LIMIT ?"), values).await?;
    let report = |embedded: usize, failed: usize, remaining: i64, model: Option<&str>, configured: bool| {
        json!({
            "embedded": embedded, "failed": failed, "remaining": remaining, "model": model, "configured": configured,
        })
    };
    if rows.is_empty() {
        return Ok(report(0, 0, 0, None, true));
    }
    let Some((_, model)) = find_key(app, owner).await? else {
        return Ok(report(0, 0, rows.len() as i64, None, false));
    };
    let (mut embedded, mut failed) = (0, 0);
    for row in &rows {
        match embed(app, owner, &input(app, &row.user_prompt, &row.ai_answer)).await {
            Ok(None) => break,
            Ok(Some(embedding)) => {
                embedding.store(app, row.id).await?;
                embedded += 1;
            }
            Err(error) => {
                failed += 1;
                crate::warn!("A chat log could not be embedded during a backfill.", {
                    "log_id": row.id, "message": error.message,
                });
            }
        }
    }
    let remaining = count(&app.db, &format!("FROM ai_chat_logs {missing}"), owner.values()).await?;
    crate::info!("Chat log embeddings backfilled.", {
        "account_id": owner.namespace, "embedded": embedded, "failed": failed, "remaining": remaining,
    });
    Ok(report(embedded, failed, remaining, Some(&model), true))
}

#[cfg(test)]
mod tests {
    use super::similarity;

    #[test]
    fn alike_vectors_score_high() {
        assert!((similarity(&[1.0, 2.0], &[2.0, 4.0]) - 1.0).abs() < 1e-9);
        assert_eq!(similarity(&[1.0, 0.0], &[0.0, 1.0]), 0.0);
        assert_eq!(similarity(&[0.0, 0.0], &[1.0, 1.0]), 0.0);
        assert_eq!(similarity(&[1.0], &[1.0, 1.0]), 0.0);
    }
}
