//! Every setting the server reads, resolved once at start up.
//!
//! No other module reads the environment. A setting that a production deployment must
//! provide has no default when `PROD` is on, so a missing one stops the boot.

use std::path::PathBuf;

/// Marker every built in placeholder carries. A production boot refuses any value holding it.
pub const DEVELOPMENT_MARKER: &str = "lxtranslator_development_";

pub struct Postgres {
    pub host: String,
    pub port: u16,
    pub database: String,
    pub username: String,
    pub password: String,
    pub ssl: bool,
    pub pool_max: u32,
    pub pool_min: u32,
    pub pool_idle_ms: u64,
}

pub enum Database {
    Postgres(Postgres),
    /// Path of the database file, or `:memory:`.
    Sqlite(String),
}

pub struct Security {
    pub jwt_secret: String,
    pub jwt_issuer: String,
    pub jwt_audience: String,
    pub access_token_ttl: i64,
    pub short_lived_token_ttl: i64,
    pub encryption_passphrase: String,
    pub bcrypt_rounds: u32,
    pub max_failed_logins: i64,
    pub lockout_minutes: i64,
    pub cors_origins: Vec<String>,
}

#[derive(Default)]
pub struct OauthCredentials {
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
}

#[derive(Default)]
pub struct Oauth {
    pub github: OauthCredentials,
    pub gitlab: OauthCredentials,
    pub mock: OauthCredentials,
}

pub struct RateLimits {
    pub window_ms: u64,
    pub global: u64,
    pub auth: u64,
    pub availability: u64,
    pub upload: u64,
    pub chat: u64,
    pub enabled: bool,
}

pub struct Upload {
    pub storage_dir: PathBuf,
    pub max_bytes: usize,
    pub max_filename_length: usize,
    pub max_json_depth: usize,
    pub max_translation_keys: usize,
}

pub struct Ai {
    pub default_provider: String,
    pub default_model: String,
    /// Built in development credential. Absent in production.
    pub default_api_key: Option<String>,
    pub request_timeout_ms: u64,
    pub max_attempts_per_key: usize,
    pub batch_size: usize,
}

pub struct Chat {
    pub max_repeats: usize,
    pub history_turns: i64,
    pub max_prompt_characters: usize,
    pub log_buffer_size: usize,
    pub log_retry_ms: u64,
    pub embedding_backfill_limit: i64,
}

pub struct Mail {
    /// `console` writes to the debug log. Anything else sends through SMTP.
    pub transport: String,
    pub from: String,
    pub smtp_host: Option<String>,
    pub smtp_port: u16,
    pub smtp_secure: bool,
    pub smtp_user: Option<String>,
    pub smtp_password: Option<String>,
}

pub struct Config {
    pub is_production: bool,
    pub host: String,
    pub port: u16,
    pub client_url: String,
    pub trust_proxy: bool,
    pub log_level: String,
    pub database: Database,
    pub security: Security,
    pub oauth: Oauth,
    pub mfa_issuer: String,
    pub rate_limit: RateLimits,
    pub upload: Upload,
    pub ai: Ai,
    pub chat: Chat,
    pub usage_enabled: bool,
    pub worker_pool_size: usize,
    pub worker_task_timeout_ms: u64,
    pub mail: Mail,
}

/// Reads settings through a lookup, so tests can supply their own.
struct Env<F: Fn(&str) -> Option<String>>(F);

impl<F: Fn(&str) -> Option<String>> Env<F> {
    /// A blank value counts as unset.
    fn string(&self, name: &str) -> Option<String> {
        (self.0)(name).map(|raw| raw.trim().to_owned()).filter(|value| !value.is_empty())
    }

    fn string_or(&self, name: &str, fallback: &str) -> String {
        self.string(name).unwrap_or_else(|| fallback.to_owned())
    }

    fn boolean(&self, name: &str, fallback: bool) -> bool {
        match self.string(name).map(|raw| raw.to_lowercase()).as_deref() {
            Some("1" | "true" | "yes" | "on" | "enabled") => true,
            Some("0" | "false" | "no" | "off" | "disabled") => false,
            _ => fallback,
        }
    }

