---
name: Repository Rules — server-axum
description: Rules specific to the LXTranslator server — layer boundaries, the non negotiables, coding style and the test approach.
tags: [agents/domain, area/conventions]
updated: 2026-12-23
---

# Repository Rules — server-axum

Rules that hold for this repository only.

## Project shape

Axum backend for a translation management application. Rust 1.95 or newer, edition 2024, Tokio,
and SQLx over PostgreSQL in production and SQLite otherwise. The reasons are in
[[0002-rust-and-axum]].

```
src/config.rs        settings, driven by the single PROD switch
src/core/            utilities: validation, errors, logging, file names, hashes
src/infrastructure/  database, encryption, mail, AI vendors, provider sign in
src/middleware/      what a request passes before its handler
src/modules/         one folder for each part of the product
src/app.rs           puts the routes together
src/state.rs         what every handler shares
tests/               starts a real server and calls it over HTTP
```

**A layer may call the one below it and never the reverse.** `core` and `infrastructure`
must never read a request.

## Non negotiable rules

1. **Run with no configuration.** `cargo run` and `cargo test` must keep
   working on a clean clone. Never introduce a setting that is required in development.
2. **`PROD=true` means production.** PostgreSQL, no built in secrets, and a hard failure
   at boot if a required secret is missing or still a placeholder. Do not weaken those
   guards. See [[secrets-management]].
3. **English is always the master.** See
   [[domain]] before touching the pipeline.
4. **Never return a decrypted API key**, in any endpoint, at any role. See
   [[sensitive-information-disclosure]].
5. **Resolve access through `Access`, `ProjectAccess` or `FileAccess`.** Never query by a
   request identifier and return the result. See [[bola]].
6. **Every request goes through `Fields` and ends with `finish()`.** Undeclared fields must
   fail validation, not be ignored. See [[bopla]].
7. **Translations run through `Jobs`.** Never translate a file while its request waits, and
   move work that keeps the processor busy, such as hashing a password, to `spawn_blocking`.
8. **Provider endpoints are constants.** Never make a base URL configurable. See
   [[ssrf]].
9. **Errors reaching a client are generic** unless the application raised them
   deliberately. See
   [[exceptional-conditions]].
10. **The API and stored data stay compatible.** The web client and existing databases depend
    on them. See [[0002-rust-and-axum]].

## Style

* `cargo fmt` decides the layout, and `cargo clippy --all-targets` stays free of warnings.
* A module starts with one `//!` line that says what it does.
* Comments explain **why**, not what. Do not narrate the next line.
* A service takes `app: &State`. A handler takes extractors, with the body last.
* snake_case in Rust, in database columns and in JSON payloads.
* Avoid dashes outside file names, directory names and branch names.

## Testing

```bash
cargo test                    # every test, no configuration required
cargo test --test accounts    # one file from tests/
cargo clippy --all-targets    # lints
cargo audit                   # known advisories, needs `cargo install cargo-audit`
```

Every change to auth, access control, uploads or credentials needs a test. Use
`tests/common/mod.rs`, which starts the real server on a free port with its own database file.
Only the AI vendor and the provider sign in are substituted, by their offline mocks, so tests
exercise the production code path.

## License

Proprietary, reserved for the LXTranslator organization. Do not add code under a license
that conflicts with it, and keep the `LICENSE` file intact. Dependency policy is in
[[supply-chain]].
