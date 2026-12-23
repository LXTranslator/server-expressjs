---
name: add-feature-module
description: Adds an API feature module under src/modules in this server, from schema to mounted router and tests. Use it only when AGENTS.md, another agent doc or the user names it.
metadata:
  tags: agents/skill area/backend
  updated: "2026-12-23"
---

# Add a Feature Module

Adds one feature to the API in the layout every existing module uses.

## When to Use

A new resource or endpoint group that no module under `src/modules/` owns yet.

## Steps

1. Create `src/modules/<feature>/`:

   ```
   <feature>.routes.ts      route definitions, middleware wiring
   <feature>.controller.ts  HTTP translation only (optional for small modules)
   <feature>.service.ts     the rules, testable without a request object
   <feature>.schemas.ts     strict zod schemas
   ```

2. Mount the router in `src/routes/index.ts`.
3. If the feature stores data, read [[schema-changes]] before touching a model.
4. Add tests in `tests/`, built on `tests/helpers/testApp.ts`.

The rules the module must keep are in [[repository]].

## Verification

`npm test` passes.
