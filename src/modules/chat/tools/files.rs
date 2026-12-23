//! Tools about files: uploading, writing, growing and downloading them.

use serde_json::{Value, json};

use super::{
    Identifier, Keys, MAX_DOWNLOADS, MAX_KEYS, Outcome, Refusal, Turn, check, done, explain, file_ref, no_attachment,
    project_ref, refuse, required, target_langs,
};
use crate::core::filename::{download_name, sanitize_upload};
use crate::core::validate::{Fields, text};
use crate::infrastructure::models::{File, FileStatus};
use crate::modules::export_formats::service as export_formats;
use crate::modules::files::languages::rule as locale;
use crate::modules::files::service::{self, Scope};
use crate::modules::translations::{export, service as translations};

fn check_key_count(count: usize, noun: &str, when_empty: &str) -> Result<(), Refusal> {
    if count == 0 {
        return Err(refuse("No keys were named.", json!({ "instruction": when_empty })));
    }
    if count > MAX_KEYS {
        let instruction =
            format!("Ask the person to attach the {noun} as a JSON file instead, which has no such limit.");
        return Err(refuse(
            format!("That is more than {MAX_KEYS} keys for one call."),
            json!({ "instruction": instruction }),
        ));
    }
    Ok(())
}

pub async fn upload(turn: &Turn<'_>, mut fields: Fields<'_>) -> Outcome {
    let id = fields.required("project_id", &Identifier);
    let targets = fields.required("target_langs", &target_langs());
    let source = fields.optional("source_lang", &locale());
    check(fields)?;
    let found = turn.project_to_change(&id).await?;
    let project = project_ref(&found.project);
    let Some(upload) = &turn.file else {
        return Err(no_attachment(json!({
            "project": project,
            "instruction": "Ask the person to attach a JSON locale file to their message, then upload it again. The project itself is fine and does not need recreating.",
        })));
    };
    let scope = Scope { project: &found.project, holder: found.access.key_holder() };
    let file = service::create(turn.app, scope, &upload.bytes, upload.name.clone(), source, targets.clone())
        .await
        .map_err(explain(json!({
            "project": project,
            "instruction": "Explain what went wrong with the upload. The project still exists, so it does not need recreating.",
        })))?;
    done(json!({
        "project": project,
        "file": file_ref(&file),
        "target_langs": targets,
        "message": format!("Uploaded {} into \"{}\" and started translating it.", file.filename, found.project.name),
        "instruction": "Tell the person translation is running in the background and the file status will become READY.",
    }))
}

pub async fn list(turn: &Turn<'_>, fields: Fields<'_>) -> Outcome {
    let project = turn.only_project(fields).await?.project;
    let files = service::list(turn.app, project.id).await?;
    let describe = |file: &Value| {
        json!({
            "id": file["id"],
            "filename": file["filename"],
            "status": file["status"],
            "key_count": file["key_count"],
            "target_lang_codes": file["target_lang_codes"],
        })
    };
    done(json!({
        "project": project_ref(&project),
        "file_count": files.len(),
        "files": files.iter().map(describe).collect::<Vec<_>>(),
    }))
}

pub async fn create(turn: &Turn<'_>, mut fields: Fields<'_>) -> Outcome {
    let id = fields.required("project_id", &Identifier);
    let mut filename = fields.required("filename", &required(120));
    let keys = fields.required("keys", &Keys);
    let targets = fields.optional("target_langs", &target_langs());
    let source = fields.optional("source_lang", &locale());
    check(fields)?;
    let found = turn.project_to_change(&id).await?;
    let when_empty = "Ask which strings the file should hold and what each one says.";
    check_key_count(keys.len(), "strings", when_empty)?;
    let Some(targets) = targets else {
        return Err(refuse(
            "No target languages were named.",
            json!({
                "instruction": "Ask which languages the file should be translated into, then call this again.",
            }),
        ));
    };
    if !filename.to_lowercase().ends_with(".json") {
        filename.push_str(".json");
    }
    let filename = sanitize_upload(&filename, turn.app.config.upload.max_filename_length)
        .map_err(explain(json!({ "instruction": "Ask the person for a different filename." })))?;
    let key_count = keys.len();
    let document = Value::from(keys).to_string();
    let scope = Scope { project: &found.project, holder: found.access.key_holder() };
    let instruction =
        "Explain what was refused. A name already used in this project needs a different one, not a new project.";
    let file = service::create(turn.app, scope, document.as_bytes(), filename, source, targets)
        .await
        .map_err(explain(json!({ "instruction": instruction })))?;
    let targets = file.languages();
    done(json!({
        "project": project_ref(&found.project),
        "file": file_ref(&file),
        "key_count": key_count,
        "target_langs": targets,
        "message": format!(
            "Created {} in \"{}\" with {key_count} key(s), translating into {}.",
            file.filename, found.project.name, targets.join(", "),
        ),
        "instruction": "Tell the person the file exists and that translation runs in the background until its status is READY. Use add_keys to put more strings into it later, rather than creating a second file.",
    }))
}

