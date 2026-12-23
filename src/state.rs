//! What every request handler and background task shares.

use std::sync::Arc;

use crate::config::Config;
use crate::infrastructure::db::Db;
use crate::infrastructure::mailer::Mailer;
use crate::infrastructure::secret_box::SecretBox;
use crate::middleware::rate_limit::Limiters;
use crate::modules::usage::service::UsageBuffer;

pub type App = Arc<State>;

pub struct State {
    pub db: Db,
    pub secrets: SecretBox,
    pub mailer: Mailer,
    pub limiters: Limiters,
    pub usage: UsageBuffer,
    pub config: Config,
}

impl State {
    /// Connects to the database and creates any missing table.
    pub async fn start(config: Config) -> Result<App, String> {
        let db = Db::connect(&config).await.map_err(|error| format!("The database is not reachable: {error}"))?;
        db.create_tables().await.map_err(|error| format!("The database tables could not be created: {error}"))?;
        Ok(Arc::new(Self {
            db,
            secrets: SecretBox::new(&config.security.encryption_passphrase),
            mailer: Mailer::new(&config.mail),
            limiters: Limiters::new(&config.rate_limit),
            usage: UsageBuffer::default(),
            config,
        }))
    }
}
