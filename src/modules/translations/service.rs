//! Reads and edits the keys and translations of one file.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::{consistency, export};
use crate::core::errors::{AppError, Result};
use crate::core::{text_hash, zip};
use crate::infrastructure::db::{Field, Id, Model, update};
use crate::infrastructure::models::{File, MASTER_LANG_CODE, Translation, TranslationKey};
use crate::modules::export_formats::service::Format;
use crate::state::State;
use crate::vals;

/// A key with its translations.
pub struct Entry {
    pub key: TranslationKey,
    pub translations: Vec<Translation>,
}

impl Entry {
    pub fn translation(&self, lang: &str) -> Option<&Translation> {
        self.translations.iter().find(|translation| translation.lang_code == lang)
    }

    /// The master text changed after the translation was made.
    pub fn is_stale(&self, translation: &Translation) -> bool {
        translation.source_hash.as_ref().is_some_and(|hash| *hash != self.key.text_hash)
    }

    fn public(&self) -> Value {
        self.key.public(Some(self.translations.iter().map(Translation::public).collect()))
    }
}

/// Every key of a file, by name.
pub async fn load(app: &State, file_id: Id) -> Result<Vec<Entry>> {
    let keys = TranslationKey::find(&app.db, "WHERE file_id = ? ORDER BY key_name ASC", vals![file_id]).await?;
    let rest = "WHERE translation_key_id IN (SELECT id FROM translation_keys WHERE file_id = ?) ORDER BY lang_code ASC";
    let mut by_key: HashMap<Id, Vec<Translation>> = HashMap::new();
    for translation in Translation::find(&app.db, rest, vals![file_id]).await? {
        by_key.entry(translation.translation_key_id).or_default().push(translation);
    }
    let entries =
        keys.into_iter().map(|key| Entry { translations: by_key.remove(&key.id).unwrap_or_default(), key }).collect();
    Ok(entries)
}

pub async fn editor(app: &State, file: &File) -> Result<Value> {
    let entries = load(app, file.id).await?;
    Ok(json!({
        "file": file.public(),
        "master_lang_code": MASTER_LANG_CODE,
        "available_locales": export::locales(&entries),
        "stale_translations": export::stale(&entries),
        "keys": entries.iter().map(Entry::public).collect::<Vec<_>>(),
    }))
}

/// Saves a translation a person wrote, which a later run then leaves alone.
pub async fn edit_translation(app: &State, file_id: Id, id: &str, text: String) -> Result<Value> {
    let missing = || AppError::not_found("That translation does not exist on this file.");
    let id = Id::parse_str(id).map_err(|_| missing())?;
    let find = || Translation::first(&app.db, "WHERE id = ?", vals![id]);
    let translation = find().await?.ok_or_else(missing)?;
    let key =
        TranslationKey::first(&app.db, "WHERE id = ? AND file_id = ?", vals![translation.translation_key_id, file_id])
            .await?
            .ok_or_else(missing)?;
    let changes =
        vec![("translated_text", text.to_val()), ("is_manual", true.to_val()), ("source_hash", key.text_hash.to_val())];
    update(&app.db, Translation::TABLE, changes, "WHERE id = ?", vals![id]).await?;
    crate::info!("Translation edited manually.", { "translation_id": id, "file_id": file_id });
    Ok(find().await?.ok_or_else(missing)?.public())
}

/// Changes the English text of a key and names the languages this leaves out of date.
pub async fn edit_master(app: &State, file_id: Id, id: &str, text: String) -> Result<Value> {
    let missing = || AppError::not_found("That key does not exist on this file.");
    let id = Id::parse_str(id).map_err(|_| missing())?;
    let mut key = TranslationKey::first(&app.db, "WHERE id = ? AND file_id = ?", vals![id, file_id])
        .await?
        .ok_or_else(missing)?;
    let hash = text_hash::compute(&text);
    let changed = hash != key.text_hash;
    if changed {
        let changes = vec![("original_text", text.to_val()), ("text_hash", hash.to_val())];
        update(&app.db, TranslationKey::TABLE, changes, "WHERE id = ?", vals![id]).await?;
        (key.original_text, key.text_hash) = (text, hash);
    }
    let translations =
        Translation::find(&app.db, "WHERE translation_key_id = ? ORDER BY lang_code ASC", vals![id]).await?;
    let entry = Entry { key, translations };
    let stale: Vec<&str> = entry
        .translations
        .iter()
        .filter(|translation| entry.is_stale(translation))
        .map(|translation| translation.lang_code.as_str())
        .collect();
    crate::info!("Master text edited.", { "key_id": id, "file_id": file_id, "changed": changed });
    Ok(json!({ "key": entry.public(), "changed": changed, "stale_lang_codes": stale }))
}

/// Checks one language, or every language of the file.
pub async fn check(app: &State, file: &File, lang: Option<String>) -> Result<Value> {
    let entries = load(app, file.id).await?;
    let mut known: Vec<String> = export::locales(&entries).into_iter().skip(1).collect();
    for lang in file.languages() {
        if !known.contains(&lang) {
            known.push(lang);
        }
    }
    let langs = match lang {
        None => known,
        Some(lang) if known.contains(&lang) => vec![lang],
        Some(lang) => return Err(no_language(&lang, &known)),
    };
    let mut report = json!({ "file_id": file.id });
    if let (Value::Object(report), Value::Object(found)) = (&mut report, consistency::report(&entries, &langs)) {
        crate::info!("Key consistency validated.", { "file_id": file.id, "issue_count": found["issue_count"] });
        report.extend(found);
    }
    Ok(report)
}

fn no_language(lang: &str, known: &[String]) -> AppError {
    let known = if known.is_empty() { "none".to_owned() } else { known.join(", ") };
    AppError::bad_request(format!("This file has no {lang} translations. Available: {known}."))
}

pub async fn export_locale(app: &State, file_id: Id, lang: &str, format: &Format) -> Result<Value> {
    let entries = load(app, file_id).await?;
    let available = export::locales(&entries);
    if !available.iter().any(|known| known == lang) {
        return Err(no_language(lang, &available));
    }
    export::locale(&entries, lang, format)
}

pub async fn export_all(app: &State, file_id: Id, format: &Format) -> Result<Value> {
    let documents = export::all_locales(&load(app, file_id).await?, format)?;
    Ok(Value::Object(documents.into_iter().collect()))
}

/// Every language as one zip file.
pub async fn export_archive(app: &State, file_id: Id, format: &Format) -> Result<Vec<u8>> {
    let entries = load(app, file_id).await?;
    if entries.is_empty() {
        return Err(AppError::bad_request("This file has no translations to download yet."));
    }
    let files: Vec<(String, String)> = export::all_locales(&entries, format)?
        .into_iter()
        .map(|(name, document)| (name, format!("{document:#}\n")))
        .collect();
    zip::create(&files)
}
