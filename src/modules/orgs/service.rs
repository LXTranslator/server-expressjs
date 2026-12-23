//! Creating, changing and deleting organizations and their members.

use std::collections::HashMap;

use serde_json::Value;

use crate::core::errors::{AppError, Result};
use crate::infrastructure::db::{Exec, Field, Id, Model, count, marks, update};
use crate::infrastructure::models::{Account, AccountType, OrgMember, Role};
use crate::infrastructure::secret_box::random_token;
use crate::modules::accounts::service::{self as accounts, Profile, find_first};
use crate::modules::auth::password;
use crate::modules::namespaces::service::Access;
use crate::state::State;
use crate::vals;

pub async fn create(app: &State, creator: Id, mut organization: Account) -> Result<Account> {
    // Nobody signs in as an organization, so its password is random and forgotten.
    let unusable = random_token::<32>();
    let hash = password::hash(&unusable, app.config.security.bcrypt_rounds);
    accounts::create(app, &mut organization, hash).await?;
    OrgMember::new(organization.id, creator, Role::Owner).insert(&app.db).await?;
    crate::info!("Organization created.", {
        "organizationId": organization.id.to_string(), "creatorId": creator.to_string(),
    });
    Ok(organization)
}

fn require_org(access: &Access, message: &str) -> Result<()> {
    if access.namespace.kind == AccountType::Org { Ok(()) } else { Err(AppError::bad_request(message)) }
}

pub async fn change_profile(app: &State, access: &mut Access, profile: Profile) -> Result<()> {
    require_org(access, "Only organization namespaces have organization settings.")?;
    access.require(Role::Admin)?;
    let id = access.namespace.id;
    if let Some(email) = &profile.email {
        accounts::ensure_free(app, "email", email, id, "That email address is already registered.").await?;
    }
    let email_changed = profile.email.is_some();
    accounts::change_profile(app, &mut access.namespace, profile).await?;
    crate::info!("Organization profile updated.", { "organizationId": id.to_string(), "emailChanged": email_changed });
    Ok(())
}

pub async fn list_members(app: &State, access: &Access) -> Result<Vec<Value>> {
    require_org(access, "Only organization namespaces have members.")?;
    let rest = "WHERE org_account_id = ? ORDER BY created_at";
    let members = OrgMember::find(&app.db, rest, vals![access.namespace.id]).await?;
    let ids: Vec<Id> = members.iter().map(|member| member.user_account_id).collect();
    let accounts = accounts_by_id(app, &ids).await?;
    Ok(members.iter().map(|member| member.public(accounts.get(&member.user_account_id))).collect())
}

/// Reads several accounts at once.
pub async fn accounts_by_id(app: &State, ids: &[Id]) -> Result<HashMap<Id, Account>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rest = format!("WHERE id IN ({})", marks(ids.len()));
    let rows = Account::find(&app.db, &rest, ids.iter().map(Field::to_val).collect()).await?;
    Ok(rows.into_iter().map(|account| (account.id, account)).collect())
}

pub async fn add_member(app: &State, access: &Access, identifier: &str, role: Option<Role>) -> Result<Value> {
    require_org(access, "Only organization namespaces have members.")?;
    access.require(Role::Admin)?;
    let identifier = identifier.to_lowercase();
    let condition = "(user_id = ? OR email = ?) AND type = ?";
    let invitee = find_first(&app.db, condition, vals![identifier, identifier, AccountType::User])
        .await?
        .ok_or_else(|| AppError::not_found("No account matches that user id or email address."))?;
    let duplicate = || AppError::conflict("That account is already a member of this organization.");
    if find_membership(app, access.namespace.id, invitee.id).await?.is_some() {
        return Err(duplicate());
    }
    let role = role.unwrap_or(Role::Member);
    access.require(role)?;
    let membership = OrgMember::new(access.namespace.id, invitee.id, role);
    membership
        .insert(&app.db)
        .await
        .map_err(|error| if crate::infrastructure::db::is_duplicate(&error) { duplicate() } else { error.into() })?;
    crate::info!("Organization member added.", {
        "organizationId": access.namespace.id.to_string(), "memberId": invitee.id.to_string(), "role": role.label(),
    });
    Ok(membership.public(Some(&invitee)))
}

pub async fn find_membership(app: &State, organization: Id, account: Id) -> Result<Option<OrgMember>> {
    let rest = "WHERE org_account_id = ? AND user_account_id = ?";
    Ok(OrgMember::first(&app.db, rest, vals![organization, account]).await?)
}

/// Finds a member of this organization by an identifier the client sent.
async fn find_member(app: &State, access: &Access, id: &str) -> Result<OrgMember> {
    let missing = || AppError::not_found("That member does not belong to this organization.");
    let id = Id::parse_str(id).map_err(|_| missing())?;
    let rest = "WHERE id = ? AND org_account_id = ?";
    OrgMember::first(&app.db, rest, vals![id, access.namespace.id]).await?.ok_or_else(missing)
}

async fn keep_one_owner(app: &State, access: &Access) -> Result<()> {
    let query = "FROM org_members WHERE org_account_id = ? AND role = ?";
    if count(&app.db, query, vals![access.namespace.id, Role::Owner]).await? <= 1 {
        return Err(AppError::forbidden("An organization must keep at least one owner."));
    }
    Ok(())
}

pub async fn change_role(app: &State, access: &Access, member_id: &str, role: Role) -> Result<Value> {
    access.require(Role::Admin)?;
    access.require(role)?;
    let mut member = find_member(app, access, member_id).await?;
    if member.role == Role::Owner && role != Role::Owner {
        keep_one_owner(app, access).await?;
    }
    update(&app.db, OrgMember::TABLE, vec![("role", role.to_val())], "WHERE id = ?", vals![member.id]).await?;
    member.role = role;
    crate::info!("Organization member role changed.", {
        "organizationId": access.namespace.id.to_string(), "memberId": member_id, "role": role.label(),
    });
    let account = accounts::find_by_id(&app.db, member.user_account_id).await?;
    Ok(member.public(account.as_ref()))
}

pub async fn remove_member(app: &State, access: &Access, member_id: &str) -> Result<()> {
    let member = find_member(app, access, member_id).await?;
    // Anyone may leave. Only an administrator removes someone else.
    if member.user_account_id != access.auth.account.id {
        access.require(Role::Admin)?;
    }
    if member.role == Role::Owner {
        keep_one_owner(app, access).await?;
    }
    (&app.db).run("DELETE FROM org_members WHERE id = ?", vals![member.id]).await?;
    crate::info!("Organization member removed.", {
        "organizationId": access.namespace.id.to_string(), "memberId": member_id,
    });
    Ok(())
}

/// Deletes the organization and, through the database, everything in it.
pub async fn delete(app: &State, access: &Access, confirmation: &str) -> Result<()> {
    require_org(
        access,
        "Only organization namespaces can be deleted here. A personal namespace is tied to your account.",
    )?;
    access.require(Role::Owner)?;
    let namespace = &access.namespace;
    if confirmation != namespace.user_id {
        return Err(AppError::bad_request("The confirmation does not match this organization identifier."));
    }
    let projects = count(&app.db, "FROM projects WHERE namespace_account_id = ?", vals![namespace.id]).await?;
    crate::warn!("Organization deleted.", {
        "organizationId": namespace.id.to_string(), "userId": namespace.user_id, "projectCount": projects,
    });
    (&app.db).run("DELETE FROM accounts WHERE id = ?", vals![namespace.id]).await?;
    Ok(())
}
