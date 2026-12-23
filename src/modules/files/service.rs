//! Creates files, grows them and starts their translation.

use std::path::PathBuf;

use serde_json::{Map, Value, json};

use super::jobs;
use super::languages::unique;
use super::pipeline::Task;
use crate::core::errors::{AppError, Result};
use crate::core::filename::resolve_within;
use crate::core::time::now;
use crate::infrastructure::db::{Exec, Field, Id, Model, is_duplicate, marks, update};
use crate::infrastructure::models::{File, FileStatus, MASTER_LANG_CODE, Project, TranslationKey};
use crate::modules::account_keys::credentials::Holder;
use crate::state::{App, State};
use crate::vals;

/// The project a file belongs to, and whose keys translate it.
#[derive(Clone, Copy)]
pub struct Scope<'a> {
    pub project: &'a Project,
    pub holder: Holder,
}

pub async fn list(app: &State, project: i64) -> Result<Vec<Value>> {
    let files = File::find(&app.db, "WHERE project_id = ? ORDER BY created_at DESC", vals![project]).await?;
    Ok(files.iter().map(|file| file.public().into()).collect())
}

/// Reads an uploaded document, which must be an object. Also gives its text without a byte order mark.
pub fn parse(bytes: &[u8]) -> Result<(Value, &[u8])> {
    let text = bytes.strip_prefix("\u{feff}".as_bytes()).unwrap_or(bytes);
    let value: Value = serde_json::from_slice(text)
        .map_err(|error| AppError::bad_request(format!("The file is not valid JSON: {error}")))?;
    if !value.is_object() {
        return Err(AppError::bad_request("The translation file must contain a JSON object at its root."));
    }
    Ok((value, text))
}

pub async fn create(
    app: &App,
    scope: Scope<'_>,
    bytes: &[u8],
    filename: String,
    source: Option<String>,
    targets: Vec<String>,
) -> Result<File> {
    let (content, text) = parse(bytes)?;
    let source = source.unwrap_or_else(|| MASTER_LANG_CODE.to_owned());
    let mut targets = unique(targets);
    targets.retain(|target| *target != source);
    if targets.is_empty() {
        return Err(AppError::bad_request("Select at least one target language that differs from the source."));
    }
    let taken = || AppError::conflict("This project already has a file with that name.");
    let project = scope.project.id;
    if File::first(&app.db, "WHERE project_id = ? AND filename = ?", vals![project, filename]).await?.is_some() {
        return Err(taken());
    }
    let at = now();
    let mut file = File {
        id: Id::new_v4(),
        project_id: project,
        filename,
        source_lang_code: source.clone(),
        target_lang_codes: json!(targets).to_string(),
        status: FileStatus::Pending,
        key_count: 0,
        error_message: None,
        processed_at: None,
        created_at: at,
        updated_at: at,
    };
    file.insert(&app.db).await.map_err(|error| if is_duplicate(&error) { taken() } else { error.into() })?;
    archive(app, &file, text).await;
    crate::info!("File created.", { "file_id": file.id, "project_id": project, "bytes": text.len() });
    jobs::start(app, scope, &mut file, Task { content, source, targets, skip: Vec::new() }).await?;
    Ok(file)
}

fn archive_path(app: &State, file: &File) -> Result<PathBuf> {
    let directory = resolve_within(&app.config.upload.storage_dir, &file.project_id.to_string())?;
    resolve_within(&directory, &format!("{}.json", file.id))
}

/// Keeps the document as it was sent. The upload goes on without it.
async fn archive(app: &State, file: &File, text: &[u8]) {
    let write = async {
        let path = archive_path(app, file)?;
        let io = |error: std::io::Error| AppError::internal(error.to_string());
        if let Some(directory) = path.parent() {
            tokio::fs::create_dir_all(directory).await.map_err(io)?;
        }
        let mut target = tokio::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o640)
            .open(path)
            .await
            .map_err(io)?;
        tokio::io::AsyncWriteExt::write_all(&mut target, text).await.map_err(io)?;
        tokio::io::AsyncWriteExt::flush(&mut target).await.map_err(io)
    };
    if let Err(error) = write.await {
        crate::error!("Could not archive the uploaded file.", { "file_id": file.id, "message": error.message });
    }
}

/// The keys of a file as a flat English document.
async fn master_document(app: &State, file_id: Id) -> Result<Map<String, Value>> {
    let keys = TranslationKey::find(&app.db, "WHERE file_id = ? ORDER BY key_name ASC", vals![file_id]).await?;
    Ok(keys.into_iter().map(|key| (key.key_name, key.original_text.into())).collect())
}

