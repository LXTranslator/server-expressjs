//! One JSON object per line. Errors go to stderr and everything else to stdout.

use std::sync::atomic::{AtomicU8, Ordering};

use serde_json::{Map, Value};

use super::time::now_json;

static ACTIVE_LEVEL: AtomicU8 = AtomicU8::new(3);

const REDACTED: [&str; 14] = [
    "password",
    "token",
    "authorization",
    "cookie",
    "apikey",
    "secret",
    "passphrase",
    "credential",
    "otp",
    "verifier",
    "recoverycode",
    "accesstoken",
    "refreshtoken",
    "confirmpassword",
];
const MAX_DEPTH: usize = 8;

pub fn set_level(name: &str) {
    let level = match name {
        "silent" => 0,
        "error" => 1,
        "warn" => 2,
        "debug" => 4,
        _ => 3,
    };
    ACTIVE_LEVEL.store(level, Ordering::Relaxed);
}

/// Removes credentials by field name, at any depth, before anything is written.
pub fn redact(value: &Value, depth: usize) -> Value {
    if depth > MAX_DEPTH {
        return "[truncated]".into();
    }
    match value {
        Value::Array(items) => items.iter().map(|item| redact(item, depth + 1)).collect(),
        Value::Object(fields) => fields
            .iter()
            .map(|(key, entry)| {
                let name: String = key.to_lowercase().chars().filter(char::is_ascii_lowercase).collect();
                let sensitive = REDACTED.iter().any(|field| name.contains(field));
                (key.clone(), if sensitive { "[redacted]".into() } else { redact(entry, depth + 1) })
            })
            .collect::<Map<_, _>>()
            .into(),
        other => other.clone(),
    }
}

pub fn write(level: u8, name: &str, message: &str, context: Value) {
    if level > ACTIVE_LEVEL.load(Ordering::Relaxed) {
        return;
    }
    let mut line = Map::new();
    line.insert("timestamp".into(), now_json());
    line.insert("level".into(), name.into());
    line.insert("message".into(), message.into());
    if let Value::Object(fields) = redact(&context, 0) {
        line.extend(fields);
    }
    let line = Value::Object(line);
    if level == 1 { eprintln!("{line}") } else { println!("{line}") }
}

#[macro_export]
macro_rules! error {
    ($message:expr $(, { $($context:tt)* })?) => {
        $crate::core::logger::write(1, "error", $message, serde_json::json!({ $($($context)*)? }))
    };
}

#[macro_export]
macro_rules! warn {
    ($message:expr $(, { $($context:tt)* })?) => {
        $crate::core::logger::write(2, "warn", $message, serde_json::json!({ $($($context)*)? }))
    };
}

#[macro_export]
macro_rules! info {
    ($message:expr $(, { $($context:tt)* })?) => {
        $crate::core::logger::write(3, "info", $message, serde_json::json!({ $($($context)*)? }))
    };
}

#[macro_export]
macro_rules! debug {
    ($message:expr $(, { $($context:tt)* })?) => {
        $crate::core::logger::write(4, "debug", $message, serde_json::json!({ $($($context)*)? }))
    };
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::redact;

    #[test]
    fn redacts_credentials_at_any_depth() {
        let input = json!({ "password_hash": "x", "a": [{ "apiKey": "y", "Access-Token": "z", "name": "kept" }] });
        assert_eq!(
            redact(&input, 0),
            json!({ "password_hash": "[redacted]", "a": [{ "apiKey": "[redacted]", "Access-Token": "[redacted]", "name": "kept" }] })
        );
    }
}
