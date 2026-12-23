//! The accounts a person may sign in with: GitHub, GitLab, and a mock for development.

use serde_json::{Value, json};
use std::time::Duration;

use crate::config::{Config, OauthCredentials};
use crate::core::errors::{AppError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Github,
    Gitlab,
    Mock,
}

/// The person as the provider describes them.
pub struct Profile {
    pub id: String,
    pub username: Option<String>,
    pub email: Option<String>,
}

/// What turns an authorization code into an access token.
pub struct Exchange<'a> {
    pub code: &'a str,
    pub redirect_uri: &'a str,
    pub client_id: &'a str,
    pub client_secret: &'a str,
    pub code_verifier: Option<&'a str>,
}

const TIMEOUT: Duration = Duration::from_secs(10);
const USER_AGENT: &str = "LXTranslator/oauth";

fn incomplete() -> AppError {
    AppError::unauthorized("That sign in attempt could not be completed. Try again.")
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

/// Providers send a number or a text identifier.
fn identifier(value: &Value) -> Option<String> {
    match value {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// Sends a request and reads JSON. A reply that is not JSON reads as null.
async fn send(request: reqwest::RequestBuilder) -> Result<(u16, Value)> {
    let response = request
        .header("accept", "application/json")
        .header("user-agent", USER_AGENT)
        .timeout(TIMEOUT)
        .send()
        .await
        .map_err(|_| AppError::unavailable("The sign in provider could not be reached. Try again."))?;
    let status = response.status().as_u16();
    Ok((status, response.json().await.unwrap_or(Value::Null)))
}

impl Provider {
    /// Every provider this server knows. The mock never exists in production.
    pub fn all(config: &Config) -> &'static [Self] {
        const ALL: [Provider; 3] = [Provider::Github, Provider::Gitlab, Provider::Mock];
        if config.is_production { &ALL[..2] } else { &ALL }
    }

    pub fn find(config: &Config, name: &str) -> Option<Self> {
        Self::all(config).iter().copied().find(|provider| provider.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Github => "github",
            Self::Gitlab => "gitlab",
            Self::Mock => "mock",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Github => "GitHub",
            Self::Gitlab => "GitLab",
            Self::Mock => "Mock provider",
        }
    }

    pub fn authorize_url(self) -> &'static str {
        match self {
            Self::Github => "https://github.com/login/oauth/authorize",
            Self::Gitlab => "https://gitlab.com/oauth/authorize",
            Self::Mock => "https://mock.invalid/oauth/authorize",
        }
    }

    pub fn scope(self) -> &'static str {
        match self {
            Self::Github => "read:user user:email",
            Self::Gitlab | Self::Mock => "read_user",
        }
    }

    /// The client id and secret, when both are configured.
    pub fn credentials(self, config: &Config) -> Option<(&str, &str)> {
        let OauthCredentials { client_id, client_secret } = match self {
            Self::Github => &config.oauth.github,
            Self::Gitlab => &config.oauth.gitlab,
            Self::Mock => &config.oauth.mock,
        };
        Some((client_id.as_deref()?, client_secret.as_deref()?))
    }

    pub async fn exchange_code(self, http: &reqwest::Client, exchange: Exchange<'_>) -> Result<String> {
        let mut fields = vec![
            ("client_id", exchange.client_id),
            ("client_secret", exchange.client_secret),
            ("code", exchange.code),
            ("redirect_uri", exchange.redirect_uri),
        ];
        if let Some(verifier) = exchange.code_verifier {
            fields.push(("code_verifier", verifier));
        }
        let payload = match self {
            Self::Github => {
                let body: serde_json::Map<String, Value> =
                    fields.into_iter().map(|(name, value)| (name.to_owned(), value.into())).collect();
                let request = http.post("https://github.com/login/oauth/access_token").json(&body);
                let (_, payload) = send(request).await?;
                // GitHub reports a refused code with a 200 status and an error field.
                if payload.get("error").is_some() { Value::Null } else { payload }
            }
            Self::Gitlab => {
                fields.push(("grant_type", "authorization_code"));
                let form = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(fields).finish();
                let request = http
                    .post("https://gitlab.com/oauth/token")
                    .header("content-type", "application/x-www-form-urlencoded")
                    .body(form);
                let (status, payload) = send(request).await?;
                if status == 200 { payload } else { Value::Null }
            }
            Self::Mock => json!({ "access_token": exchange.code.trim() }),
        };
        text(&payload["access_token"]).filter(|token| !token.is_empty()).ok_or_else(incomplete)
    }

    pub async fn read_profile(self, http: &reqwest::Client, access_token: &str) -> Result<Profile> {
        match self {
            Self::Github => {
                let get =
                    |url: &str| http.get(url).bearer_auth(access_token).header("x-github-api-version", "2022-11-28");
                let (status, user) = send(get("https://api.github.com/user")).await?;
                let id = identifier(&user["id"]).filter(|_| status == 200).ok_or_else(incomplete)?;
                let mut email = text(&user["email"]);
                if email.is_none() {
                    // The address is private, so ask for the verified primary one.
                    let (_, emails) = send(get("https://api.github.com/user/emails")).await?;
                    let is_primary = |entry: &&Value| entry["primary"] == true && entry["verified"] == true;
                    email = emails.as_array().and_then(|list| text(&list.iter().find(is_primary)?["email"]));
                }
                Ok(Profile { id, username: text(&user["login"]), email })
            }
            Self::Gitlab => {
                let request = http.get("https://gitlab.com/api/v4/user").bearer_auth(access_token);
                let (status, user) = send(request).await?;
                let id = identifier(&user["id"]).filter(|_| status == 200).ok_or_else(incomplete)?;
                Ok(Profile { id, username: text(&user["username"]), email: text(&user["email"]) })
            }
            Self::Mock => {
                let mut parts = access_token.split('|').map(str::to_owned);
                let id = parts.next().filter(|id| !id.is_empty()).ok_or_else(incomplete)?;
                let mut next =
                    |fallback: String| Some(parts.next().filter(|part| !part.is_empty()).unwrap_or(fallback));
                let username = next(format!("mock_{id}"));
                let email = next(format!("mock_{id}@example.test"));
                Ok(Profile { id, username, email })
            }
        }
    }
}