    /// An unreadable number falls back, and one outside the bounds is clamped to them.
    fn integer(&self, name: &str, fallback: i64, min: i64, max: i64) -> i64 {
        let parsed = self.string(name).and_then(|raw| {
            let digits = raw.strip_prefix(['+', '-']).unwrap_or(&raw);
            let end = digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len());
            let value = digits[..end].parse::<i64>().ok()?;
            Some(if raw.starts_with('-') { -value } else { value })
        });
        parsed.unwrap_or(fallback).clamp(min, max)
    }

    fn list(&self, name: &str, fallback: &[&str]) -> Vec<String> {
        let parts: Vec<String> = self
            .string(name)
            .map(|raw| raw.split(',').map(str::trim).filter(|part| !part.is_empty()).map(str::to_owned).collect())
            .unwrap_or_default();
        if parts.is_empty() { fallback.iter().map(|part| (*part).to_owned()).collect() } else { parts }
    }

    fn required(&self, name: &str) -> Result<String, String> {
        self.string(name).ok_or_else(|| {
            format!(
                "Missing required environment variable \"{name}\". It has no built in default because PROD is enabled. \
                 See wiki/environments/env.md for the full production checklist."
            )
        })
    }

    /// A secret that must be real in production and has a marked placeholder otherwise.
    fn secret(&self, name: &str, production: bool, placeholder: &str) -> Result<String, String> {
        if !production {
            return Ok(self.string_or(name, &format!("{DEVELOPMENT_MARKER}{placeholder}")));
        }
        let value = self.required(name)?;
        if value.contains(DEVELOPMENT_MARKER) {
            return Err(format!("{name} is set to a development placeholder while PROD is enabled."));
        }
        if value.chars().count() < 32 {
            return Err(format!("{name} must be at least 32 characters when PROD is enabled."));
        }
        Ok(value)
    }

    fn oauth(&self, prefix: &str, production: bool) -> Result<OauthCredentials, String> {
        let client_id = self.string(&format!("{prefix}_OAUTH_CLIENT_ID"));
        let client_secret = self.string(&format!("{prefix}_OAUTH_CLIENT_SECRET"));
        if production && client_id.is_some() != client_secret.is_some() {
            return Err(format!("{prefix}_OAUTH_CLIENT_ID and {prefix}_OAUTH_CLIENT_SECRET must be set together."));
        }
        Ok(OauthCredentials { client_id, client_secret })
    }
}

/// The name an authenticator app shows. A colon separates the halves of its label.
fn check_issuer(name: String) -> Result<String, String> {
    if name.contains(':') {
        return Err("AUTHENTICATION_NAME must not contain a colon; it separates the label halves.".into());
    }
    if name.chars().any(|c| c.is_ascii_control()) {
        return Err("AUTHENTICATION_NAME must not contain control characters.".into());
    }
    if name.chars().count() > 40 {
        return Err("AUTHENTICATION_NAME must be 40 characters or fewer.".into());
    }
    Ok(name)
}

