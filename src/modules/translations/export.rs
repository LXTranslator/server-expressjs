//! Builds the documents a file is downloaded as.

use serde_json::{Map, Value, json};

use super::service::Entry;
use crate::core::errors::Result;
use crate::core::json_tree;
use crate::infrastructure::models::MASTER_LANG_CODE;
use crate::modules::export_formats::service::Format;

/// Writes `(key name, text, fingerprint)` rows in a format.
pub fn document<'a>(format: &Format, rows: impl Iterator<Item = (&'a str, &'a str, &'a str)>) -> Result<Value> {
    let leaves = rows.map(|(key_name, text, hash)| {
        let value = match &format.value_field {
            None => text.into(),
            Some(field) => {
                let mut leaf = Map::from_iter([(field.clone(), text.into())]);
                if let Some(field) = &format.hash_field {
                    leaf.insert(field.clone(), hash.into());
                }
                leaf.into()
            }
        };
        (key_name.to_owned(), value)
    });
    if format.nested { json_tree::expand(leaves) } else { Ok(json_tree::collect(leaves)) }
}

pub fn locale(entries: &[Entry], lang: &str, format: &Format) -> Result<Value> {
    let rows = entries.iter().filter_map(|entry| {
        let text =
            if lang == MASTER_LANG_CODE { &entry.key.original_text } else { &entry.translation(lang)?.translated_text };
        Some((entry.key.key_name.as_str(), text.as_str(), entry.key.text_hash.as_str()))
    });
    document(format, rows)
}

/// The master language, then every language that has at least one translation.
pub fn locales(entries: &[Entry]) -> Vec<String> {
    let mut found = vec![MASTER_LANG_CODE.to_owned()];
    for translation in entries.iter().flat_map(|entry| &entry.translations) {
        if !found.contains(&translation.lang_code) {
            found.push(translation.lang_code.clone());
        }
    }
    found
}

/// One document for each language, by file name.
pub fn all_locales(entries: &[Entry], format: &Format) -> Result<Vec<(String, Value)>> {
    locales(entries).into_iter().map(|lang| Ok((format!("{lang}.json"), locale(entries, &lang, format)?))).collect()
}

/// Translations made from an older master text.
pub fn stale(entries: &[Entry]) -> Vec<Value> {
    let found = entries.iter().flat_map(|entry| {
        entry.translations.iter().filter(|translation| entry.is_stale(translation)).map(|translation| {
            json!({
                "key_name": entry.key.key_name,
                "lang_code": translation.lang_code,
                "translated_with_hash": translation.source_hash,
                "current_hash": entry.key.text_hash,
            })
        })
    });
    found.collect()
}
