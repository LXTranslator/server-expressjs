//! The chat completions dialect, spoken by OpenAI and OpenRouter.

use serde_json::{Value, json};

use super::http::{post_json, read_translations, refuse_upstream_error};
use super::{AiResult, Answer, FailureKind, Link, Message, ProviderError, Tool, ToolCall};

pub struct Vendor {
    label: &'static str,
    base: &'static str,
    /// Identifies this application to the vendor.
    title: Option<&'static str>,
    /// Asks for a JSON object, which then wraps the array of translations.
    json_object: bool,
    /// Marks the system prompt as worth caching.
    cache_system: bool,
}

pub static OPENAI: Vendor =
    Vendor { label: "OpenAI", base: "https://api.openai.com/v1", title: None, json_object: true, cache_system: false };

pub static OPENROUTER: Vendor = Vendor {
    label: "OpenRouter",
    base: "https://openrouter.ai/api/v1",
    title: Some("LXTranslator"),
    json_object: false,
    cache_system: true,
};

impl Vendor {
    async fn post(&self, link: &Link<'_>, api_key: &str, path: &str, action: &str, body: &Value) -> AiResult<Value> {
        let mut headers = vec![("authorization", format!("Bearer {api_key}"))];
        headers.extend(self.title.map(|title| ("x-title", title.to_owned())));
        post_json(link, self.label, action, &format!("{}{path}", self.base), &headers, body).await
    }
}

pub async fn translate(
    vendor: &Vendor,
    link: &Link<'_>,
    api_key: &str,
    model: &str,
    system: &str,
    user: &str,
    expected: usize,
) -> AiResult<Vec<String>> {
    let mut body = json!({
        "model": model,
        "messages": [{ "role": "system", "content": system }, { "role": "user", "content": user }],
    });
    if vendor.json_object {
        body["response_format"] = json!({ "type": "json_object" });
    }
    let payload = vendor.post(link, api_key, "/chat/completions", "request", &body).await?;
    refuse_upstream_error(&payload, vendor.label)?;
    let content = payload["choices"][0]["message"]["content"].as_str().unwrap_or_default();
    read_translations(&unwrap_object(content), expected, vendor.label)
}

/// Takes the array out of `{"translations": [...]}`. Anything else is returned as it is.
fn unwrap_object(content: &str) -> String {
    match serde_json::from_str::<Value>(content) {
        Ok(Value::Object(object)) => object.get("translations").map_or_else(String::new, Value::to_string),
        _ => content.to_owned(),
    }
}

fn message_json(message: &Message) -> Value {
    match message {
        Message::User(text) => json!({ "role": "user", "content": text }),
        Message::Tool { call_id, content, .. } => {
            json!({ "role": "tool", "tool_call_id": call_id, "content": content })
        }
        Message::Assistant { text, calls } if calls.is_empty() => {
            json!({ "role": "assistant", "content": text.as_deref().unwrap_or_default() })
        }
        Message::Assistant { text, calls } => {
            let calls: Vec<Value> = calls
                .iter()
                .map(|call| {
                    let function = json!({ "name": call.name, "arguments": call.arguments.to_string() });
                    json!({ "id": call.id, "type": "function", "function": function })
                })
                .collect();
            json!({ "role": "assistant", "content": text, "tool_calls": calls })
        }
    }
}

fn read_calls(message: &Value) -> Vec<ToolCall> {
    let calls = message["tool_calls"].as_array().map(Vec::as_slice).unwrap_or_default();
    calls
        .iter()
        .filter_map(|call| {
            let name = call["function"]["name"].as_str().filter(|name| !name.is_empty())?;
            let arguments = call["function"]["arguments"].as_str().and_then(|raw| serde_json::from_str(raw).ok());
            Some(ToolCall {
                id: call["id"].as_str().unwrap_or(name).to_owned(),
                name: name.to_owned(),
                arguments: arguments.filter(Value::is_object).unwrap_or_else(|| json!({})),
            })
        })
        .collect()
}

pub async fn chat(
    vendor: &Vendor,
    link: &Link<'_>,
    api_key: &str,
    model: &str,
    system: &str,
    messages: &[Message],
    tools: &[Tool],
) -> AiResult<Answer> {
    let system = if vendor.cache_system {
        json!([{ "type": "text", "text": system, "cache_control": { "type": "ephemeral" } }])
    } else {
        system.into()
    };
    let mut turns = vec![json!({ "role": "system", "content": system })];
    turns.extend(messages.iter().map(message_json));
    let mut body = json!({ "model": model, "messages": turns });
    if !tools.is_empty() {
        let describe = |tool: &Tool| {
            let function = json!({ "name": tool.name, "description": tool.description, "parameters": tool.parameters });
            json!({ "type": "function", "function": function })
        };
        body["tools"] = tools.iter().map(describe).collect();
    }
    let payload = vendor.post(link, api_key, "/chat/completions", "request", &body).await?;
    refuse_upstream_error(&payload, vendor.label)?;
    let message = &payload["choices"][0]["message"];
    if message.is_null() {
        let text = format!("{} returned no message.", vendor.label);
        return Err(ProviderError::new(FailureKind::InvalidResponse, text));
    }
    Ok(Answer {
        text: message["content"].as_str().filter(|text| !text.is_empty()).map(str::to_owned),
        calls: read_calls(message),
        total_tokens: payload["usage"]["total_tokens"].as_i64().unwrap_or(0),
    })
}

pub async fn embed(vendor: &Vendor, link: &Link<'_>, api_key: &str, model: &str, input: &str) -> AiResult<Vec<f64>> {
    let body = json!({ "model": model, "input": input });
    let payload = vendor.post(link, api_key, "/embeddings", "embedding request", &body).await?;
    let vector: Option<Vec<f64>> =
        payload["data"][0]["embedding"].as_array().and_then(|items| items.iter().map(Value::as_f64).collect());
    vector.filter(|vector| !vector.is_empty()).ok_or_else(|| {
        ProviderError::new(FailureKind::InvalidResponse, format!("{} returned no usable embedding.", vendor.label))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrapped_array_is_unwrapped() {
        assert_eq!(unwrap_object(r#"{"translations":["a"]}"#), r#"["a"]"#);
        assert_eq!(unwrap_object(r#"["a"]"#), r#"["a"]"#);
        assert_eq!(unwrap_object(r#"{"other":1}"#), "");
    }

    #[test]
    fn tool_calls_survive_unreadable_arguments() {
        let message = json!({ "tool_calls": [
            { "id": "1", "function": { "name": "a", "arguments": "{\"x\":1}" } },
            { "function": { "name": "b", "arguments": "nonsense" } },
            { "id": "3", "function": {} },
        ] });
        let calls = read_calls(&message);
        assert_eq!(calls.len(), 2);
        assert_eq!((&calls[0].arguments, &calls[1].arguments), (&json!({ "x": 1 }), &json!({})));
        assert_eq!(calls[1].id, "b");
    }
}
