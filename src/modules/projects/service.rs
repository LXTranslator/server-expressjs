//! Creates and changes projects, and adds languages to many of them at once.

use serde_json::{Value, json};

use crate::core::errors::{AppError, Result};
use crate::core::time::now;
use crate::infrastructure::db::{Exec, Field, Id, Model, is_duplicate, marks, update};
use crate::infrastructure::models::{File, Project};
use crate::modules::account_keys::credentials::{Holder, configured_providers};
use crate::modules::account_keys::service::provider_and_model;
use crate::modules::files::service::{Scope, add_languages};
use crate::state::{App, State};
use crate::vals;

#[derive(Default)]
pub struct Input {
    pub description: Option<String>,
    pub ai_provider: Option<String>,
    pub ai_model: Option<String>,
}

pub async fn list(app: &State, namespace: Id) -> Result<Vec<Value>> {
    let rest = "WHERE namespace_account_id = ? ORDER BY created_at DESC";
    let projects = Project::find(&app.db, rest, vals![namespace]).await?;
    Ok(projects.iter().map(|project| project.public().into()).collect())
}

fn taken() -> AppError {
    AppError::conflict("This namespace already has a project with that name.")
}

/// Without a provider, the project takes the first one the account has a key for.
pub async fn create(app: &State, namespace: Id, holder: Holder, name: String, input: Input) -> Result<Project> {
    let provider = match input.ai_provider {
        Some(provider) => provider,
        None => {
            let configured = configured_providers(app, holder).await?.into_iter().next();
            configured.unwrap_or_else(|| app.config.ai.default_provider.clone())
        }
    };
    let (_, ai_model) = provider_and_model(&provider, input.ai_model.as_deref())?;
    let same_name = "WHERE namespace_account_id = ? AND name = ?";
    if Project::first(&app.db, same_name, vals![namespace, name]).await?.is_some() {
        return Err(taken());
    }
    let at = now();
    let mut project = Project {
        id: 0,
        namespace_account_id: namespace,
        name,
        description: input.description,
        ai_provider: provider,
        ai_model,
        created_at: at,
        updated_at: at,
    };
    project.id = project
        .insert_serial(&app.db)
        .await
        .map_err(|error| if is_duplicate(&error) { taken() } else { error.into() })?;
    crate::info!("Project created.", { "project_id": project.id, "namespace_account_id": namespace });
    Ok(project)
}

pub async fn change(app: &State, project: &mut Project, name: Option<String>, input: Input) -> Result<()> {
    let provider = input.ai_provider.unwrap_or_else(|| project.ai_provider.clone());
    let same_provider = provider == project.ai_provider;
    let model = input.ai_model.or_else(|| same_provider.then(|| project.ai_model.clone()));
    project.ai_model = provider_and_model(&provider, model.as_deref())?.1;
    project.ai_provider = provider;
    if let Some(name) = name {
        project.name = name;
    }
    if input.description.is_some() {
        project.description = input.description;
    }
    let changes = vec![
        ("name", project.name.to_val()),
        ("description", project.description.to_val()),
        ("ai_provider", project.ai_provider.to_val()),
        ("ai_model", project.ai_model.to_val()),
    ];
    update(&app.db, Project::TABLE, changes, "WHERE id = ?", vals![project.id])
        .await
        .map_err(|error| if is_duplicate(&error) { taken() } else { error.into() })?;
    crate::info!("Project settings updated.", { "project_id": project.id });
    Ok(())
}

/// An empty text removes the description.
pub async fn describe(app: &State, project: &mut Project, description: String) -> Result<()> {
    project.description = Some(description).filter(|text| !text.is_empty());
    let changes = vec![("description", project.description.to_val())];
    update(&app.db, Project::TABLE, changes, "WHERE id = ?", vals![project.id]).await?;
    crate::info!("Project description updated.", { "project_id": project.id });
    Ok(())
}

pub async fn delete(app: &State, project: &Project) -> Result<()> {
    (&app.db).run("DELETE FROM projects WHERE id = ?", vals![project.id]).await?;
    Ok(())
}

/// Adds languages to every file of the named projects, or of all of them when none is named.
pub async fn add_languages_across(
    app: &App,
    namespace: Id,
    holder: Holder,
    projects: Option<&[i64]>,
    langs: &[String],
) -> Result<Value> {
    let mut values = vals![namespace];
    let mut rest = "WHERE namespace_account_id = ?".to_owned();
    if let Some(ids) = projects {
        rest.push_str(&format!(" AND id IN ({})", marks(ids.len())));
        values.extend(ids.iter().map(Field::to_val));
    }
    let projects = Project::find(&app.db, &format!("{rest} ORDER BY id ASC"), values).await?;
    if projects.is_empty() {
        return Err(AppError::bad_request("No project in this namespace matched that request."));
    }
    let (mut applied, mut skipped) = (Vec::new(), Vec::new());
    for project in &projects {
        let files = File::find(&app.db, "WHERE project_id = ? ORDER BY created_at ASC", vals![project.id]).await?;
        if files.is_empty() {
            skipped.push(json!({ "project_id": project.id, "reason": "This project has no files yet." }));
        }
        for mut file in files {
            match add_languages(app, Scope { project, holder }, &mut file, langs).await {
                Ok(added) => applied.push(json!({
                    "project_id": project.id, "file_id": file.id, "filename": file.filename, "added": added,
                })),
                Err(error) if error.is_internal() => return Err(error),
                Err(error) => {
                    skipped.push(json!({ "project_id": project.id, "file_id": file.id, "reason": error.message }));
                }
            }
        }
    }
    crate::info!("Languages added across projects.", {
        "namespace_account_id": namespace, "project_count": projects.len(), "applied_count": applied.len(),
    });
    Ok(json!({ "applied": applied, "skipped": skipped }))
}
