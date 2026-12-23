---
name: Project Status
description: What this repository provides now, its version, and the health of its build and tests.
tags: [agents/state]
updated: 2026-12-23
---

# Project Status

## Snapshot

`lxtranslator_server`, version 0.26.1, proprietary. Node.js 20 or newer, strict TypeScript compiled to CommonJS, Express 5, Sequelize 6
(PostgreSQL when `PROD=true`, SQLite otherwise), Jest with Supertest.

## Capabilities

- Accounts, organizations and namespaces, with password sign in, an optional TOTP second factor, and linked github.com and gitlab.com sign in.
- Projects, files and translations, with export formats and consistency checks.
- The assistant in `src/modules/chat/`, and usage records.

## Build and Test Health

Checked on 2026-12-23: the type check is clean and all 605 tests in 20 suites pass, apart from the one intermittent failure in [[known-issues]].

## Last Change

[[2026-12-23-code-structure]]
