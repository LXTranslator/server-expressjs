# Local Setup

## Requirements

* Rust 1.95 or newer, from [rustup.rs](https://rustup.rs).
* A C compiler, such as `build-essential` on Debian or the Xcode command line tools on macOS. It
  compiles SQLite and the cryptography library.

Nothing else. No database server, no vendor API key, no configuration file.

## First run

```bash
cargo run
```

The server listens on `http://localhost:4000` and stores its data in a local SQLite file
under `data/`. It boots with built in development secrets and an offline AI provider, so
it is fully exercisable without an account anywhere. The first build takes a few minutes, and
later ones take seconds.

To run the web interface against it, clone `LXTranslator/client-reactjs` and run
`npm run dev`; its dev server proxies `/api` here.

## Commands

```bash
cargo run                     # compile, then serve http://localhost:4000
cargo build --release         # the optimized program, target/release/lxtranslator_server
cargo test                    # every test
cargo test --test accounts    # one file from tests/
cargo clippy --all-targets    # lints
cargo fmt                     # layout
cargo audit                   # known advisories, after `cargo install cargo-audit`
```

## Running with no configuration is a constraint

`cargo run` and `cargo test` must keep working on a clean clone. A setting
that is *required* in development breaks that promise, so every new setting must have a
working default. The full variable list and the `PROD` switch that governs them are in
[`env.md`](env.md).

## Project layout

`src/main.rs` is the process entry point. It reads the settings, connects the database, creates
missing tables, and only then accepts traffic — failing any earlier step exits
rather than serving requests from a half configured process.

```
src/config.rs        settings, driven by the single PROD switch
src/core/            utilities that know nothing about requests or storage
src/infrastructure/  database, encryption, mail, AI vendors, provider sign in
src/middleware/      what a request passes before its handler
src/modules/         one folder for each part of the product: handlers and service
src/app.rs           puts the routes together
src/state.rs         what every handler shares
```

A layer may call the one below it and never the reverse; `core` and `infrastructure` never read
a request. The reasoning is in
[`../information/architecture.md`](../information/architecture.md).

## Tests

Unit tests sit beside the code they check. The files in `tests/` start the **real** server on a
free port, each time with its own SQLite file in a temporary folder, and call it over HTTP. Only
the AI vendor and the provider sign in are substituted, by their offline mocks, so the tests
exercise the production code path and need no configuration and no network.

`tests/quantum_safe.rs` reads what each outgoing encrypted connection offers, so an update cannot
drop the post-quantum key exchange unseen.

The tests do not cover PostgreSQL. Run the server against one before you release a change to
the database code.

## Production

Set `PROD=true` and supply real secrets. The server then requires PostgreSQL, refuses any
built in credential, and fails at boot if a required secret is missing, shorter than 32
characters, or still carries the development placeholder marker — deliberately, so a
deployment fails loudly rather than running on a publicly known key. See [`env.md`](env.md)
and [`docker.md`](docker.md).
