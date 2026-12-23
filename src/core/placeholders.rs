//! Finds the parts of a text a translation must carry over unchanged.

use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;

use super::text::length;

/// Every style but braces, each tried at one position.
static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        &[
            r"^(?:%\([A-Za-z0-9_]{1,60}\)[a-zA-Z]",                               // %(name)s
            r"%(?:[0-9]{1,3}\$)?[-+0#']{0,4}[0-9]{0,4}(?:\.[0-9]{1,4})?[a-zA-Z]", // %s, %1$d
            r"</?[A-Za-z][A-Za-z0-9]{0,40}(?:\s[^<>]{0,200})?/?>",                // <b>, </a>
            r"</?[0-9]{1,3}\s*/?>",                                               // <0>
            r":[A-Za-z_][A-Za-z0-9_]{0,60})",                                     // :name
        ]
        .join("|"),
    )
    .expect("the placeholder pattern compiles")
});

/// Longest content of `{{ name }}`, of `{plain or ICU}`, and of a group inside an ICU one.
const DOUBLE_BRACE_MAX: usize = 200;
const BRACE_MAX: usize = 300;
const NESTED_MAX: usize = 120;

/// Length of plain text up to the next brace, or `None` when it runs past `max`.
fn plain_run(text: &str, max: usize) -> Option<usize> {
    let end = text.find(['{', '}'])?;
    (length(&text[..end]) <= max).then_some(end)
}

/// Length of the `{...}` or `{{...}}` that `text` starts with.
fn brace_length(text: &str) -> Option<usize> {
    if let Some(inner) = text.strip_prefix("{{")
        && let Some(end) = plain_run(inner, DOUBLE_BRACE_MAX)
        && inner[end..].starts_with("}}")
    {
        return Some(end + 4);
    }
    let (mut at, mut units) = (1, 0);
    loop {
        let rest = &text[at..];
        match rest.chars().next()? {
            '}' => return Some(at + 1),
            _ if units >= BRACE_MAX => return None,
            '{' => {
                let end = plain_run(&rest[1..], NESTED_MAX)?;
                if !rest[1 + end..].starts_with('}') {
                    return None;
                }
                at += end + 2;
                units += 1;
            }
            other => {
                at += other.len_utf8();
                units += other.len_utf16();
            }
        }
    }
}

#[derive(Debug, Serialize, PartialEq, Clone)]
pub struct Mismatch {
    pub token: String,
    pub expected: usize,
    pub found: usize,
}

pub struct Comparison {
    pub missing: Vec<Mismatch>,
    pub unexpected: Vec<Mismatch>,
}

pub fn extract(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut at = 0;
    while let Some(step) = text[at..].find(['{', '%', '<', ':']) {
        at += step;
        let rest = &text[at..];
        let found = match rest.as_bytes()[0] {
            b'{' => brace_length(rest),
            // `10:30` and `https://` hold no `:name`; one must follow a space.
            b':' if !text[..at].chars().next_back().is_none_or(char::is_whitespace) => None,
            _ => PATTERN.find(rest).map(|found| found.end()),
        };
        if let Some(size) = found {
            tokens.push(rest[..size].to_owned());
        }
        at += found.unwrap_or(1);
    }
    tokens
}

/// Counts each token, in order of first appearance.
fn count(tokens: Vec<String>) -> Vec<(String, usize)> {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for token in tokens {
        match counts.iter_mut().find(|(known, _)| *known == token) {
            Some((_, total)) => *total += 1,
            None => counts.push((token, 1)),
        }
    }
    counts
}

fn total(counts: &[(String, usize)], token: &str) -> usize {
    counts.iter().find(|(known, _)| known == token).map_or(0, |(_, total)| *total)
}

pub fn compare(master: &str, translated: &str) -> Comparison {
    let master = count(extract(master));
    let translated = count(extract(translated));
    let missing = master
        .iter()
        .map(|(token, expected)| Mismatch {
            token: token.clone(),
            expected: *expected,
            found: total(&translated, token),
        })
        .filter(|entry| entry.found < entry.expected)
        .collect();
    let unexpected = translated
        .iter()
        .map(|(token, found)| Mismatch { token: token.clone(), expected: total(&master, token), found: *found })
        .filter(|entry| entry.found > entry.expected)
        .collect();
    Comparison { missing, unexpected }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_every_supported_style() {
        for (text, expected) in [
            ("Hi {{ name }} and {count}", vec!["{{ name }}", "{count}"]),
            ("{n, plural, one {# item} other {# items}}", vec!["{n, plural, one {# item} other {# items}}"]),
            ("%s %1$d %(user)s 100%%", vec!["%s", "%1$d", "%(user)s"]),
            ("<b>x</b> <a href=\"y\">z</a> <0>t</0>", vec!["<b>", "</b>", "<a href=\"y\">", "</a>", "<0>", "</0>"]),
            ("Hello :name at 10:30", vec![":name"]),
            ("nothing here", vec![]),
            ("{{a}", vec!["{a}"]),
            ("{} {a{b}c} {a{b{c}}}", vec!["{}", "{a{b}c}", "{b{c}}"]),
        ] {
            assert_eq!(extract(text), expected, "{text}");
        }
    }

    #[test]
    fn reports_missing_and_unexpected_tokens_by_count() {
        let result = compare("{a} {a} {b}", "{a} {c}");
        assert_eq!(result.missing.iter().map(|m| m.token.as_str()).collect::<Vec<_>>(), ["{a}", "{b}"]);
        assert_eq!(result.unexpected, [Mismatch { token: "{c}".into(), expected: 0, found: 1 }]);
    }

    #[test]
    fn stays_fast_on_hostile_input() {
        let started = std::time::Instant::now();
        extract(&"{".repeat(5000));
        extract(&"<a ".repeat(3000));
        assert!(started.elapsed().as_secs() < 5);
    }
}