pub async fn add_keys(turn: &Turn<'_>, mut fields: Fields<'_>) -> Outcome {
    let id = fields.required("file_id", &Identifier);
    let keys = fields.optional("keys", &Keys);
    check(fields)?;
    let found = turn.file(&id).await?;
    found.access.require_admin()?;
    let document = match (keys, &turn.file) {
        (None, None) => {
            return Err(refuse(
                "No keys were given and no file is attached to this message.",
                json!({
                    "file": { "id": found.file.id, "filename": found.file.filename },
                    "instruction": "Ask for the key names and their English text, or for a JSON file attached to the message. The file itself is fine and does not need recreating.",
                }),
            ));
        }
        (Some(_), Some(_)) => {
            return Err(refuse(
                "Keys were given and a file was attached as well.",
                json!({
                    "instruction": "Ask whether to add the keys that were typed or the ones in the attached file, then call this again with only that one.",
                }),
            ));
        }
        (None, Some(upload)) => {
            let instruction = "Tell the person what is wrong with the attached document.";
            service::parse(&upload.bytes).map_err(explain(json!({ "instruction": instruction })))?;
            upload.bytes.clone()
        }
        (Some(keys), None) => {
            check_key_count(keys.len(), "keys", "Ask which keys to add and what each one says in English.")?;
            Value::from(keys).to_string().into_bytes()
        }
    };
    let mut file = found.file.clone();
    let held = service::merge(turn.app, found.scope(), &mut file, &document).await?;
    done(json!({
        "file": file_ref(&file),
        "project": project_ref(&found.project),
        "existing_key_count": held,
        "target_langs": file.languages(),
        "message": format!("Adding the new keys to {}, which already held {held}.", file.filename),
        "instruction": "The file keeps the same id, and every key it already had keeps its translations untouched. Say that only the new keys are being translated, into the languages the file already has, and that this runs in the background until the file is READY again.",
    }))
}

fn nothing_to_export(file: &File) -> Refusal {
    let instruction = if file.status == FileStatus::Ready {
        "Tell the person the file holds no keys.".to_owned()
    } else {
        format!("Tell the person the file is {} and to try again once it is READY.", file.status.label())
    };
    refuse("This file has nothing to download yet.", json!({ "file": file_ref(file), "instruction": instruction }))
}

pub async fn export(turn: &mut Turn<'_>, mut fields: Fields<'_>) -> Outcome {
    let id = fields.required("file_id", &Identifier);
    let lang = fields.optional("lang", &locale());
    let format = fields.optional("export_format", &text().max(50));
    let wanted_name = fields.optional("filename", &required(120));
    check(fields)?;
    let found = turn.file(&id).await?;
    if turn.downloads.len() >= MAX_DOWNLOADS {
        return Err(refuse(
            format!("That is more than {MAX_DOWNLOADS} downloads for one answer."),
            json!({ "instruction": "Tell the person which files are waiting and ask which of them they want." }),
        ));
    }
    let instruction =
        "Tell the person that format does not exist here, and call list_export_formats to offer the ones that do.";
    let format = export_formats::resolve(turn.app, found.access.namespace.id, format.as_deref())
        .await
        .map_err(explain(json!({ "instruction": instruction })))?;
    let entries = translations::load(turn.app, found.file.id).await?;
    if entries.is_empty() {
        return Err(nothing_to_export(&found.file));
    }
    let locales = export::locales(&entries);
    if let Some(lang) = lang.as_ref().filter(|lang| !locales.contains(lang)) {
        return Err(refuse(
            format!("This file has no {lang} translations yet."),
            json!({
                "available_langs": locales,
                "instruction": "Tell the person which languages this file does have, and offer one of those or adding the one they asked for.",
            }),
        ));
    }
    let (default_name, extension) =
        lang.as_ref().map_or_else(|| ("langs.zip".to_owned(), ".zip"), |lang| (format!("{lang}.json"), ".json"));
    let filename = match wanted_name {
        None => default_name,
        Some(name) => {
            let instruction = "Ask the person for a different name, or offer to use the default one.";
            download_name(&name, extension).map_err(explain(json!({ "instruction": instruction })))?
        }
    };
    let what = lang.clone().unwrap_or_else(|| format!("{} language(s)", locales.len()));
    let preposition = if lang.is_some() { "from" } else { "of" };
    let message = format!(
        "Ready to download {what} {preposition} {} as {filename}, written in {}.",
        found.file.filename, format.name
    );
    let download = json!({
        "file_id": found.file.id,
        "filename": filename,
        "lang": lang,
        "langs": lang.as_ref().map_or(locales, |lang| vec![lang.clone()]),
        "export_format": format.id,
        "format_name": format.name,
    });
    let same =
        |other: &&mut Value| ["file_id", "lang", "export_format"].iter().all(|name| other[name] == download[name]);
    match turn.downloads.iter_mut().find(same) {
        Some(earlier) => *earlier = download.clone(),
        None => turn.downloads.push(download.clone()),
    }
    done(json!({
        "download": download,
        "project": project_ref(&found.project),
        "key_count": entries.len(),
        "message": message,
        "instruction": "Say what the download holds, what it is called and which format it is written in. The button is already under your answer, so do not offer a link, a path or the file content.",
    }))
}
