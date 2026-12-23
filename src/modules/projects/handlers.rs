//! Routes under `/projects`, and the project routes of a namespace.

use std::sync::LazyLock;

use axum::Router;
use axum::extract::State;
use axum::routing::{get, patch, post};
use regex::Regex;
use serde_json::json;

use super::access::ProjectAccess;
use super::service::{self, Input};
use crate::app::{Reply, accepted, created, no_content, ok};
use crate::core::validate::{Boolean, Fields, List, Text, integer, text};
use crate::middleware::body::Body;
use crate::middleware::rate_limit::{Limit, UPLOAD};
use crate::modules::files::languages;
use crate::modules::files::service::{self as files, Scope};
use crate::modules::files::upload::Upload;
use crate::modules::namespaces::service::Access;
use crate::state::App;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/{project}", get(show).delete(delete))
        .route("/{project}/settings", patch(change))
        .route("/{project}/description", get(description).put(describe))
        .route("/{project}/files", get(list_files).post(upload))
}

pub fn namespace_routes() -> Router<App> {
    Router::new()
        .route("/{namespace}/projects", get(list).post(create))
        .route("/{namespace}/languages", post(add_languages))
}

fn name() -> Text {
    static PATTERN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new("^[A-Za-z0-9 ._-]+$").expect("the project name pattern compiles"));
    text()
        .min(1, "Enter a project name.")
        .max_or(100, "The project name must be 100 characters or fewer.")
        .matches(&PATTERN, "The project name may contain only letters, digits, spaces, dots, underscores and hyphens.")
}

fn read(fields: &mut Fields) -> Input {
    Input {
        description: fields.optional("description", &text().max(500)),
        ai_provider: fields.optional("ai_provider", &text().max(50)),
        ai_model: fields.optional("ai_model", &text().max(100)),
    }
}

async fn list(State(app): State<App>, access: Access) -> Reply {
    ok(json!({ "projects": service::list(&app, access.namespace.id).await? }))
}

async fn create(State(app): State<App>, access: Access, body: Body) -> Reply {
    let mut fields = body.fields()?;
    let name = fields.required("name", &name());
    let input = read(&mut fields);
    fields.finish()?;
    access.require_admin()?;
    let project = service::create(&app, access.namespace.id, access.key_holder(), name, input).await?;
    created(json!({ "project": project.public() }))
}

async fn add_languages(State(app): State<App>, access: Access, _: Limit<UPLOAD>, body: Body) -> Reply {
    let mut fields = body.fields()?;
    let langs = fields.required("target_langs", &languages::to_add());
    let rule = List {
        item: integer(1, i64::MAX),
        min: (1, "Too small: expected array to have >=1 items"),
        max: (50, "Too big: expected array to have <=50 items"),
    };
    let projects = fields.optional("project_ids", &rule);
    let everywhere = fields.optional("all_projects", &Boolean).unwrap_or(false);
    let message = "Name the projects, or set all_projects.";
    fields.ensure(everywhere || projects.is_some(), Some("project_ids"), message);
    fields.finish()?;
    access.require_admin()?;
    let projects = projects.filter(|_| !everywhere);
    let holder = access.key_holder();
    accepted(service::add_languages_across(&app, access.namespace.id, holder, projects.as_deref(), &langs).await?)
}

async fn show(ProjectAccess { access, project }: ProjectAccess) -> Reply {
    ok(json!({
        "project": project.public(),
        "namespace": access.namespace.member(),
        "role": access.role.label(),
    }))
}

async fn change(State(app): State<App>, mut found: ProjectAccess, body: Body) -> Reply {
    found.access.require_admin()?;
    let mut fields = body.fields()?;
    let name = fields.optional("name", &name());
    let input = read(&mut fields);
    fields.finish()?;
    service::change(&app, &mut found.project, name, input).await?;
    ok(json!({ "project": found.project.public() }))
}

async fn description(found: ProjectAccess) -> Reply {
    description_reply(&found)
}

async fn describe(State(app): State<App>, mut found: ProjectAccess, body: Body) -> Reply {
    found.access.require_admin()?;
    let mut fields = body.fields()?;
    let description = fields.required("description", &text().max(500));
    fields.finish()?;
    service::describe(&app, &mut found.project, description).await?;
    description_reply(&found)
}

fn description_reply(found: &ProjectAccess) -> Reply {
    ok(json!({ "project_id": found.project.id, "description": found.project.description }))
}

async fn delete(State(app): State<App>, found: ProjectAccess) -> Reply {
    found.access.require_admin()?;
    service::delete(&app, &found.project).await?;
    no_content()
}

async fn list_files(State(app): State<App>, found: ProjectAccess) -> Reply {
    ok(json!({ "files": files::list(&app, found.project.id).await? }))
}

async fn upload(State(app): State<App>, found: ProjectAccess, _: Limit<UPLOAD>, upload: Upload) -> Reply {
    let mut fields = Fields::body(Some(&upload.fields))?;
    let source = fields.optional("source_lang", &languages::rule());
    let targets = fields.required("target_langs", &languages::Targets);
    fields.finish()?;
    let scope = Scope { project: &found.project, holder: found.access.key_holder() };
    let file = files::create(&app, scope, &upload.bytes, upload.name, source, targets).await?;
    accepted(json!({ "file": file.public() }))
}
