//! Reads a request body or query field by field and collects every problem it finds.
//!
//! ```ignore
//! let mut fields = Fields::body(input)?;
//! let input = Login { identifier: fields.required("identifier", &identifier_rule()), .. };
//! fields.finish()?;
//! ```
//!
//! A field that fails gives its default value, so nothing may use the result before
//! [`Fields::finish`] has returned. Fields nobody read are refused by name.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use super::errors::{AppError, Result};
use super::text::length;

#[derive(Default)]
pub struct Issues {
    list: Vec<Value>,
    /// Set by a value of the wrong type, after which rules across fields mean nothing.
    wrong_type: bool,
}

impl Issues {
    pub fn add(&mut self, path: &str, message: impl Into<String>) {
        self.list.push(json!({ "field": path, "message": message.into() }));
    }

    fn wrong_type(&mut self, path: &str, expected: &str, value: Option<&Value>) {
        self.wrong_type = true;
        self.add(path, format!("Invalid input: expected {expected}, received {}", type_name(value)));
    }
}

fn type_name(value: Option<&Value>) -> &'static str {
    match value {
        None => "undefined",
        Some(Value::Null) => "null",
        Some(Value::Bool(_)) => "boolean",
        Some(Value::Number(_)) => "number",
        Some(Value::String(_)) => "string",
        Some(Value::Array(_)) => "array",
        Some(Value::Object(_)) => "object",
    }
}

/// How one value is read. `value` is `None` when the field is missing.
pub trait Rule {
    type Output: Default;
    fn read(&self, path: &str, value: Option<&Value>, issues: &mut Issues) -> Self::Output;
}

type Check = Box<dyn Fn(&str) -> Option<String> + Send + Sync>;

#[derive(Default)]
pub struct Text {
    trim: bool,
    lowercase: bool,
    checks: Vec<Check>,
}

/// Text taken exactly as sent.
pub fn raw_text() -> Text {
    Text::default()
}

/// Text with the space around it removed.
pub fn text() -> Text {
    Text { trim: true, ..Text::default() }
}

impl Text {
    pub fn lowercase(mut self) -> Self {
        self.lowercase = true;
        self
    }

    pub fn check(mut self, valid: impl Fn(&str) -> bool + Send + Sync + 'static, message: &str) -> Self {
        let message = message.to_owned();
        self.checks.push(Box::new(move |value| (!valid(value)).then(|| message.clone())));
        self
    }

    pub fn min(self, min: usize, message: &str) -> Self {
        self.check(move |value| length(value) >= min, message)
    }

    pub fn max(self, max: usize) -> Self {
        self.max_or(max, &format!("Too big: expected string to have <={max} characters"))
    }

    pub fn max_or(self, max: usize, message: &str) -> Self {
        self.check(move |value| length(value) <= max, message)
    }

    pub fn matches(self, pattern: &'static LazyLock<Regex>, message: &str) -> Self {
        self.check(|value| pattern.is_match(value), message)
    }
}

impl Rule for Text {
    type Output = String;

    fn read(&self, path: &str, value: Option<&Value>, issues: &mut Issues) -> String {
        let Some(Value::String(raw)) = value else {
            issues.wrong_type(path, "string", value);
            return String::new();
        };
        let mut text =
            if self.trim { raw.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}') } else { raw }.to_owned();
        if self.lowercase {
            text = text.to_lowercase();
        }
        for message in self.checks.iter().filter_map(|check| check(&text)) {
            issues.add(path, message);
        }
        text
    }
}

static UUID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new("(?i)^([0-9a-f]{8}-[0-9a-f]{4}-[1-8][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}|00000000-0000-0000-0000-000000000000|ffffffff-ffff-ffff-ffff-ffffffffffff)$")
        .expect("the identifier pattern compiles")
});

pub fn uuid() -> Text {
    uuid_or("Invalid UUID")
}

pub fn uuid_or(message: &str) -> Text {
    raw_text().matches(&UUID, message)
}

pub fn email() -> Text {
    static EMAIL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[^\s@]+@[^\s@]+\.[^\s@]{2,}$").expect("the address pattern compiles"));
    text().lowercase().max_or(254, "The email address is too long.").matches(&EMAIL, "Enter a valid email address.")
}

