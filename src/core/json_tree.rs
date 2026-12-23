//! Turns a nested translation file into flat `a.b.c` keys, and back.

use serde_json::{Map, Value};

use super::errors::{AppError, Result};

const SEPARATOR: char = '.';

#[derive(Debug, Clone, PartialEq)]
pub struct Leaf {
    pub key_name: String,
    pub original_text: String,
}

/// Names that would reach an object's prototype in the JavaScript that reads an export.
fn assert_safe(segment: &str) -> Result<()> {
    if matches!(segment, "__proto__" | "constructor" | "prototype") {
        return Err(AppError::bad_request(format!("The key segment \"{segment}\" is not allowed.")));
    }
    Ok(())
}

/// Text of a scalar as a browser would print it, so `1.0` is `1`.
fn scalar_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) if number.is_f64() => {
            ryu_js::Buffer::new().format(number.as_f64().unwrap_or_default()).to_owned()
        }
        other => other.to_string(),
    }
}

pub fn flatten(source: &Value, max_depth: usize, max_keys: usize) -> Result<Vec<Leaf>> {
    fn walk(
        node: &Map<String, Value>,
        trail: &str,
        depth: usize,
        limits: (usize, usize),
        leaves: &mut Vec<Leaf>,
    ) -> Result<()> {
        if depth > limits.0 {
            return Err(AppError::bad_request(format!("The translation file nests deeper than {} levels.", limits.0)));
        }
        for (key, value) in node {
            assert_safe(key)?;
            if key.is_empty() {
                return Err(AppError::bad_request("The translation file contains an empty key name."));
            }
            let path = if trail.is_empty() { key.clone() } else { format!("{trail}{SEPARATOR}{key}") };
            match value {
                Value::Object(child) => walk(child, &path, depth + 1, limits, leaves)?,
                Value::Null => {}
                Value::Array(_) => {
                    return Err(AppError::bad_request(format!(
                        "The key \"{path}\" holds an array, which is not translatable."
                    )));
                }
                _ if leaves.len() >= limits.1 => {
                    return Err(AppError::bad_request(format!(
                        "The translation file holds more than {} translatable keys.",
                        limits.1
                    )));
                }
                scalar => leaves.push(Leaf { key_name: path, original_text: scalar_text(scalar) }),
            }
        }
        Ok(())
    }

    let Value::Object(root) = source else {
        return Err(AppError::bad_request("The translation file must contain a JSON object at its root."));
    };
    let mut leaves = Vec::new();
    walk(root, "", 1, (max_depth, max_keys), &mut leaves)?;
    if leaves.is_empty() {
        return Err(AppError::bad_request("The translation file contains no translatable text."));
    }
    Ok(leaves)
}

/// Rebuilds the nested object. A later key wins where two of them claim one place.
pub fn expand(entries: impl IntoIterator<Item = (String, Value)>) -> Result<Value> {
    let mut root = Map::new();
    for (key_name, value) in entries {
        let mut cursor = &mut root;
        let mut segments = key_name.split(SEPARATOR).peekable();
        while let Some(segment) = segments.next() {
            assert_safe(segment)?;
            if segments.peek().is_none() {
                cursor.insert(segment.to_owned(), value);
                break;
            }
            let next = cursor.entry(segment).or_insert_with(|| Value::Object(Map::new()));
            if !next.is_object() {
                *next = Value::Object(Map::new());
            }
            cursor = next.as_object_mut().expect("just made an object");
        }
    }
    Ok(Value::Object(numbers_first(root)))
}

/// Keeps each dotted key as one name. A name an export may not hold is left out.
pub fn collect(entries: impl IntoIterator<Item = (String, Value)>) -> Value {
    let safe = entries.into_iter().filter(|(key_name, _)| assert_safe(key_name).is_ok());
    Value::Object(numbers_first(safe.collect()))
}

/// Puts whole number names first and in order, as every JavaScript reader does. It keeps
/// an exported file identical line for line to one exported before.
fn numbers_first(map: Map<String, Value>) -> Map<String, Value> {
    let mut entries: Vec<(Option<u32>, String, Value)> = map
        .into_iter()
        .map(|(key, value)| {
            let index = key.parse::<u32>().ok().filter(|number| number.to_string() == key);
            let value = match value {
                Value::Object(child) => Value::Object(numbers_first(child)),
                other => other,
            };
            (index, key, value)
        })
        .collect();
    entries.sort_by_key(|(index, ..)| index.map_or((1, 0), |number| (0, number)));
    entries.into_iter().map(|(_, key, value)| (key, value)).collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn flattens_and_expands_back() {
        let source = json!({ "a": { "b": "x", "n": 1.0, "f": 0.1, "t": true, "skip": null }, "c": "y" });
        let leaves = flatten(&source, 20, 100).unwrap();
        let pairs: Vec<_> = leaves.iter().map(|l| (l.key_name.as_str(), l.original_text.as_str())).collect();
        assert_eq!(pairs, [("a.b", "x"), ("a.n", "1"), ("a.f", "0.1"), ("a.t", "true"), ("c", "y")]);
        let back = expand(leaves.into_iter().map(|l| (l.key_name, l.original_text.into()))).unwrap();
        assert_eq!(back, json!({ "a": { "b": "x", "n": "1", "f": "0.1", "t": "true" }, "c": "y" }));
    }

    #[test]
    fn refuses_what_cannot_be_translated() {
        for bad in [
            json!([]),
            json!("x"),
            json!({}),
            json!({ "a": null }),
            json!({ "a": [1] }),
            json!({ "": "x" }),
            json!({ "__proto__": "x" }),
            json!({ "a": { "constructor": "x" } }),
        ] {
            assert!(flatten(&bad, 20, 100).is_err(), "{bad}");
        }
        assert!(flatten(&json!({ "a": { "b": { "c": "x" } } }), 2, 100).is_err());
        assert!(flatten(&json!({ "a": "1", "b": "2" }), 20, 1).is_err());
        assert!(expand([("a.__proto__.b".to_owned(), json!("x"))]).is_err());
    }

    #[test]
    fn number_names_are_ordered_as_numbers() {
        let tree = expand([("z", "1"), ("10", "2"), ("2", "3")].map(|(k, v)| (k.to_owned(), json!(v)))).unwrap();
        assert_eq!(tree.to_string(), r#"{"2":"3","10":"2","z":"1"}"#);
    }
}
