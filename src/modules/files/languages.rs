//! Reads locale codes such as `en_us`.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::core::validate::{Issues, List, Rule, Text, text};

static CODE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("^[a-z]{2,8}(_[a-z0-9]{2,8})?$").expect("the locale pattern compiles"));

pub fn rule() -> Text {
    text().lowercase().matches(&CODE, "Use a locale code such as en_us, th_th or nds_de.")
}

pub fn to_add() -> List<Text> {
    List {
        item: rule(),
        min: (1, "Select at least one language to add."),
        max: (50, "Add 50 languages or fewer at a time."),
    }
}

/// The target languages of an upload: a repeated field, a JSON array, or text split by commas.
pub struct Targets;

impl Rule for Targets {
    type Output = Vec<String>;

    fn read(&self, path: &str, value: Option<&Value>, issues: &mut Issues) -> Vec<String> {
        let list = match value {
            Some(Value::String(raw)) => match serde_json::from_str(raw.trim()) {
                Ok(list @ Value::Array(_)) => list,
                _ => raw.trim().split(',').collect(),
            },
            Some(list @ Value::Array(_)) => list.clone(),
            _ => {
                issues.add(path, "Invalid input");
                return Vec::new();
            }
        };
        let rule = List {
            item: rule(),
            min: (1, "Select at least one target language."),
            max: (50, "Select 50 target languages or fewer."),
        };
        rule.read(path, Some(&list), issues)
    }
}

/// Drops repeated codes and keeps the order.
pub fn unique(codes: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for code in codes {
        if !kept.contains(&code) {
            kept.push(code);
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_targets_take_three_forms() {
        for value in ["th_th, JA_jp", "[\"th_th\",\"ja_jp\"]"]
            .map(Value::from)
            .into_iter()
            .chain([serde_json::json!(["th_th", "ja_jp"])])
        {
            let codes = Targets.read("target_langs", Some(&value), &mut Issues::default());
            assert_eq!(codes, ["th_th", "ja_jp"], "{value}");
        }
    }
}