pub fn url() -> Text {
    text().check(|value| url::Url::parse(value).is_ok(), "Enter a valid URL.").max(255)
}

pub struct Integer {
    min: i64,
    max: i64,
    /// Query values arrive as text.
    from_text: bool,
}

pub fn integer(min: i64, max: i64) -> Integer {
    Integer { min, max, from_text: false }
}

pub fn query_integer(min: i64, max: i64) -> Integer {
    Integer { min, max, from_text: true }
}

impl Rule for Integer {
    type Output = i64;

    fn read(&self, path: &str, value: Option<&Value>, issues: &mut Issues) -> i64 {
        let number = match value {
            Some(Value::Number(number)) => number.as_f64(),
            Some(Value::String(raw)) if self.from_text => {
                let raw = raw.trim();
                if raw.is_empty() { Some(0.0) } else { raw.parse().ok().filter(|n: &f64| n.is_finite()) }
            }
            _ => None,
        };
        let Some(number) = number else {
            if self.from_text {
                issues.wrong_type = true;
                issues.add(path, "Invalid input: expected number, received NaN");
            } else {
                issues.wrong_type(path, "number", value);
            }
            return 0;
        };
        if number.fract() != 0.0 {
            issues.wrong_type = true;
            issues.add(path, "Invalid input: expected int, received number");
        } else if number < self.min as f64 {
            issues.add(path, format!("Too small: expected number to be >={}", self.min));
        } else if number > self.max as f64 {
            issues.add(path, format!("Too big: expected number to be <={}", self.max));
        }
        number as i64
    }
}

pub struct Boolean;

impl Rule for Boolean {
    type Output = bool;

    fn read(&self, path: &str, value: Option<&Value>, issues: &mut Issues) -> bool {
        value.and_then(Value::as_bool).unwrap_or_else(|| {
            issues.wrong_type(path, "boolean", value);
            false
        })
    }
}

pub struct OneOf(pub &'static [&'static str]);

impl Rule for OneOf {
    type Output = String;

    fn read(&self, path: &str, value: Option<&Value>, issues: &mut Issues) -> String {
        match value.and_then(Value::as_str) {
            Some(text) if self.0.contains(&text) => text.to_owned(),
            _ => {
                issues.wrong_type = true;
                let options: Vec<String> = self.0.iter().map(|option| format!("\"{option}\"")).collect();
                issues.add(path, format!("Invalid option: expected one of {}", options.join("|")));
                String::new()
            }
        }
    }
}

pub struct List<R> {
    pub item: R,
    pub min: (usize, &'static str),
    pub max: (usize, &'static str),
}

impl<R: Rule> Rule for List<R> {
    type Output = Vec<R::Output>;

    fn read(&self, path: &str, value: Option<&Value>, issues: &mut Issues) -> Self::Output {
        let Some(Value::Array(items)) = value else {
            issues.wrong_type(path, "array", value);
            return Vec::new();
        };
        let output = items
            .iter()
            .enumerate()
            .map(|(index, item)| self.item.read(&format!("{path}.{index}"), Some(item), issues))
            .collect();
        if items.len() < self.min.0 {
            issues.add(path, self.min.1);
        }
        if items.len() > self.max.0 {
            issues.add(path, self.max.1);
        }
        output
    }
}

/// Accepts `null` as a value of its own.
pub struct Nullable<R>(pub R);

impl<R: Rule> Rule for Nullable<R> {
    type Output = Option<R::Output>;

    fn read(&self, path: &str, value: Option<&Value>, issues: &mut Issues) -> Self::Output {
        match value {
            Some(Value::Null) => None,
            other => Some(self.0.read(path, other, issues)),
        }
    }
}

pub struct Fields<'a> {
    values: &'a Map<String, Value>,
    read: Vec<&'static str>,
    issues: Issues,
    closed: bool,
    source: &'static str,
}

impl<'a> Fields<'a> {
    pub fn body(input: Option<&'a Value>) -> Result<Self> {
        Self::new(input, "body")
    }

    pub fn query(input: &'a Value) -> Result<Self> {
        Self::new(Some(input), "query")
    }

    /// What a model sent for one of the assistant's tools.
    pub fn arguments(input: &'a Value) -> Result<Self> {
        Self::new(Some(input), "arguments")
    }

