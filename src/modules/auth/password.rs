//! Hashes and checks passwords away from the threads that serve requests.

use crate::core::errors::{AppError, Result};

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, bcrypt::BcryptError> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| AppError::internal(error.to_string()))?
        .map_err(|error| AppError::internal(format!("Password hashing failed: {error}")))
}

pub async fn hash(password: &str, rounds: u32) -> Result<String> {
    let password = password.to_owned();
    blocking(move || bcrypt::hash(password, rounds)).await
}

/// A stored value that is not a hash matches nothing.
pub async fn verify(password: &str, hash: &str) -> Result<bool> {
    let (password, hash) = (password.to_owned(), hash.to_owned());
    blocking(move || Ok(bcrypt::verify(password, &hash).unwrap_or(false))).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn accepts_a_hash_written_by_the_node_server() {
        let stored = "$2b$04$5TgY2CdUTopB1QqmgAwa9eaapCRJOUJSOfhB.DaytYawUGUzeEASW";
        assert!(verify("Correct-Horse-9", stored).await.unwrap());
        assert!(!verify("correct-horse-9", stored).await.unwrap());
        assert!(!verify("Correct-Horse-9", "not a hash").await.unwrap());
    }
}
