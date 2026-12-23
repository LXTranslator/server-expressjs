//! Runs translations in the background, a few at a time, and stores what they give.

use std::collections::HashMap;
use std::time::Duration;

use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use super::pipeline::{Failure, NewKey, Output, Task, Translator};
use super::service::Scope;
use crate::core::errors::AppError;
use crate::core::text::truncate;
use crate::core::time::now;
use crate::infrastructure::db::{BATCH, DbResult, Exec, Field, Id, Model, Tx, Val, count, marks, update};
use crate::infrastructure::models::{File, FileStatus, Translation, TranslationKey};
use crate::modules::account_keys::credentials;
use crate::state::{App, State};
use crate::vals;

/// The translations under way.
pub struct Jobs {
    slots: Semaphore,
    stop: CancellationToken,
    running: TaskTracker,
}

impl Jobs {
    pub fn new(size: usize) -> Self {
        Self { slots: Semaphore::new(size), stop: CancellationToken::new(), running: TaskTracker::new() }
    }

    /// Ends every job. Each one marks its file as failed first, so none looks busy forever.
    pub async fn stop(&self) {
        self.stop.cancel();
        self.running.close();
        self.running.wait().await;
    }
}

/// Marks the file as being processed and translates it in the background.
pub async fn start(app: &App, scope: Scope<'_>, file: &mut File, task: Task) -> DbResult<()> {
    file.status = FileStatus::Processing;
    file.error_message = None;
    let changes = vec![("status", file.status.to_val()), ("error_message", Val::Null)];
    update(&app.db, File::TABLE, changes, "WHERE id = ?", vals![file.id]).await?;

    let (project, holder, id) = (scope.project.clone(), scope.holder, file.id);
    let job = app.clone();
    app.jobs.running.spawn(async move {
        let app = &*job;
        let mut attempts = Vec::new();
        let work = async {
            let keys = credentials::load(app, holder, Some(&project.ai_provider)).await?;
            let translator = Translator { provider: &project.ai_provider, model: &project.ai_model, keys: &keys };
            let _slot = app.jobs.slots.acquire().await;
            translator.run(app, task, &mut attempts).await
        };
        let budget = Duration::from_millis(app.config.worker_task_timeout_ms);
        // The time spent waiting for a slot counts too.
        let output = tokio::select! {
            output = tokio::time::timeout(budget, work) => output.unwrap_or_else(|_| {
                Err(AppError::unavailable("The translation job exceeded its time budget.").into())
            }),
            () = app.jobs.stop.cancelled() => Err(AppError::unavailable("The server is shutting down.").into()),
        };
        let done = match output {
            Ok(output) => store(app, id, output).await.map_err(|error| AppError::from(error).into()),
            Err(failure) => Err(failure),
        };
        if let Err(failure) = done {
            fail(app, id, &failure).await;
        }
        if let Err(error) = credentials::record(app, attempts).await {
            crate::error!("The use of an API key could not be recorded.", { "message": error.to_string() });
        }
    });
    Ok(())
}

async fn fail(app: &State, id: Id, failure: &Failure) {
    crate::error!("File processing failed.", { "file_id": id, "message": failure.message, "kind": failure.kind });
    let changes =
        vec![("status", FileStatus::Failed.to_val()), ("error_message", truncate(&failure.message, 500).into())];
    if let Err(error) = update(&app.db, File::TABLE, changes, "WHERE id = ?", vals![id]).await {
        crate::error!("A failed file could not be marked.", { "file_id": id, "message": error.to_string() });
    }
}

async fn store(app: &State, id: Id, output: Output) -> DbResult<()> {
    let mut tx = app.db.begin().await?;
    let saved = save_keys(&mut tx, id, &output.keys).await?;
    save_translations(&mut tx, &output, &saved).await?;
    let key_count = count(&mut tx, "FROM translation_keys WHERE file_id = ?", vals![id]).await?;
    let changes = vec![
        ("status", FileStatus::Ready.to_val()),
        ("key_count", key_count.to_val()),
        ("error_message", Val::Null),
        ("processed_at", now().to_val()),
    ];
    update(&mut tx, File::TABLE, changes, "WHERE id = ?", vals![id]).await?;
    tx.commit().await?;
    crate::info!("File processed.", {
        "file_id": id, "key_count": output.keys.len(), "skipped_key_count": output.skipped,
    });
    Ok(())
}

