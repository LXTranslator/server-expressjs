//! The AI vendors a translation or an assistant turn can go to.

mod anthropic;
pub mod fallback;
mod http;
mod mock;
mod openai;
mod prompt;

use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

/// Why a vendor call failed, which decides whether another key is worth trying.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    Auth,
    RateLimit,
    Quota,
    Server,
    Network,
    Timeout,
    InvalidResponse,
    Request,
}

impl FailureKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auth => "AUTH",
            Self::RateLimit => "RATE_LIMIT",
            Self::Quota => "QUOTA",
            Self::Server => "SERVER",
            Self::Network => "NETWORK",
            Self::Timeout => "TIMEOUT",
            Self::InvalidResponse => "INVALID_RESPONSE",
            Self::Request => "REQUEST",
        }
    }

    fn from_status(status: u16) -> Self {
        match status {
            401 | 403 => Self::Auth,
            429 => Self::RateLimit,
            402 => Self::Quota,
            400..=499 => Self::Request,
            _ => Self::Server,
        }
    }

    /// The same key may work a moment later.
    fn is_passing(self) -> bool {
        matches!(self, Self::Server | Self::Network | Self::Timeout)
    }
}

#[derive(Debug, Clone)]
pub struct ProviderError {
    pub kind: FailureKind,
    pub message: String,
}

impl ProviderError {
    pub fn new(kind: FailureKind, message: impl Into<String>) -> Self {
        Self { kind, message: message.into() }
    }
}

pub type AiResult<T> = Result<T, ProviderError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Mock,
    Openai,
    Anthropic,
    Openrouter,
}

/// What the interface needs to offer a provider.
pub struct Offer {
    pub name: &'static str,
    pub label: &'static str,
    /// The first model is the default.
    pub models: &'static [&'static str],
    /// The first model is the default. Empty when the vendor serves no embeddings.
    pub embedding_models: &'static [&'static str],
    supports_caching: bool,
    /// False for the built in provider, which translates nothing.
    pub requires_network: bool,
}

static MOCK: Offer = Offer {
    name: "mock",
    label: "Built in Mock (offline)",
    models: &["mock-small", "mock-large"],
    embedding_models: &["mock-embedding"],
    supports_caching: false,
    requires_network: false,
};

static OPENAI: Offer = Offer {
    name: "openai",
    label: "OpenAI",
    models: &["gpt-4o-mini", "gpt-4o", "gpt-4.1-mini", "gpt-4.1"],
    embedding_models: &["text-embedding-3-small", "text-embedding-3-large"],
    supports_caching: true,
    requires_network: true,
};

static ANTHROPIC: Offer = Offer {
    name: "anthropic",
    label: "Anthropic Claude",
    models: &["claude-opus-5", "claude-sonnet-5", "claude-haiku-4-5"],
    embedding_models: &[],
    supports_caching: true,
    requires_network: true,
};

static OPENROUTER: Offer = Offer {
    name: "openrouter",
    label: "OpenRouter",
    models: &[
        "openai/gpt-4o-mini",
        "openai/gpt-4o",
        "anthropic/claude-sonnet-4.5",
        "google/gemini-2.5-flash",
        "meta-llama/llama-3.3-70b-instruct",
        "deepseek/deepseek-v4-flash",
        "deepseek/deepseek-v4-pro",
    ],
    embedding_models: &[
        "qwen/qwen3-embedding-8b",
        "openai/text-embedding-3-small",
        "openai/text-embedding-3-large",
        "qwen/qwen3-embedding-4b",
    ],
    supports_caching: true,
    requires_network: true,
};

impl Offer {
    pub fn default_model(&self) -> &'static str {
        self.models[0]
    }

    fn public(&self) -> Value {
        json!({
            "name": self.name,
            "label": self.label,
            "default_model": self.default_model(),
            "models": self.models,
            "embedding_models": self.embedding_models,
            "default_embedding_model": self.embedding_models.first(),
            "supports_caching": self.supports_caching,
            "requires_network": self.requires_network,
        })
    }
}

/// One tool the assistant may call, with a JSON Schema for its arguments.
#[derive(Debug, Deserialize)]
pub struct Tool {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Debug, Clone)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// Always an object.
    pub arguments: Value,
}

#[derive(Debug, Clone)]
pub enum Message {
    User(String),
    Assistant { text: Option<String>, calls: Vec<ToolCall> },
    Tool { call_id: String, name: String, content: String },
}

#[derive(Debug)]
pub struct Answer {
    pub text: Option<String>,
    pub calls: Vec<ToolCall>,
    pub total_tokens: i64,
}

/// How vendor calls travel.
pub struct Link<'a> {
    pub http: &'a reqwest::Client,
    pub timeout: Duration,
}

impl Provider {
    pub const ALL: [Self; 4] = [Self::Mock, Self::Openai, Self::Anthropic, Self::Openrouter];

    pub fn find(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|provider| provider.offer().name == name)
    }

    pub fn list() -> Vec<Value> {
        Self::ALL.iter().map(|provider| provider.offer().public()).collect()
    }

    pub fn offer(self) -> &'static Offer {
        match self {
            Self::Mock => &MOCK,
            Self::Openai => &OPENAI,
            Self::Anthropic => &ANTHROPIC,
            Self::Openrouter => &OPENROUTER,
        }
    }

    /// Translates each text, in order.
    pub async fn translate(
        self,
        link: &Link<'_>,
        api_key: &str,
        model: &str,
        source: &str,
        target: &str,
        texts: &[String],
    ) -> AiResult<Vec<String>> {
        let system = prompt::system(source, target);
        let user = prompt::user(texts);
        match self {
            Self::Mock => mock::translate(api_key, target, texts),
            Self::Openai => openai::translate(&openai::OPENAI, link, api_key, model, &system, &user, texts.len()).await,
            Self::Openrouter => {
                openai::translate(&openai::OPENROUTER, link, api_key, model, &system, &user, texts.len()).await
            }
            Self::Anthropic => anthropic::translate(link, api_key, model, &system, &user, texts.len()).await,
        }
    }

    /// Takes one turn of a conversation.
    pub async fn chat(
        self,
        link: &Link<'_>,
        api_key: &str,
        model: &str,
        system: &str,
        messages: &[Message],
        tools: &[Tool],
    ) -> AiResult<Answer> {
        match self {
            Self::Mock => mock::chat(api_key, messages, tools),
            Self::Openai => openai::chat(&openai::OPENAI, link, api_key, model, system, messages, tools).await,
            Self::Openrouter => openai::chat(&openai::OPENROUTER, link, api_key, model, system, messages, tools).await,
            Self::Anthropic => anthropic::chat(link, api_key, model, system, messages, tools).await,
        }
    }

    pub async fn embed(self, link: &Link<'_>, api_key: &str, model: &str, input: &str) -> AiResult<Vec<f64>> {
        match self {
            Self::Mock => mock::embed(api_key, input),
            Self::Openai => openai::embed(&openai::OPENAI, link, api_key, model, input).await,
            Self::Openrouter => openai::embed(&openai::OPENROUTER, link, api_key, model, input).await,
            Self::Anthropic => {
                Err(ProviderError::new(FailureKind::Request, "Anthropic Claude does not serve embeddings."))
            }
        }
    }
}
