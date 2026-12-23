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
   mod.rs       one `//!` line and the module list
   handlers.rs  routes, input rules and replies
   service.rs   the rules of the feature, which never read a request
   ```

2. Add the module to `src/modules/mod.rs`, and mount its router in `src/app.rs` or in the
   router of the module that owns its path.
3. If the feature stores data, read [[schema-changes]] before touching a table.
4. Add tests in `tests/`, built on `tests/common/mod.rs`.

The rules the module must keep are in [[repository]].

## Verification

`cargo test` passes and `cargo clippy --all-targets` reports nothing.
