---
name: Shared Modules
description: Code written once and meant to be reused, with where each piece lives.
tags: [agents/domain, area/architecture]
updated: 2026-12-23
---

# Shared Modules

Written once and meant to be reused rather than copied again:

* `requireAdmin` (`src/middleware/requireAdmin.ts`) and `assertAdmin` for the
  organization ADMIN check.
* `src/infrastructure/ai/vendorRequest.ts` for any call to an AI vendor.
* `src/modules/chat/tools/` for assistant tool definitions, with `defineArguments`
  declaring each argument once. `chat.tools.ts` keeps the ordered list and the dispatcher.
* `src/infrastructure/database/models/columns.ts` for a key, a reference or
  `created_at`.
* `src/modules/auth/auth.http.ts` for any route that starts a session.
* `defineTool` in `src/modules/chat/tools/shared.ts` for a new assistant tool, so its
  handler is typed from its argument schema.
* `src/modules/files/file.content.ts` for checking a locale document or a locale code, and
  `file.pipeline.ts` beside it for running the pipeline over a file.
* `src/infrastructure/ai/types.ts` for the shapes every AI adapter speaks.
