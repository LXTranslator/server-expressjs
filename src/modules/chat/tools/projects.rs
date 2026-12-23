//! Tools about projects and the AI platform they translate with.

use serde_json::{Value, json};

use super::{
    MAX_PROJECTS, Outcome, Refusal, Targets, Turn, as_sent, check, done, explain, file_ref, no_attachment, project_ref,
    refuse, required, target_langs,
};
use crate::core::errors::{AppError, Result};
use crate::core::validate::{Fields, text};
use crate::infrastructure::ai::Provider;
use crate::infrastructure::models::Project;
use crate::modules::account_keys::credentials::{Holder, configured_providers};
use crate::modules::account_keys::service::provider_and_model;
use crate::modules::files::languages::rule as locale;
use crate::modules::files::service::{self as files, Scope};
use crate::modules::projects::service::{self, Input};

const RUNNING: &str = "Tell the person translation is running in the background and the file status will become READY.";

/// Warns when nothing pays for the platform a project is set to.
async fn unpaid(turn: &Turn<'_>, holder: Holder, platform: &str) -> Result<Option<String>> {
    let Some(offer) = Provider::find(platform).map(Provider::offer) else { return Ok(None) };
    if !offer.requires_network {
        return Ok(Some(format!(
            "{} contacts no vendor. It returns the English text with a locale marker in front of it, so it translates nothing.",
            offer.label
        )));
    }
    if configured_providers(turn.app, holder).await?.iter().any(|name| name == platform) {
        return Ok(None);
    }
    Ok(Some(format!(
        "No active {} credential is on this account, so translating will fall back to the built in offline platform or fail. Add one in the namespace AI settings.",
        offer.label
    )))
}

pub async fn list(turn: &Turn<'_>, fields: Fields<'_>) -> Outcome {
    check(fields)?;
    let projects = turn.projects_in(turn.namespace()).await?;
    let describe =
        |project: &Project| json!({ "id": project.id, "name": project.name, "description": project.description });
    done(json!({
        "namespace": turn.access.namespace.user_id,
        "project_count": projects.len(),
        "projects": projects.iter().map(describe).collect::<Vec<_>>(),
    }))
}

pub async fn create(turn: &Turn<'_>, mut fields: Fields<'_>) -> Outcome {
    let name = fields.required("name", &required(100));
    let input = Input {
        description: fields.optional("description", &text().max(500)),
        ai_provider: fields.optional("ai_provider", &text().max(50)),
        ai_model: fields.optional("ai_model", &text().max(100)),
    };
    let source = fields.optional("source_lang", &locale());
    let targets = fields.optional("target_langs", &target_langs());
    check(fields)?;
    turn.access.require_admin()?;
    if targets.is_some() && turn.file.is_none() {
        return Err(no_attachment(json!({
            "instruction": "Ask the person to attach a JSON locale file to their message, then create the project again.",
        })));
    }
    let holder = turn.access.key_holder();
    let instruction = "Ask the person for a different project name, or offer to use the existing project.";
    let project = service::create(turn.app, turn.namespace(), holder, name, input)
        .await
        .map_err(explain(json!({ "instruction": instruction })))?;

    let Project { name, ai_provider: platform, ai_model: model, .. } = &project;
    let mut body = json!({
        "project": { "id": project.id, "name": name, "ai_provider": platform, "ai_model": model },
    });
    if let Some(warning) = unpaid(turn, holder, platform).await? {
        body["warning"] = warning.into();
    }
    let (message, instruction) = match (&turn.file, targets) {
        (None, _) => (
            format!("Created \"{name}\", translating on {platform} using {model}."),
            "Tell the person the project is empty, and that attaching a JSON locale file to a message lets you upload it with the upload_file tool. The project never needs recreating for that.",
        ),
        (Some(_), None) => (
            format!("Created the project \"{name}\" but uploaded nothing."),
            "Ask the person which languages the attached file should be translated into.",
        ),
        (Some(upload), Some(targets)) => {
            let scope = Scope { project: &project, holder };
            let file = files::create(turn.app, scope, &upload.bytes, upload.name.clone(), source, targets.clone())
                .await
                .map_err(explain(json!({
                    "project": project_ref(&project),
                    "instruction": "The project exists; only the upload failed. Explain both.",
                })))?;
            body["file"] = file_ref(&file);
            body["target_langs"] = json!(targets);
            (format!("Created \"{name}\" and started translating {} on {platform}.", file.filename), RUNNING)
        }
    };
    body["message"] = message.into();
    body["instruction"] = instruction.into();
    done(body)
}

pub async fn description(turn: &Turn<'_>, fields: Fields<'_>) -> Outcome {
    let project = turn.only_project(fields).await?.project;
    done(json!({ "project": project_ref(&project), "description": project.description }))
}

