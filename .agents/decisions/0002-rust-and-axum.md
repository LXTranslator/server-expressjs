---
name: Rust and Axum
description: Why the server is written in Rust with Axum, and what must stay compatible.
tags: [agents/decision]
date: 2026-12-23
status: accepted
---

# 0002: Rust and Axum

## Context

The owner asked for the Express server to be rewritten in Rust with Axum, and for the repository
to become `server-axum`. The web client and existing databases are already in use.

## Decision

- One binary crate at the repository root, `src/*.rs`, on Axum, Tokio and SQLx.
- The HTTP contract does not change: paths, status codes, field names, messages and headers.
- Existing data stays readable: the same tables and columns, bcrypt hashes, token hashes, the
  `v1` secret envelope, and the text form SQLite keeps dates and identifiers in.
- The same `.env` names, defaults and port.
- One query layer, `src/infrastructure/db.rs`, serves PostgreSQL and SQLite. There is no ORM.
- One cryptography provider, `aws-lc-rs`, for hashing, AEAD, JWT and every TLS connection.

## Consequences

- Node.js is no longer needed to run, build or test the server.
- A schema change is written twice, in `schema_postgres.sql` and `schema_sqlite.sql`.
- Translation jobs run as Tokio tasks. There are no worker threads to recycle.
