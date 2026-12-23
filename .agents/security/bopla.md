---
name: Broken Object Property Level Authorization
description: Prevent mass assignment and excessive data exposure in the LXTranslator server.
tags: [agents/domain, area/security]
updated: 2026-12-23
---

# Broken Object Property Level Authorization

Two failure modes: accepting a property the caller should not be able to set,
and returning a property the caller should not be able to read.

## Mass assignment

1. **Every request schema is strict.** `Fields::finish` refuses a field that no rule read,
   with 422, rather than being silently ignored. This is what stops a
   registration payload from carrying `type: "ORG"` or a membership payload from
   carrying an unexpected privilege field.
2. **A handler never sees the raw payload.** `Body` keeps it private and gives out `Fields`
   only, so a handler can use nothing but the values its rules returned.
3. **Name every column an update changes.** Column names are written in the code and never
   come from a request:

   ```rust
   let changes = vec![("display_name", input.display_name.to_val())];
   update(&app.db, Account::TABLE, changes, "WHERE id = ?", vals![account.id]).await?;
   ```

4. **Privileged columns are set by the server, never by the payload.** `type` is
   hard coded to `USER` on registration. `role` comes from an enum and is
   additionally capped by the caller's own rank.

## Excessive data exposure

1. **Serialisation is an explicit allowlist.** Every model a client sees has a `public`
   method, and an account has a narrower `member`. Never derive `Serialize` on a model; a column
   added later would leak by simply existing.
2. **`password_hash` appears in no serializer.**
3. **`api_key` appears in no serializer.** Responses carry `masked_key` instead.
4. **Organization members see less than owners do.** `member` omits the
   email address.

## When adding a column

Decide immediately whether it belongs in `public`. If it is sensitive, add
its name to the logger's redaction list at the same time.
