//! The Anthropic Messages API.

use serde_json::{Value, json};

use super::http::{post_json, read_translations};
use super::{AiResult, Answer, FailureKind, Link, Message, ProviderError, Tool, ToolCall};

const URL: &str = "https://api.anthropic.com/v1/messages";
const API_VERSION: &str = "2023-06-01";
const MAX_OUTPUT_TOKENS: u32 = 8192;
const LABEL: &str = "Anthropic";

async fn post(link: &Link<'_>, api_key: &str, mut body: Value) -> AiResult<Value> {
    body["max_tokens"] = MAX_OUTPUT_TOKENS.into();
    let headers = [("x-api-key", api_key.to_owned()), ("anthropic-version", API_VERSION.to_owned())];
    post_json(link, LABEL, "request", URL, &headers, &body).await
}

fn blocks(payload: &Value) -> &[Value] {
    payload["content"].as_array().map(Vec::as_slice).unwrap_or_default()
}

fn text_of(payload: &Value) -> String {
    blocks(payload).iter().filter(|block| block["type"] == "text").filter_map(|block| block["text"].as_str()).collect()
}

pub async fn translate(
    link: &Link<'_>,
    api_key: &str,
    model: &str,
    system: &str,
    user: &str,
    expected: usize,
) -> AiResult<Vec<String>> {
    let body = json!({ "model": model, "system": system, "messages": [{ "role": "user", "content": user }] });
    let payload = post(link, api_key, body).await?;
    if payload["stop_reason"] == "refusal" {
        return Err(ProviderError::new(FailureKind::Request, "Anthropic declined to translate this batch."));
    }
    read_translations(&text_of(&payload), expected, LABEL)
}

/// Tool results are blocks of a user turn here, and those of one turn travel together.
fn turns(messages: &[Message]) -> Vec<Value> {
    let mut turns: Vec<Value> = Vec::new();
    for message in messages {
        match message {
            Message::User(text) => turns.push(json!({ "role": "user", "content": text })),
            Message::Tool { call_id, content, .. } => {
                let block = json!({ "type": "tool_result", "tool_use_id": call_id, "content": content });
                let open = turns.last_mut().filter(|turn| turn["role"] == "user");
                match open.and_then(|turn| turn["content"].as_array_mut()) {
                    Some(blocks) => blocks.push(block),
                    None => turns.push(json!({ "role": "user", "content": [block] })),
                }
            }
            Message::Assistant { text, calls } => {
                let mut content = Vec::new();
                if let Some(text) = text.as_deref().filter(|text| !text.is_empty()) {
                    content.push(json!({ "type": "text", "text": text }));
                }
                content.extend(calls.iter().map(
                    |call| json!({ "type": "tool_use", "id": call.id, "name": call.name, "input": call.arguments }),
                ));
                if !content.is_empty() {
                    turns.push(json!({ "role": "assistant", "content": content }));
                }
            }
        }
    }
    turns
}

pub async fn chat(
    link: &Link<'_>,
    api_key: &str,
    model: &str,
    system: &str,
    messages: &[Message],
    tools: &[Tool],
) -> AiResult<Answer> {
    let mut body = json!({
        "model": model,
        "system": [{ "type": "text", "text": system, "cache_control": { "type": "ephemeral" } }],
        "messages": turns(messages),
    });
    if !tools.is_empty() {
        let describe = |tool: &Tool| json!({ "name": tool.name, "description": tool.description, "input_schema": tool.parameters });
        body["tools"] = tools.iter().map(describe).collect();
    }
    let payload = post(link, api_key, body).await?;
    let calls = blocks(&payload)
        .iter()
        .filter(|block| block["type"] == "tool_use")
        .filter_map(|block| {
            let name = block["name"].as_str().filter(|name| !name.is_empty())?;
            let input = &block["input"];
            Some(ToolCall {
                id: block["id"].as_str().unwrap_or(name).to_owned(),
                name: name.to_owned(),
                arguments: if input.is_object() { input.clone() } else { json!({}) },
            })
        })
        .collect();
    let tokens = |name: &str| payload["usage"][name].as_i64().unwrap_or(0);
    Ok(Answer {
        text: Some(text_of(&payload)).filter(|text| !text.is_empty()),
        calls,
        total_tokens: tokens("input_tokens") + tokens("output_tokens"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_results_of_one_turn_are_sent_together() {
        let call = |id: &str| ToolCall { id: id.into(), name: "t".into(), arguments: json!({}) };
        let result = |id: &str| Message::Tool { call_id: id.into(), name: "t".into(), content: "ok".into() };
        let messages = [
            Message::User("hi".into()),
            Message::Assistant { text: None, calls: vec![call("1"), call("2")] },
            result("1"),
            result("2"),
        ];
        let turns = turns(&messages);
        assert_eq!(turns.len(), 3);
        assert_eq!(turns[2]["content"].as_array().unwrap().len(), 2);
    }
}
