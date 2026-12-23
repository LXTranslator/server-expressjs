//! Tries each key in turn until one works.

use std::time::Duration;

use super::{AiResult, FailureKind, ProviderError};
use crate::infrastructure::db::Id;

/// A stored credential, decrypted for one job.
#[derive(Clone)]
pub struct Key {
    /// `None` for the built in development key, which has no row to update.
    pub id: Option<Id>,
    pub provider: String,
    pub chat_model: String,
    pub embedding_model: Option<String>,
    pub secret: String,
}

/// What happened to one key, recorded on its row afterwards.
#[derive(Debug, Clone, PartialEq)]
pub struct Attempt {
    pub key_id: Option<Id>,
    pub failure: Option<FailureKind>,
}

/// Waits a little longer after each failure of the same key.
async fn back_off(retry: usize) {
    let delay = (100u64 << retry.min(5)).min(2000);
    tokio::time::sleep(Duration::from_millis(delay)).await;
}

/// Runs `call` with each key until one succeeds, and notes every attempt.
///
/// A key that fails for a passing reason is tried `tries` times. A request the vendor calls
/// wrong ends the search, because the next key would send the same request.
pub async fn with_keys<'k, T, F: Future<Output = AiResult<T>>>(
    keys: &'k [Key],
    tries: usize,
    no_keys: &str,
    attempts: &mut Vec<Attempt>,
    call: impl Fn(&'k Key) -> F,
) -> AiResult<(T, &'k Key)> {
    let mut last = None;
    for key in keys {
        for retry in 0..tries {
            let error = match call(key).await {
                Ok(value) => {
                    attempts.push(Attempt { key_id: key.id, failure: None });
                    return Ok((value, key));
                }
                Err(error) => error,
            };
            attempts.push(Attempt { key_id: key.id, failure: Some(error.kind) });
            if error.kind == FailureKind::Request {
                return Err(error);
            }
            let again = error.kind.is_passing() && retry + 1 < tries;
            last = Some(error);
            if !again {
                break;
            }
            back_off(retry).await;
        }
    }
    Err(match last {
        None => ProviderError::new(FailureKind::Auth, no_keys),
        Some(error) => {
            ProviderError::new(error.kind, format!("Every configured API key failed. Last failure: {}", error.message))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(secret: &str) -> Key {
        Key {
            id: Some(Id::new_v4()),
            provider: "mock".into(),
            chat_model: "mock-small".into(),
            embedding_model: None,
            secret: secret.into(),
        }
    }

    async fn run(secrets: &[&str]) -> (AiResult<String>, Vec<Option<FailureKind>>) {
        let keys: Vec<Key> = secrets.iter().map(|secret| key(secret)).collect();
        let mut attempts = Vec::new();
        let result = with_keys(&keys, 2, "none", &mut attempts, |key| async move {
            match key.secret.as_str() {
                "good" => Ok("done".to_owned()),
                "auth" => Err(ProviderError::new(FailureKind::Auth, "auth")),
                "request" => Err(ProviderError::new(FailureKind::Request, "request")),
                _ => Err(ProviderError::new(FailureKind::Server, "server")),
            }
        })
        .await;
        (result.map(|(value, _)| value), attempts.into_iter().map(|attempt| attempt.failure).collect())
    }

    #[tokio::test]
    async fn moves_on_and_retries_only_passing_failures() {
        use FailureKind::{Auth, Request, Server};
        let (result, attempts) = run(&["auth", "server", "good"]).await;
        assert_eq!(result.unwrap(), "done");
        assert_eq!(attempts, [Some(Auth), Some(Server), Some(Server), None]);
        let (result, attempts) = run(&["request", "good"]).await;
        assert_eq!((result.unwrap_err().kind, attempts), (Request, vec![Some(Request)]));
        assert!(run(&["auth"]).await.0.unwrap_err().message.starts_with("Every configured API key failed."));
        assert_eq!(run(&[]).await.0.unwrap_err().message, "none");
    }
}
