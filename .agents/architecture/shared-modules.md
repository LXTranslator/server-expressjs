---
name: Shared Modules
description: Code written once and meant to be reused, with where each piece lives.
tags: [agents/domain, area/architecture]
updated: 2026-12-23
---

# Shared Modules

Written once and meant to be reused rather than copied again:

* The extractors `Access`, `ProjectAccess` and `FileAccess` for resolving a record, and
  `Access::require_admin` for the organization ADMIN check.
* The extractors in `src/middleware/`: `Auth` for any signed in caller, `Person` for a browser
  session only, `Body`, `Query` and `Limit`.
* `Fields` and the rules in `src/core/validate.rs` for a body, a query or a tool argument.
* `src/infrastructure/db.rs` for every query, and `is_duplicate` for a unique violation.
* `src/infrastructure/ai/http.rs` for any call to an AI vendor, and `with_keys` in
  `fallback.rs` for walking the credentials.
* `complete` in `src/modules/auth/service.rs` for any route that starts a session.
* `Turn`, `done`, `refuse` and `explain` in `src/modules/chat/tools/mod.rs` for a new assistant
  tool. Its description for the model goes in `tools.json`.
* `Jobs` in `src/modules/files/jobs.rs` for running the pipeline over a file, and
  `languages.rs` beside it for checking a locale code.
* `ok`, `created`, `accepted` and `no_content` in `src/app.rs` for a reply.
