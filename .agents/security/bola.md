---
name: Broken Object Level Authorization
description: Verify ownership of every referenced record on every API call in the LXTranslator server.
tags: [agents/domain, area/security]
updated: 2026-12-23
---

# Broken Object Level Authorization

The silent identifier swap: a caller changes an identifier in a URL and reaches
a record belonging to somebody else. Every endpoint that accepts an identifier
is a candidate.

Project identifiers are sequential integers, so a caller can enumerate them
without guessing. That is not the flaw and never was: authorization here has
never depended on an identifier being unpredictable, only on resolving
ownership before returning anything. Treat a guessable identifier as the normal
case rather than the dangerous one.

## Rules

1. **Never query by a request identifier alone and return the result.** Always
   resolve ownership first.

   ```rust
   // Wrong: any authenticated caller reaches any project.
   async fn show(State(app): State<App>, Path(id): Path<i64>) -> Reply {
       let project = Project::first(&app.db, "WHERE id = ?", vals![id]).await?;

   // Right: the extractor resolves upward to the namespace and authorises it.
   async fn show(access: ProjectAccess) -> Reply {
       let project = access.project;
   ```

2. **Scope nested writes by their parent.** Updating a credential filters on
   both the key id and the account id, so an identifier from another namespace
   matches nothing:

   ```rust
   ApiKey::first(&app.db, "WHERE id = ? AND account_id = ?", vals![key_id, account])
   ```

   The same pattern applies to translations, which are scoped by their file, and
   to memberships, which are scoped by their organization.

3. **404, not 403.** When a 403 would confirm that a record exists, return 404.

4. **Resolve in the extractor, not in the handler.** A handler that takes a namespace, a
   project or a file from its path and does its own lookup is a defect.

## Endpoints that carry an identifier

| Identifier | Resolver |
|---|---|
| `{namespace}` | `Access` |
| `{project}` | `ProjectAccess`, which rejects anything that is not a positive integer before it reaches the database |
| `{file}` | `FileAccess` |
| `{key}` | Scoped by its account or its file in the query |
| `{translation}` | Scoped by its file through its key |
| `{member}` | Scoped by `org_account_id` in the query |

## Verification

`tests/accounts.rs`, `tests/translation.rs` and `tests/assistant.rs` assert that an unrelated
account receives 404. Add a case beside them for every new identifier bearing route.
