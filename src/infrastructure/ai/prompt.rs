//! The translation prompt, and how a reply to it is read.

const SYSTEM: &str = include_str!("translate.txt");

pub fn system(source: &str, target: &str) -> String {
    SYSTEM.trim_end().replace("{{SOURCE}}", source).replace("{{TARGET}}", target)
}

pub fn user(texts: &[String]) -> String {
    serde_json::to_string(texts).expect("text is always valid JSON")
}

/// Reads a JSON array of `expected` strings, with or without a code fence around it.
pub fn parse_reply(raw: &str, expected: usize) -> Result<Vec<String>, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("The provider returned an empty reply.".into());
    }
    let mut text = raw;
    if let Some(rest) = text.strip_prefix("```") {
        text = match rest.get(..4) {
            Some(tag) if tag.eq_ignore_ascii_case("json") => &rest[4..],
            _ => rest,
        };
    }
    let text = text.strip_suffix("```").unwrap_or(text);
    let parsed: serde_json::Value =
        serde_json::from_str(text).map_err(|_| "The provider reply was not valid JSON.".to_owned())?;
    let items = parsed.as_array().ok_or("The provider reply was not a JSON array.")?;
    if items.len() != expected {
        return Err(format!("The provider returned {} items but {expected} were requested.", items.len()));
    }
    items
        .iter()
        .map(|item| item.as_str().map(str::to_owned))
        .collect::<Option<_>>()
        .ok_or_else(|| "The provider reply contained a non string item.".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_plain_and_fenced_arrays_only() {
        for good in [r#"["a","b"]"#, "```json\n[\"a\",\"b\"]\n```", "```\n[\"a\",\"b\"]```"] {
            assert_eq!(parse_reply(good, 2).unwrap(), ["a", "b"], "{good}");
        }
        for bad in ["", "Sure!", r#"{"a":1}"#, r#"["a"]"#, r#"["a",1]"#] {
            assert!(parse_reply(bad, 2).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_prompt_names_both_locales() {
        let prompt = system("en_us", "th_th");
        assert!(prompt.contains("from the locale \"en_us\" to the locale \"th_th\""));
        assert!(prompt.contains("{{count}}"));
    }
}
