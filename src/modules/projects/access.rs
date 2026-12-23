//! Finds the project or file in the path and checks that the account may enter it.

use axum::extract::FromRequestParts;
use axum::http::request::Parts;

use crate::core::errors::{AppError, Result};
use crate::infrastructure::db::{Id, Model};
use crate::infrastructure::models::{File, Project};
use crate::middleware::auth::Auth;
use crate::modules::account_keys::credentials::Holder;
use crate::modules::accounts::service::find_by_id;
use crate::modules::files::service::Scope;
use crate::modules::namespaces::service::{Access, path_part};
use crate::state::{App, State};
use crate::vals;

pub struct ProjectAccess {
    pub access: Access,
    pub project: Project,
}

pub struct FileAccess {
    pub access: Access,
    pub project: Project,
    pub file: File,
}

fn no_project() -> AppError {
    AppError::not_found("That project does not exist.")
}

impl ProjectAccess {
    /// Finds a project by its number, as text.
    pub async fn find(app: &State, auth: Auth, id: &str) -> Result<Self> {
        Self::resolve(app, auth, parse_project_id(id).ok_or_else(no_project)?).await
    }

    async fn resolve(app: &State, auth: Auth, id: i64) -> Result<Self> {
        let project = Project::first(&app.db, "WHERE id = ?", vals![id]).await?.ok_or_else(no_project)?;
        let namespace = find_by_id(&app.db, project.namespace_account_id).await?;
        Ok(Self { access: Access::resolve(app, auth, namespace).await?, project })
    }
}

impl FileAccess {
    pub async fn find(app: &State, auth: Auth, id: &str) -> Result<Self> {
        let missing = || AppError::not_found("That file does not exist.");
        let id = Id::parse_str(id).map_err(|_| missing())?;
        let file = File::first(&app.db, "WHERE id = ?", vals![id]).await?.ok_or_else(missing)?;
        let ProjectAccess { access, project } = ProjectAccess::resolve(app, auth, file.project_id).await?;
        Ok(Self { access, project, file })
    }

    pub fn scope(&self) -> Scope<'_> {
        Scope { project: &self.project, holder: self.access.key_holder() }
    }
}

impl Access {
    pub fn key_holder(&self) -> Holder {
        Holder::new(&self.namespace, &self.auth.account)
    }
}

/// Reads a project number, written the one usual way.
pub fn parse_project_id(raw: &str) -> Option<i64> {
    raw.parse().ok().filter(|id: &i64| *id > 0 && raw.len() <= 15 && id.to_string() == raw)
}

impl FromRequestParts<App> for ProjectAccess {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        let auth = Auth::from_request_parts(parts, app).await?;
        Self::find(app, auth, &path_part(parts, app, "project").await?).await
    }
}

impl FromRequestParts<App> for FileAccess {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        let auth = Auth::from_request_parts(parts, app).await?;
        Self::find(app, auth, &path_part(parts, app, "file").await?).await
    }
}
