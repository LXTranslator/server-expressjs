//! A provider that answers offline and the same way every time, for development and tests.

use std::sync::LazyLock;

use aws_lc_rs::digest;
use regex::{Match, Regex};
use serde_json::{Value, json};

use super::{AiResult, Answer, FailureKind, Message, ProviderError, Tool, ToolCall};
use crate::core::text::{length, truncate};
use crate::infrastructure::secret_box::sha256_hex;

const EMBEDDING_SIZE: usize = 32;

/// Some keys fail on purpose, so the fallback to the next key can be tried.
fn check_key(api_key: &str) -> AiResult<()> {
    let kind = match api_key {
        "mock_key_invalid" => FailureKind::Auth,
        "mock_key_rate_limited" => FailureKind::RateLimit,
        "mock_key_quota_exceeded" => FailureKind::Quota,
        "mock_key_server_error" => FailureKind::Server,
        _ => return Ok(()),
    };
    Err(ProviderError::new(kind, format!("Mock provider simulated a {} failure.", kind.label())))
}

pub fn translate(api_key: &str, target: &str, texts: &[String]) -> AiResult<Vec<String>> {
    check_key(api_key)?;
    let mark = truncate(target, 2);
    Ok(texts.iter().map(|text| format!("[{mark}:{}] {text}", &sha256_hex(&format!("{target}:{text}"))[..4])).collect())
}

/// `#call:tool_name {"argument": 1}` in a prompt makes the mock call that tool.
static DIRECTIVE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)#call:([a-z_]{1,40})(?:[ \t]+(\{.*))?").expect("the pattern compiles"));

pub fn chat(api_key: &str, messages: &[Message], tools: &[Tool]) -> AiResult<Answer> {
    check_key(api_key)?;
    let mut answered: Vec<&str> = Vec::new();
    let mut last_user = "";
    let mut characters = 0;
    for message in messages {
        characters += match message {
            Message::User(text) => {
                last_user = text;
                length(text)
            }
            Message::Assistant { text, .. } => text.as_deref().map_or(0, length),
            Message::Tool { name, content, .. } => {
                if !answered.contains(&name.as_str()) {
                    answered.push(name);
                }
                length(content)
            }
        };
    }
    let tokens = |reply: &str| (characters + length(reply)).div_ceil(4) as i64;

    if let Some(found) = DIRECTIVE.captures(last_user) {
        let name = &found[1];
        if tools.iter().any(|tool| tool.name == name) && !answered.contains(&name) {
            // Whatever follows the object is ordinary text.
            let read = |raw: Match| serde_json::Deserializer::from_str(raw.as_str()).into_iter().next()?.ok();
            let arguments: Option<Value> = found.get(2).and_then(read);
            let call = ToolCall {
                id: format!("mock_call_{}", answered.len() + 1),
                name: name.to_owned(),
                arguments: arguments.unwrap_or_else(|| json!({})),
            };
            return Ok(Answer { text: None, calls: vec![call], total_tokens: tokens(&found[0]) });
        }
    }
    let text = if answered.is_empty() {
        format!("[mock] {}", truncate(last_user, 200))
    } else {
        format!("[mock] Done. Tools used: {}.", answered.join(", "))
    };
    Ok(Answer { total_tokens: tokens(&text), text: Some(text), calls: Vec::new() })
}

pub fn embed(api_key: &str, input: &str) -> AiResult<Vec<f64>> {
    check_key(api_key)?;
    let digest = digest::digest(&digest::SHA256, input.as_bytes());
    let vector: Vec<f64> =
        digest.as_ref().iter().take(EMBEDDING_SIZE).map(|byte| (f64::from(*byte) - 128.0) / 128.0).collect();
    let magnitude = vector.iter().map(|value| value * value).sum::<f64>().sqrt();
    Ok(if magnitude == 0.0 { vector } else { vector.into_iter().map(|value| value / magnitude).collect() })
}