fn from_master(document: Map<String, Value>, targets: Vec<String>) -> Task {
    Task { content: document.into(), source: MASTER_LANG_CODE.to_owned(), targets, skip: Vec::new() }
}

/// Translates the file into more languages. Gives the ones it did not have.
pub async fn add_languages(app: &App, scope: Scope<'_>, file: &mut File, langs: &[String]) -> Result<Vec<String>> {
    let mut known = file.languages();
    let mut added = unique(langs.iter().cloned());
    added.retain(|lang| !known.contains(lang) && *lang != file.source_lang_code && lang != MASTER_LANG_CODE);
    if added.is_empty() {
        return Err(AppError::bad_request("Every language listed is already on this file."));
    }
    let document = master_document(app, file.id).await?;
    if document.is_empty() {
        return Err(AppError::bad_request("This file has no keys to translate yet."));
    }
    known.extend(added.iter().cloned());
    file.target_lang_codes = json!(known).to_string();
    let changes = vec![("target_lang_codes", file.target_lang_codes.to_val())];
    update(&app.db, File::TABLE, changes, "WHERE id = ?", vals![file.id]).await?;
    crate::info!("Languages added to file.", { "file_id": file.id, "added": added });
    jobs::start(app, scope, file, from_master(document, added.clone())).await?;
    Ok(added)
}

pub struct Retranslated {
    /// The keys, by identifier and name.
    pub keys: Vec<Value>,
    pub targets: Vec<String>,
}

/// Translates chosen keys again, into some or all of the languages of the file.
pub async fn retranslate(
    app: &App,
    scope: Scope<'_>,
    file: &mut File,
    key_ids: &[String],
    langs: Option<Vec<String>>,
) -> Result<Retranslated> {
    let mut wanted: Vec<Id> = key_ids.iter().filter_map(|id| Id::parse_str(id).ok()).collect();
    wanted.sort_unstable();
    wanted.dedup();
    let rest = format!("WHERE file_id = ? AND id IN ({}) ORDER BY key_name ASC", marks(wanted.len()));
    let values = [file.id.to_val()].into_iter().chain(wanted.iter().map(Field::to_val)).collect();
    let keys = TranslationKey::find(&app.db, &rest, values).await?;
    if keys.len() != wanted.len() {
        return Err(AppError::not_found("Every key must belong to this file."));
    }
    let known = file.languages();
    let refusal = if langs.is_none() {
        "This file has no target languages to refresh."
    } else {
        "None of those languages are on this file."
    };
    let targets = match langs {
        None => known,
        Some(langs) => unique(langs).into_iter().filter(|lang| known.contains(lang)).collect(),
    };
    if targets.is_empty() {
        return Err(AppError::bad_request(refusal));
    }
    crate::info!("Retranslating selected keys.", {
        "file_id": file.id, "key_count": keys.len(), "target_langs": targets,
    });
    let listed = keys.iter().map(|key| json!({ "id": key.id, "key_name": key.key_name })).collect();
    let document = keys.into_iter().map(|key| (key.key_name, key.original_text.into())).collect();
    jobs::start(app, scope, file, from_master(document, targets.clone())).await?;
    Ok(Retranslated { keys: listed, targets })
}

/// Adds the keys of another document that the file does not have yet. Gives how many it had.
pub async fn merge(app: &App, scope: Scope<'_>, file: &mut File, bytes: &[u8]) -> Result<usize> {
    let (content, _) = parse(bytes)?;
    let skip: Vec<String> = master_document(app, file.id).await?.into_iter().map(|(name, _)| name).collect();
    let held = skip.len();
    crate::info!("Merging keys into file.", { "file_id": file.id, "existing_key_count": held });
    let task = Task { content, source: file.source_lang_code.clone(), targets: file.languages(), skip };
    jobs::start(app, scope, file, task).await?;
    Ok(held)
}

/// Translates every key of the file again.
pub async fn reprocess(app: &App, scope: Scope<'_>, file: &mut File) -> Result<()> {
    let document = master_document(app, file.id).await?;
    let targets = file.languages();
    jobs::start(app, scope, file, from_master(document, targets)).await?;
    Ok(())
}

pub async fn delete(app: &State, file: &File) -> Result<()> {
    if (&app.db).run("DELETE FROM files WHERE id = ?", vals![file.id]).await? == 0 {
        return Err(AppError::not_found("That file does not exist on this project."));
    }
    if let Err(error) = tokio::fs::remove_file(archive_path(app, file)?).await
        && error.kind() != std::io::ErrorKind::NotFound
    {
        crate::error!("Could not remove the archived upload.", { "file_id": file.id, "message": error.to_string() });
    }
    crate::info!("File deleted.", { "file_id": file.id, "project_id": file.project_id });
    Ok(())
}