    fn new(input: Option<&'a Value>, source: &'static str) -> Result<Self> {
        match input {
            Some(Value::Object(values)) => {
                Ok(Self { values, read: Vec::new(), issues: Issues::default(), closed: false, source })
            }
            other => {
                let mut issues = Issues::default();
                issues.wrong_type(source, "object", other);
                Err(failure(issues))
            }
        }
    }

    pub fn required<R: Rule>(&mut self, name: &'static str, rule: &R) -> R::Output {
        self.read.push(name);
        rule.read(name, self.values.get(name), &mut self.issues)
    }

    pub fn optional<R: Rule>(&mut self, name: &'static str, rule: &R) -> Option<R::Output> {
        self.read.push(name);
        let value = self.values.get(name)?;
        Some(rule.read(name, Some(value), &mut self.issues))
    }

    /// Refuses every field that was sent and never read.
    fn close(&mut self) {
        if std::mem::replace(&mut self.closed, true) {
            return;
        }
        let unknown: Vec<String> = self
            .values
            .keys()
            .filter(|key| !self.read.contains(&key.as_str()))
            .map(|key| format!("\"{key}\""))
            .collect();
        if !unknown.is_empty() {
            let plural = if unknown.len() == 1 { "" } else { "s" };
            self.issues.add(self.source, format!("Unrecognized key{plural}: {}", unknown.join(", ")));
        }
    }

    /// A rule across fields. Call it after every field has been read.
    pub fn ensure(&mut self, valid: bool, field: Option<&str>, message: &str) {
        self.close();
        if !valid && !self.issues.wrong_type {
            self.issues.add(field.unwrap_or(self.source), message);
        }
    }

    pub fn finish(mut self) -> Result<()> {
        self.close();
        if self.issues.list.is_empty() { Ok(()) } else { Err(failure(self.issues)) }
    }
}

fn failure(issues: Issues) -> AppError {
    let mut error = AppError::validation("The submitted data failed validation.");
    error.details = Some(issues.list.into());
    error
}

#[cfg(test)]
mod tests {
    use super::*;

    fn messages(result: Result<()>) -> Vec<(String, String)> {
        let details = result.unwrap_err().details.unwrap();
        let read = |entry: &Value, name: &str| entry[name].as_str().unwrap().to_owned();
        details.as_array().unwrap().iter().map(|entry| (read(entry, "field"), read(entry, "message"))).collect()
    }

    #[test]
    fn collects_every_problem_in_order() {
        let input = json!({ "a": "x", "n": 0, "z": 1, "y": 2 });
        let mut fields = Fields::body(Some(&input)).unwrap();
        fields.required("a", &text().min(3, "short").check(|_| false, "odd"));
        fields.optional("n", &integer(1, 5));
        fields.optional("absent", &Boolean);
        fields.ensure(false, Some("a"), "across");
        let found = messages(fields.finish());
        let expected = [
            ("a", "short"),
            ("a", "odd"),
            ("n", "Too small: expected number to be >=1"),
            ("body", "Unrecognized keys: \"z\", \"y\""),
            ("a", "across"),
        ];
        assert_eq!(found, expected.map(|(field, message)| (field.to_owned(), message.to_owned())));
    }

    #[test]
    fn a_wrong_type_stops_rules_across_fields() {
        let input = json!({ "a": 5 });
        let mut fields = Fields::body(Some(&input)).unwrap();
        fields.required("a", &text());
        fields.required("b", &text());
        fields.ensure(false, None, "across");
        let found: Vec<_> = messages(fields.finish()).into_iter().map(|(_, message)| message).collect();
        assert_eq!(
            found,
            ["Invalid input: expected string, received number", "Invalid input: expected string, received undefined"]
        );
    }

    #[test]
    fn query_numbers_come_from_text() {
        for (raw, valid) in [("5", true), ("", false), ("abc", false), ("5.5", false), ("501", false)] {
            let input = json!({ "limit": raw });
            let mut fields = Fields::query(&input).unwrap();
            fields.optional("limit", &query_integer(1, 500));
            assert_eq!(fields.finish().is_ok(), valid, "{raw:?}");
        }
    }

    #[test]
    fn refuses_a_body_that_is_not_an_object() {
        for bad in [None, Some(json!([])), Some(json!(null)), Some(json!("x"))] {
            assert!(Fields::body(bad.as_ref()).is_err());
        }
    }
}
