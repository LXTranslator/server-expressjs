//! Turns one document into master keys and translations.

use std::time::Duration;

use serde_json::Value;

use super::languages::unique;
use crate::core::errors::AppError;
use crate::core::json_tree::flatten;
use crate::core::text_hash;
use crate::infrastructure::ai::fallback::{Attempt, Key, with_keys};
use crate::infrastructure::ai::{Link, Provider, ProviderError};
use crate::infrastructure::models::MASTER_LANG_CODE;
use crate::state::State;

pub struct Task {
    pub content: Value,
    pub source: String,
    pub targets: Vec<String>,
    /// Keys the file already has, which stay as they are.
    pub skip: Vec<String>,
}

/// What translates the task.
pub struct Translator<'a> {
    pub provider: &'a str,
    pub model: &'a str,
    pub keys: &'a [Key],
}

pub struct NewKey {
    pub key_name: String,
    pub original_text: String,
    /// The uploaded text, when it was not English.
    pub source_text: Option<String>,
    pub text_hash: String,
}

#[derive(Default)]
pub struct Output {
    pub keys: Vec<NewKey>,
    /// For each language, one text for each key.
    pub translations: Vec<(String, Vec<String>)>,
    pub skipped: usize,
}

pub struct Failure {
    pub message: String,
    pub kind: Option<&'static str>,
}

impl From<ProviderError> for Failure {
    fn from(error: ProviderError) -> Self {
        Self { message: error.message, kind: Some(error.kind.label()) }
    }
}

impl From<AppError> for Failure {
    fn from(error: AppError) -> Self {
        Self { message: error.message, kind: None }
    }
}

impl Translator<'_> {
    async fn translate(
        &self,
        app: &State,
        (source, target): (&str, &str),
        texts: &[String],
        attempts: &mut Vec<Attempt>,
    ) -> Result<Vec<String>, Failure> {
        let ai = &app.config.ai;
        let provider = Provider::find(self.provider)
            .ok_or_else(|| AppError::bad_request(format!("The provider \"{}\" is not supported.", self.provider)))?;
        let link = Link { http: &app.http, timeout: Duration::from_millis(ai.request_timeout_ms) };
        let no_keys = "The project has no active API key for its selected provider.";
        let mut output = Vec::with_capacity(texts.len());
        for batch in texts.chunks(ai.batch_size) {
            let translated = with_keys(self.keys, ai.max_attempts_per_key, no_keys, attempts, |key| {
                provider.translate(&link, &key.secret, self.model, source, target, batch)
            });
            output.extend(translated.await?.0);
        }
        Ok(output)
    }

    /// Every language goes through English, so a file in another language is first turned into it.
    pub async fn run(&self, app: &State, task: Task, attempts: &mut Vec<Attempt>) -> Result<Output, Failure> {
        let limits = &app.config.upload;
        let mut leaves = flatten(&task.content, limits.max_json_depth, limits.max_translation_keys)?;
        let total = leaves.len();
        let known: std::collections::HashSet<&String> = task.skip.iter().collect();
        leaves.retain(|leaf| !known.contains(&leaf.key_name));
        let skipped = total - leaves.len();
        if leaves.is_empty() {
            return Ok(Output { skipped, ..Output::default() });
        }
        let (names, texts): (Vec<_>, Vec<_>) =
            leaves.into_iter().map(|leaf| (leaf.key_name, leaf.original_text)).unzip();
        let (masters, sources) = if task.source == MASTER_LANG_CODE {
            (texts, None)
        } else {
            (self.translate(app, (&task.source, MASTER_LANG_CODE), &texts, attempts).await?, Some(texts))
        };
        let mut translations = Vec::new();
        for target in unique(task.targets).into_iter().filter(|target| target != MASTER_LANG_CODE) {
            let texts = self.translate(app, (MASTER_LANG_CODE, &target), &masters, attempts).await?;
            translations.push((target, texts));
        }
        let mut sources = sources.into_iter().flatten();
        let keys = names.into_iter().zip(masters).map(|(key_name, original_text)| NewKey {
            key_name,
            text_hash: text_hash::compute(&original_text),
            original_text,
            source_text: sources.next(),
        });
        Ok(Output { keys: keys.collect(), translations, skipped })
    }
}