pub async fn describe(turn: &Turn<'_>, mut fields: Fields<'_>) -> Outcome {
    let id = fields.required("project_id", &super::Identifier);
    let description = fields.required("description", &text().max(500));
    check(fields)?;
    let mut project = turn.project_to_change(&id).await?.project;
    service::describe(turn.app, &mut project, description).await?;
    done(json!({
        "project": project_ref(&project),
        "description": project.description,
        "message": format!("Updated the description of \"{}\".", project.name),
    }))
}

pub async fn platforms(turn: &Turn<'_>, fields: Fields<'_>) -> Outcome {
    check(fields)?;
    let configured = configured_providers(turn.app, turn.access.key_holder()).await?;
    let describe = |provider: Provider| {
        let offer = provider.offer();
        json!({
            "name": offer.name,
            "label": offer.label,
            "default_model": offer.default_model(),
            "models": offer.models,
            "translates": offer.requires_network,
            "has_credential": configured.iter().any(|name| name == offer.name),
        })
    };
    done(json!({
        "platforms": Provider::ALL.map(describe),
        "message": "These are the platforms and models a project may use.",
        "instruction": "Only these names exist. If the person asked for a model that is not listed, say so and offer the closest one rather than setting something else. A platform with has_credential false can be set but nothing on this account pays for it yet.",
    }))
}

/// Refuses a platform or model nobody offers, and lists the ones that exist.
fn check_platform(platform: &str, model: Option<&str>) -> Result<(), Refusal> {
    let instruction = if Provider::find(platform).is_none() {
        "Tell the person that platform does not exist, and pick from the ones listed here."
    } else {
        "Tell the person that model is not offered, and pick from the ones listed here."
    };
    let offers = Provider::ALL.map(|provider| {
        let offer = provider.offer();
        json!({ "name": offer.name, "models": offer.models })
    });
    let body = json!({ "platforms": offers, "instruction": instruction });
    provider_and_model(platform, model).map(drop).map_err(explain(body))
}

pub async fn update_ai(turn: &Turn<'_>, mut fields: Fields<'_>) -> Outcome {
    let targets = Targets::read(&mut fields);
    let platform = fields.optional("ai_provider", &text().max(50));
    let model = fields.optional("ai_model", &text().max(100));
    fields.ensure(platform.is_some() || model.is_some(), None, "Name a platform, a model, or both.");
    check(fields)?;
    let ask = "Ask which projects to change, or offer to change every project the person can reach.";
    let ids = targets.settle(turn.reachable_projects(), ask).await?;
    if let Some(platform) = &platform {
        check_platform(platform, model.as_deref())?;
    }
    let change = async |id: &str| {
        let mut found = turn.project_to_change(id).await?;
        let input = Input { description: None, ai_provider: platform.clone(), ai_model: model.clone() };
        service::change(turn.app, &mut found.project, None, input).await?;
        Ok::<_, AppError>(found)
    };
    let (mut applied, mut skipped, mut warnings) = (Vec::with_capacity(MAX_PROJECTS), Vec::new(), Vec::new());
    for id in ids {
        let found = match change(&id).await {
            Err(error) if !error.is_internal() => {
                skipped.push(json!({ "project_id": as_sent(&id), "reason": error.message }));
                continue;
            }
            found => found?,
        };
        let (project, namespace) = (found.project, &found.access.namespace.user_id);
        if let Some(warning) = unpaid(turn, found.access.key_holder(), &project.ai_provider).await? {
            let warning = format!("{namespace}: {warning}");
            if !warnings.contains(&warning) {
                warnings.push(warning);
            }
        }
        applied.push(json!({
            "project_id": project.id,
            "name": project.name,
            "namespace": namespace,
            "ai_provider": project.ai_provider,
            "ai_model": project.ai_model,
        }));
    }
    let message = match applied.as_slice() {
        [] => {
            let instruction = "Tell the person why each project was skipped.";
            let body = json!({ "skipped": skipped, "instruction": instruction });
            return Err(refuse("No project could be changed.", body));
        }
        [one] => {
            let text = |name: &str| one[name].as_str().unwrap_or_default();
            format!("\"{}\" now translates on {} using {}.", text("name"), text("ai_provider"), text("ai_model"))
        }
        many => {
            let left = if skipped.is_empty() { String::new() } else { format!(", skipped {}", skipped.len()) };
            format!("Changed {} projects{left}.", many.len())
        }
    };
    let mut body = json!({ "applied": applied, "skipped": skipped });
    if !warnings.is_empty() {
        body["warnings"] = json!(warnings);
    }
    body["message"] = message.into();
    body["instruction"] = Value::from(
        "Existing translations are not redone by this change. Say so, and offer to re translate if the person wants the new model applied to what is already there. Report anything skipped and why.",
    );
    done(body)
}