impl Config {
    /// Reads the process environment, after loading a `.env` file when there is one.
    pub fn from_env() -> Result<Self, String> {
        dotenvy::dotenv().ok();
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        const MAX: i64 = i32::MAX as i64;
        let env = Env(lookup);
        let production = env.boolean("PROD", false);

        let database = if production {
            Database::Postgres(Postgres {
                host: env.required("PG_HOST")?,
                port: env.integer("PG_PORT", 5432, 1, 65535) as u16,
                database: env.required("PG_DATABASE")?,
                username: env.required("PG_USER")?,
                password: env.required("PG_PASSWORD")?,
                ssl: env.boolean("PG_SSL", true),
                pool_max: env.integer("PG_POOL_MAX", 10, 1, 100) as u32,
                pool_min: env.integer("PG_POOL_MIN", 0, 0, 50) as u32,
                pool_idle_ms: env.integer("PG_POOL_IDLE", 10_000, 1000, MAX) as u64,
            })
        } else {
            Database::Sqlite(env.string_or("SQLITE_STORAGE", "./data/lxtranslator.sqlite"))
        };

        Ok(Self {
            is_production: production,
            host: env.string_or("HOST", "0.0.0.0"),
            port: env.integer("PORT", 4000, 1, 65535) as u16,
            client_url: env.string_or("CLIENT_URL", "http://localhost:5173"),
            trust_proxy: env.boolean("TRUST_PROXY", production),
            log_level: env.string_or("LOG_LEVEL", "info"),
            database,
            security: Security {
                jwt_secret: env.secret("JWT_SECRET", production, "jwt_secret_not_for_production_use")?,
                jwt_issuer: env.string_or("JWT_ISSUER", "lxtranslator"),
                jwt_audience: env.string_or("JWT_AUDIENCE", "lxtranslator_client"),
                access_token_ttl: env.integer("ACCESS_TOKEN_TTL_SECONDS", 3600, 60, 86_400),
                short_lived_token_ttl: 600,
                encryption_passphrase: env.secret(
                    "ENCRYPTION_PASSPHRASE",
                    production,
                    "encryption_passphrase_not_for_production_use",
                )?,
                bcrypt_rounds: env.integer("BCRYPT_ROUNDS", 12, 4, 15) as u32,
                max_failed_logins: env.integer("MAX_FAILED_LOGINS", 5, 3, 20),
                lockout_minutes: env.integer("LOCKOUT_MINUTES", 15, 1, 1440),
                cors_origins: env.list("CORS_ORIGINS", &["http://localhost:5173", "http://localhost:3000"]),
            },
            oauth: Oauth {
                github: env.oauth("GITHUB", production)?,
                gitlab: env.oauth("GITLAB", production)?,
                mock: env.oauth("MOCK", production)?,
            },
            mfa_issuer: check_issuer(env.string_or("AUTHENTICATION_NAME", "LXTranslator"))?,
            rate_limit: RateLimits {
                window_ms: env.integer("RATE_LIMIT_WINDOW_MS", 60_000, 1000, MAX) as u64,
                global: env.integer("RATE_LIMIT_GLOBAL_MAX", 300, 10, MAX) as u64,
                auth: env.integer("RATE_LIMIT_AUTH_MAX", 10, 3, MAX) as u64,
                availability: env.integer("RATE_LIMIT_AVAILABILITY_MAX", 20, 5, MAX) as u64,
                upload: env.integer("RATE_LIMIT_UPLOAD_MAX", 20, 1, MAX) as u64,
                chat: env.integer("RATE_LIMIT_CHAT_MAX", 30, 1, MAX) as u64,
                enabled: env.boolean("RATE_LIMIT_ENABLED", true),
            },
            upload: Upload {
                storage_dir: std::path::absolute(env.string_or("UPLOAD_STORAGE_DIR", "./storage/uploads"))
                    .map_err(|error| format!("UPLOAD_STORAGE_DIR is not usable: {error}"))?,
                max_bytes: env.integer("UPLOAD_MAX_BYTES", 2 * 1024 * 1024, 1024, MAX) as usize,
                max_filename_length: 128,
                max_json_depth: env.integer("UPLOAD_MAX_JSON_DEPTH", 20, 1, 100) as usize,
                max_translation_keys: env.integer("UPLOAD_MAX_KEYS", 5000, 1, MAX) as usize,
            },
            ai: Ai {
                default_provider: env.string_or("AI_DEFAULT_PROVIDER", "mock"),
                default_model: env.string_or("AI_DEFAULT_MODEL", "mock-small"),
                default_api_key: (!production)
                    .then(|| env.string_or("AI_DEFAULT_API_KEY", &format!("{DEVELOPMENT_MARKER}default_ai_key"))),
                request_timeout_ms: env.integer("AI_REQUEST_TIMEOUT_MS", 30_000, 1000, MAX) as u64,
                max_attempts_per_key: env.integer("AI_MAX_ATTEMPTS_PER_KEY", 2, 1, 5) as usize,
                batch_size: env.integer("AI_BATCH_SIZE", 25, 1, 200) as usize,
            },
            chat: Chat {
                max_repeats: env.integer("AGENTS_CHAT_REPEAT", 5, 1, 20) as usize,
                history_turns: env.integer("AGENTS_CHAT_HISTORY_TURNS", 10, 0, 100),
                max_prompt_characters: env.integer("AGENTS_CHAT_MAX_PROMPT", 8000, 100, MAX) as usize,
                log_buffer_size: env.integer("AGENTS_CHAT_LOG_BUFFER", 500, 1, MAX) as usize,
                log_retry_ms: env.integer("AGENTS_CHAT_LOG_RETRY_MS", 5000, 100, MAX) as u64,
                embedding_backfill_limit: env.integer("AGENTS_CHAT_EMBED_BATCH", 50, 1, 500),
            },
            usage_enabled: env.boolean("API_USAGE_LOG", true),
            worker_pool_size: env.integer("WORKER_POOL_SIZE", 2, 1, 16) as usize,
            worker_task_timeout_ms: env.integer("WORKER_TASK_TIMEOUT_MS", 300_000, 1000, MAX) as u64,
            mail: Mail {
                transport: env.string_or("MAIL_TRANSPORT", if production { "smtp" } else { "console" }),
                from: env.string_or("MAIL_FROM", "LXTranslator <no_reply@lxtranslator.local>"),
                smtp_host: env.string("SMTP_HOST"),
                smtp_port: env.integer("SMTP_PORT", 587, 1, 65535) as u16,
                smtp_secure: env.boolean("SMTP_SECURE", false),
                smtp_user: env.string("SMTP_USER"),
                smtp_password: env.string("SMTP_PASSWORD"),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(values: &[(&str, &str)]) -> Result<Config, String> {
        Config::from_lookup(|name| values.iter().find(|(key, _)| *key == name).map(|(_, v)| (*v).to_owned()))
    }

    const PRODUCTION: [(&str, &str); 7] = [
        ("PROD", "true"),
        ("PG_HOST", "db"),
        ("PG_DATABASE", "lx"),
        ("PG_USER", "lx"),
        ("PG_PASSWORD", "x"),
        ("JWT_SECRET", "0123456789012345678901234567890123"),
        ("ENCRYPTION_PASSPHRASE", "0123456789012345678901234567890123"),
    ];

    fn production_with(name: &'static str, value: &'static str) -> Result<Config, String> {
        let mut values: Vec<_> = PRODUCTION.into_iter().filter(|(key, _)| *key != name).collect();
        values.push((name, value));
        load(&values)
    }

    #[test]
    fn runs_with_no_settings_at_all() {
        let config = load(&[]).unwrap();
        assert_eq!(config.port, 4000);
        assert!(config.security.jwt_secret.starts_with(DEVELOPMENT_MARKER));
        assert!(matches!(config.database, Database::Sqlite(_)));
    }

    #[test]
    fn production_refuses_missing_short_and_placeholder_secrets() {
        assert!(load(&PRODUCTION).is_ok());
        assert!(load(&PRODUCTION).unwrap().ai.default_api_key.is_none());
        for name in ["JWT_SECRET", "ENCRYPTION_PASSPHRASE"] {
            assert!(production_with(name, "").err().unwrap().contains("Missing required"));
            assert!(production_with(name, "short").err().unwrap().contains("at least 32"));
            let placeholder = "lxtranslator_development_0123456789012345";
            assert!(production_with(name, placeholder).err().unwrap().contains("placeholder"));
        }
        assert!(production_with("GITHUB_OAUTH_CLIENT_ID", "half").is_err());
    }

    #[test]
    fn numbers_fall_back_and_clamp() {
        assert_eq!(load(&[("PORT", "abc")]).unwrap().port, 4000);
        assert_eq!(load(&[("PORT", "99999999")]).unwrap().port, 65535);
        assert_eq!(load(&[("MAX_FAILED_LOGINS", "-4")]).unwrap().security.max_failed_logins, 3);
    }

    #[test]
    fn the_issuer_name_cannot_break_its_label() {
        for bad in ["a:b", "a\u{7}b", "12345678901234567890123456789012345678901"] {
            assert!(load(&[("AUTHENTICATION_NAME", bad)]).is_err());
        }
    }
}
