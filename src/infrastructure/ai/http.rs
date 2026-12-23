//! Sends one JSON request to a vendor and sorts out what went wrong.

use serde_json::Value;

use super::prompt::parse_reply;
use super::{AiResult, FailureKind, Link, ProviderError};

pub async fn post_json(
    link: &Link<'_>,
    label: &str,
    action: &str,
    url: &str,
    headers: &[(&'static str, String)],
    body: &Value,
) -> AiResult<Value> {
    let mut request = link.http.post(url).json(body);
    for (name, value) in headers {
        request = request.header(*name, value);
    }
    let failed = |kind| ProviderError::new(kind, format!("The {label} {action} could not be completed."));
    // The limit covers the wait for an answer to begin. A long answer may take longer to arrive.
    let response = tokio::time::timeout(link.timeout, request.send())
        .await
        .map_err(|_| failed(FailureKind::Timeout))?
        .map_err(|error| failed(if error.is_timeout() { FailureKind::Timeout } else { FailureKind::Network }))?;
    let status = response.status();
    if !status.is_success() {
        let code = status.as_u16();
        return Err(ProviderError::new(
            FailureKind::from_status(code),
            format!("{label} responded with status {code}."),
        ));
    }
    response.json().await.map_err(|_| {
        ProviderError::new(FailureKind::InvalidResponse, format!("{label} returned a body that was not valid JSON."))
    })
}

/// A router can answer 200 and carry the failure of the vendor behind it.
pub fn refuse_upstream_error(payload: &Value, label: &str) -> AiResult<()> {
    let error = &payload["error"];
    if error.is_null() || error == false {
        return Ok(());
    }
    let status = match &error["code"] {
        Value::String(text) => text.parse().ok(),
        other => other.as_u64(),
    };
    let kind = match status {
        Some(status) => FailureKind::from_status(status.try_into().unwrap_or(u16::MAX)),
        None => FailureKind::InvalidResponse,
    };
    Err(ProviderError::new(kind, format!("{label} reported an upstream failure.")))
}

pub fn read_translations(text: &str, expected: usize, label: &str) -> AiResult<Vec<String>> {
    parse_reply(text, expected).map_err(|error| {
        ProviderError::new(FailureKind::InvalidResponse, format!("{label} returned an unusable reply: {error}"))
    })
}
