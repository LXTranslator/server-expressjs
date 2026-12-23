//! What every request handler and background task shares.

use std::sync::Arc;

use crate::config::Config;
use crate::infrastructure::db::Db;
use crate::infrastructure::mailer::Mailer;
use crate::infrastructure::secret_box::{SecretBox, random_token};
use crate::middleware::rate_limit::Limiters;
use crate::modules::auth::password;
use crate::modules::auth::tokens::TokenKeys;
use crate::modules::chat::log::ChatLogBuffer;
use crate::modules::files::Jobs;
use crate::modules::usage::service::UsageBuffer;

pub type App = Arc<State>;

pub struct State {
    pub db: Db,
    pub secrets: SecretBox,
    pub mailer: Mailer,
    pub limiters: Limiters,
    pub usage: UsageBuffer,
    pub chat_log: ChatLogBuffer,
    pub tokens: TokenKeys,
    pub jobs: Jobs,
    pub http: reqwest::Client,
    /// Hash of a password nobody has, checked when an account does not exist.
    pub decoy_hash: String,
    pub config: Config,
}

impl State {
    /// Connects to the database and creates any missing table.
    pub async fn start(config: Config) -> Result<App, String> {
        let db = Db::connect(&config).await.map_err(|error| format!("The database is not reachable: {error}"))?;
        db.create_tables().await.map_err(|error| format!("The database tables could not be created: {error}"))?;
        let decoy_hash = password::hash(&random_token::<24>(), config.security.bcrypt_rounds)
            .await
            .map_err(|error| error.message)?;
        Ok(Arc::new(Self {
            db,
            secrets: SecretBox::new(&config.security.encryption_passphrase),
            mailer: Mailer::new(&config.mail),
            limiters: Limiters::new(&config.rate_limit),
            usage: UsageBuffer::default(),
            chat_log: ChatLogBuffer::default(),
            tokens: TokenKeys::new(&config.security)?,
            jobs: Jobs::new(config.worker_pool_size),
            http: reqwest::Client::new(),
            decoy_hash,
            config,
        }))
    }
}
