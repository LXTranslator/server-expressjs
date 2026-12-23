---
name: Broken Access Control
description: Deny by default authorization enforced through namespace resolution in the LXTranslator server.
tags: [agents/domain, area/security]
updated: 2026-12-23
---

# Broken Access Control

## The model

Everything in this system hangs off a namespace account, so authorization
reduces to one question: may this account act on this namespace, and at what
role? Answering it in one place is what keeps the rule consistent.

```
Access         { namespace, role }   src/modules/namespaces/service.rs
ProjectAccess  resolves upward to the above   src/modules/projects/access.rs
FileAccess     resolves upward to the above   src/modules/projects/access.rs
```

Each one is an Axum extractor, and `find` does the same outside a route, as the assistant's
tools need.

## Rules

1. **Deny by default.** Access requires either owning the personal namespace or
   holding a membership row. Nothing is inferred from the request.
2. **Resolve upward, never sideways.** A project is fetched, then its namespace
   is authorised. Never query by an identifier taken from the request and assume
   ownership.
3. **Resolve once per request.** The handler takes the extractor as an argument. Do not
   repeat the check inside a handler; repetition is where inconsistencies start.
4. **Return 404, not 403, when a 403 would confirm existence.** A caller who is
   not a member of an organization is told it does not exist.
5. **Roles are ranked, and rank is compared, not equality.**
   `Access::require` uses `Role::rank`. `OWNER` outranks `ADMIN`
   outranks `MEMBER`.
6. **Nobody grants a role above their own.** Checked on both invitation and role
   change.
7. **An organization always keeps one owner.** Removal and demotion both count
   remaining owners first.
8. **Scope every write by its parent.** Credential and file updates carry the
   parent in the `WHERE` clause, so a guessed identifier from another
   namespace matches nothing.

## When adding a route

- Take `Access`, `ProjectAccess` or `FileAccess` in the handler.
- Decide the minimum role and call `require` or `require_admin`.
- Add a test that a non member receives 404 and that a plain member cannot
  perform a privileged action. `tests/accounts.rs` is the pattern.