/// For each output key, the row it was stored in. A name given twice is stored once, with its
/// last text, so its earlier places hold nothing.
struct Saved {
    ids: Vec<Option<Id>>,
    held: Vec<Id>,
}

async fn save_keys(tx: &mut Tx, file_id: Id, keys: &[NewKey]) -> DbResult<Saved> {
    let held: HashMap<String, TranslationKey> = TranslationKey::find(&mut *tx, "WHERE file_id = ?", vals![file_id])
        .await?
        .into_iter()
        .map(|key| (key.key_name.clone(), key))
        .collect();
    let last: HashMap<&str, usize> = keys.iter().enumerate().map(|(at, key)| (key.key_name.as_str(), at)).collect();
    let mut saved = Saved { ids: vec![None; keys.len()], held: Vec::new() };
    let mut added = Vec::new();
    let at = now();
    for (position, key) in keys.iter().enumerate() {
        if last[key.key_name.as_str()] != position {
            continue;
        }
        let Some(row) = held.get(&key.key_name) else {
            let row = TranslationKey {
                id: Id::new_v4(),
                file_id,
                key_name: key.key_name.clone(),
                original_text: key.original_text.clone(),
                text_hash: key.text_hash.clone(),
                source_text: key.source_text.clone(),
                created_at: at,
                updated_at: at,
            };
            saved.ids[position] = Some(row.id);
            added.push(row);
            continue;
        };
        saved.ids[position] = Some(row.id);
        saved.held.push(row.id);
        if row.original_text != key.original_text || row.source_text != key.source_text {
            let changes = vec![
                ("original_text", key.original_text.to_val()),
                ("source_text", key.source_text.to_val()),
                ("text_hash", key.text_hash.to_val()),
            ];
            update(&mut *tx, TranslationKey::TABLE, changes, "WHERE id = ?", vals![row.id]).await?;
        }
    }
    TranslationKey::insert_all(&added, tx).await?;
    Ok(saved)
}

async fn save_translations(tx: &mut Tx, output: &Output, saved: &Saved) -> DbResult<()> {
    let langs: Vec<Val> = output.translations.iter().map(|(lang, _)| lang.to_val()).collect();
    if langs.is_empty() {
        return Ok(());
    }
    // A person may be editing these rows. PostgreSQL holds them until this is done; SQLite
    // has one writer.
    let lock = if tx.is_postgres() { "FOR UPDATE" } else { "" };
    let mut held: HashMap<(Id, String), Translation> = HashMap::new();
    for ids in saved.held.chunks(BATCH) {
        let rest = format!(
            "WHERE translation_key_id IN ({}) AND lang_code IN ({}) {lock}",
            marks(ids.len()),
            marks(langs.len())
        );
        let values = ids.iter().map(Field::to_val).chain(langs.iter().cloned()).collect();
        for row in Translation::find(&mut *tx, &rest, values).await? {
            held.insert((row.translation_key_id, row.lang_code.clone()), row);
        }
    }
    let mut added = Vec::new();
    let at = now();
    for (lang, texts) in &output.translations {
        for ((key, text), id) in output.keys.iter().zip(texts).zip(&saved.ids) {
            let Some(id) = *id else { continue };
            let Some(row) = held.get(&(id, lang.clone())) else {
                added.push(Translation {
                    id: Id::new_v4(),
                    translation_key_id: id,
                    lang_code: lang.clone(),
                    translated_text: text.clone(),
                    source_hash: Some(key.text_hash.clone()),
                    is_manual: false,
                    created_at: at,
                    updated_at: at,
                });
                continue;
            };
            let same_source = row.source_hash.as_ref() == Some(&key.text_hash);
            // What a person wrote stays until its English text changes.
            if same_source && (row.is_manual || row.translated_text == *text) {
                continue;
            }
            let changes = vec![
                ("translated_text", text.to_val()),
                ("source_hash", key.text_hash.to_val()),
                ("is_manual", false.to_val()),
            ];
            update(&mut *tx, Translation::TABLE, changes, "WHERE id = ?", vals![row.id]).await?;
        }
    }
    Translation::insert_all(&added, tx).await
}
