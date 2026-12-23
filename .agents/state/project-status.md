---
name: Project Status
description: What this repository provides now, its version, and the health of its build and tests.
tags: [agents/state]
updated: 2026-12-23
---

# Project Status

## Snapshot

`lxtranslator_server`, version 0.27.0, proprietary. Rust 1.95 or newer, Axum, Tokio and SQLx
(PostgreSQL when `PROD=true`, SQLite otherwise).

## Capabilities

- Accounts, organizations and namespaces, with password sign in, an optional TOTP second factor, and linked github.com and gitlab.com sign in.
- Projects, files and translations, with export formats and consistency checks.
- The assistant in `src/modules/chat/`, and usage records.

## Build and Test Health

Checked on 2026-12-23: Clippy is clean, all 75 tests pass, and the Docker image builds and answers.

## Last Change

[[2026-12-23-axum-port]]
