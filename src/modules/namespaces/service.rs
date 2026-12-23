//! Decides which namespaces an account may enter, and with which role.

use axum::extract::{FromRequestParts, Path};
use axum::http::request::Parts;
use serde_json::Value;
use std::collections::HashMap;

use crate::core::errors::{AppError, Result};
use crate::infrastructure::db::{Field, Id, Model};
use crate::infrastructure::models::{Account, AccountType, OrgMember, Role};
use crate::middleware::auth::Auth;
use crate::modules::accounts::service::{find_by_id, find_first};
use crate::modules::orgs::service::{accounts_by_id, find_membership};
use crate::state::{App, State};
use crate::vals;

/// The signed in account inside one namespace.
///
/// As a handler argument it reads `{namespace}` from the path and refuses anyone without
/// access, in the same words as for a namespace that does not exist.
pub struct Access {
    pub auth: Auth,
    pub namespace: Account,
    pub role: Role,
}

impl Access {
    pub fn require(&self, role: Role) -> Result<()> {
        if self.role.rank() < role.rank() {
            return Err(AppError::forbidden(format!("This action requires the {} role.", role.label())));
        }
        Ok(())
    }

    /// People administer their own namespace. An organization needs the ADMIN role.
    pub fn require_admin(&self) -> Result<()> {
        if self.namespace.kind == AccountType::Org { self.require(Role::Admin) } else { Ok(()) }
    }

    /// Finds a namespace by its handle or its identifier.
    pub async fn find(app: &State, auth: Auth, identifier: &str) -> Result<Self> {
        // A user id never holds a hyphen, so this can only be an identifier.
        let namespace = match Id::parse_str(identifier) {
            Ok(id) if identifier.contains('-') => find_by_id(&app.db, id).await?,
            _ => find_first(&app.db, "user_id = ?", vals![identifier]).await?,
        };
        Self::resolve(app, auth, namespace).await
    }

    /// Checks the account against a namespace that was found, or not.
    pub async fn resolve(app: &State, auth: Auth, namespace: Option<Account>) -> Result<Self> {
        let missing = || AppError::not_found("That namespace does not exist.");
        let namespace = namespace.ok_or_else(missing)?;
        let role = match namespace.kind {
            AccountType::User if namespace.id == auth.account.id => Role::Owner,
            AccountType::User => return Err(missing()),
            AccountType::Org => find_membership(app, namespace.id, auth.account.id).await?.ok_or_else(missing)?.role,
        };
        Ok(Self { auth, namespace, role })
    }
}

/// Reads one named part of the path.
pub async fn path_part(parts: &mut Parts, app: &App, name: &str) -> Result<String> {
    let Path(mut path) = Path::<HashMap<String, String>>::from_request_parts(parts, app)
        .await
        .map_err(|error| AppError::bad_request(error.body_text()))?;
    Ok(path.remove(name).unwrap_or_default())
}

impl FromRequestParts<App> for Access {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        let auth = Auth::from_request_parts(parts, app).await?;
        Self::find(app, auth, &path_part(parts, app, "namespace").await?).await
    }
}

/// The account's own namespace, then its organizations.
pub async fn list(app: &State, account: &Account) -> Result<Vec<Value>> {
    let with_role = |(namespace, role): (Account, Role)| {
        let mut entry = namespace.member();
        entry["role"] = role.json();
        entry
    };
    Ok(reachable(app, account).await?.into_iter().map(with_role).collect())
}

pub async fn reachable(app: &State, account: &Account) -> Result<Vec<(Account, Role)>> {
    let memberships = OrgMember::find(&app.db, "WHERE user_account_id = ?", vals![account.id]).await?;
    let ids: Vec<Id> = memberships.iter().map(|membership| membership.org_account_id).collect();
    let mut organizations = accounts_by_id(app, &ids).await?;
    let mut namespaces = vec![(account.clone(), Role::Owner)];
    namespaces.extend(
        memberships.iter().filter_map(|entry| Some((organizations.remove(&entry.org_account_id)?, entry.role))),
    );
    Ok(namespaces)
}
