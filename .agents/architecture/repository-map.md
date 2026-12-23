---
name: Repository Map — server-axum
description: Orientation for an agent working in server-axum — what lives where, the commands, entry points, generated paths and known gotchas.
tags: [agents/domain, area/architecture]
updated: 2026-12-23
---

# Repository Map — server-axum

Read this before touching anything. It says where things are and how to run them. The
underlying facts about the system live in `wiki/` and are linked rather than repeated;
the rules live in [[repository]].

## What this repository is

`lxtranslator_server`, the Axum backend for LXTranslator. It accepts JSON locale
files, normalises them to an English master, translates them through a configurable AI
provider, and serves the results back with change tracking. It was an Express server named
`server-expressjs` until [[2026-12-23-axum-port]].

## Commands

```bash
cargo run                     # compile, then serve http://localhost:4000
cargo build --release         # target/release/lxtranslator_server
cargo test                    # every test, no configuration required
cargo clippy --all-targets    # lints
cargo fmt                     # layout
cargo audit                   # known advisories, needs `cargo install cargo-audit`
```

`cargo run` and `cargo test` must keep working on a clean clone with no
configuration, no database server and no vendor key. That is a hard constraint, not a
convenience — never introduce a setting that is required in development.

## Where things live

| Path | What it holds |
|---|---|
| `src/main.rs` | Process entry point. Reads the settings, connects the database, creates missing tables, then accepts traffic. Shuts down on SIGTERM. |
| `src/lib.rs` | The modules, so `tests/` can start the server too. |
| `src/app.rs` | The router and the reply helpers `ok`, `created`, `accepted` and `no_content`. |
| `src/state.rs` | `State`, what every handler shares: settings, database, HTTP client, secrets, jobs. |
| `src/config.rs` | Every setting, read in one place and driven by the single `PROD` switch. |
| `src/core/` | Validation, errors, logging, file names, hashes, ZIP and TOTP. |
| `src/infrastructure/` | `db.rs` and `models.rs`, the two schema files, `secret_box.rs`, `mailer.rs`, `oauth.rs` and `ai/`. |
| `src/middleware/` | Request context and headers, the bearer token, bodies and queries, rate limits. |
| `src/modules/` | `auth`, `accounts`, `account_keys`, `namespaces`, `orgs`, `projects`, `files`, `translations`, `export_formats`, `chat`, `usage`. |
| `tests/` | One file for each area. `common/mod.rs` starts the real server with its own database file. |

**Layering is enforced by convention and matters:** a layer may call the one below it and
never the reverse. `core` and `infrastructure` never read a request.

## Generated paths — leave them alone

`target/`, `data/` (the SQLite file), `storage/` (uploaded artefacts),
`/logs/` at the repository root. None are committed. Note that `wiki/logs/` **is**
committed — it holds the versioned change logs, and the ignore pattern is anchored to the
root so the two do not collide.

## Entry points for a change

* **A new feature** — a module under `src/modules/<feature>/` with `handlers.rs` and
  `service.rs`, mounted in `src/app.rs` or in the router of the module that owns its path. Follow
  [Add a Feature Module](../skills/add-feature-module/SKILL.md).
* **A new setting** — `src/config.rs`, and only if it is optional in development.
* **Anything touching the pipeline** — read
  [[domain]] first. Several invariants are
  subtle and easy to break.

## Gotchas

* **A query is written once for both databases.** Use `?` for every value; `db.rs` numbers them
  for PostgreSQL. A schema change is written twice. See [[schema-changes]].
* **SQLite keeps dates and identifiers as text** in the form the Express server wrote. Go
  through `Val` and `Field` in `db.rs`, or old rows stop matching.
* **Extractors run from left to right**, and the first refusal is the answer. Their order in a
  handler decides whether a caller sees 401, 404, 429 or 422.
* **`PROD=true` refuses to boot** if a required secret is missing, shorter than 32
  characters, or still carries the development placeholder marker. That is deliberate —
  do not weaken it to make a deployment start.
* **Never return a decrypted API key**, in any endpoint, at any role.
* **Never query by a request identifier and return the result.** Access resolves through
  `Access`, `ProjectAccess` or `FileAccess`; anything else is a broken object level
  authorization bug.
* **Provider base URLs are constants.** Making one configurable turns the server into an
  SSRF gadget.
* **Only the AI vendor and the provider sign in are substituted in tests**, by their offline
  mocks. Everything else runs the production code path.
