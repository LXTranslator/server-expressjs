//! Tools about the languages of a project.

use std::collections::BTreeSet;

use serde_json::json;

use super::{MAX_LANGS, Outcome, Targets, Turn, as_sent, check, done, project_ref, refuse, target_langs};
use crate::core::errors::Result;
use crate::core::validate::{Boolean, Fields};
use crate::infrastructure::db::Model;
use crate::infrastructure::models::{File, MASTER_LANG_CODE};
use crate::modules::files::languages::unique;
use crate::modules::files::service::{Scope, add_languages};
use crate::vals;

impl Turn<'_> {
    async fn files(&self, project: i64) -> Result<Vec<File>> {
        Ok(File::find(&self.app.db, "WHERE project_id = ? ORDER BY created_at ASC", vals![project]).await?)
    }

    /// Every language some reachable file already has.
    async fn languages_in_use(&self) -> Result<Vec<String>> {
        let mut found = BTreeSet::new();
        for project in self.reachable_projects().await? {
            found.extend(self.files(project.id).await?.iter().flat_map(File::languages));
        }
        found.remove(MASTER_LANG_CODE);
        Ok(found.into_iter().collect())
    }
}

pub async fn check_project(turn: &Turn<'_>, fields: Fields<'_>) -> Outcome {
    let project = turn.only_project(fields).await?.project;
    let files = turn.files(project.id).await?;
    let describe = |file: &File| {
        json!({
            "id": file.id,
            "filename": file.filename,
            "source_lang_code": file.source_lang_code,
            "target_lang_codes": file.languages(),
            "status": file.status.label(),
        })
    };
    done(json!({
        "project": project_ref(&project),
        "master_lang_code": MASTER_LANG_CODE,
        "target_lang_codes": unique(files.iter().flat_map(File::languages)),
        "files": files.iter().map(describe).collect::<Vec<_>>(),
    }))
}

pub async fn add(turn: &Turn<'_>, mut fields: Fields<'_>) -> Outcome {
    let named = fields.optional("target_langs", &target_langs());
    let every_language = fields.optional("all_langs", &Boolean).unwrap_or(false);
    let targets = Targets::read(&mut fields);
    fields.ensure(named.is_some() || every_language, None, "Name the languages to add, or ask for all of them.");
    check(fields)?;
    let langs = if every_language { turn.languages_in_use().await? } else { named.unwrap_or_default() };
    if langs.is_empty() {
        return Err(refuse(
            "No language is in use anywhere yet, so there is no set to copy.",
            json!({ "instruction": "Ask the person which locales they want, since there is nothing to infer them from." }),
        ));
    }
    if langs.len() > MAX_LANGS {
        return Err(refuse(
            format!("That would add {} languages, more than {MAX_LANGS} in one call.", langs.len()),
            json!({
                "languages": langs,
                "instruction": "Tell the person how many there are and ask which of them to add.",
            }),
        ));
    }
    let ask = "Ask which project the languages belong on, or offer to add them to every project.";
    let projects = targets.settle(turn.projects_in(turn.namespace()), ask).await?;
    let (mut applied, mut skipped) = (Vec::new(), Vec::new());
    for id in projects {
        let found = match turn.project_to_change(&id).await {
            Err(error) if !error.is_internal() => {
                skipped.push(json!({ "project_id": as_sent(&id), "reason": error.message }));
                continue;
            }
            found => found?,
        };
        let project = &found.project;
        let files = turn.files(project.id).await?;
        if files.is_empty() {
            skipped.push(json!({ "project_id": project.id, "reason": "This project has no files yet." }));
        }
        for mut file in files {
            let scope = Scope { project, holder: found.access.key_holder() };
            match add_languages(turn.app, scope, &mut file, &langs).await {
                Err(error) if !error.is_internal() => {
                    skipped.push(json!({ "project_id": project.id, "file_id": file.id, "reason": error.message }));
                }
                added => applied.push(json!({
                    "project_id": project.id, "file_id": file.id, "filename": file.filename, "added": added?,
                })),
            }
        }
    }
    let (message, instruction) = if applied.is_empty() {
        ("No file was changed.".to_owned(), "Explain why nothing changed, using the reasons listed.")
    } else {
        (
            format!("Started translating {} file(s) into {}.", applied.len(), langs.join(", ")),
            "Name the languages that were added and tell the person the translation runs in the background.",
        )
    };
    done(json!({
        "applied": applied,
        "skipped": skipped,
        "requested_langs": langs,
        "message": message,
        "instruction": instruction,
    }))
}
