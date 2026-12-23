# 0.27.0

2026-12-23. The server is written in Rust with Axum and named `server-axum`. The API, the
database, the `.env` names and port 4000 stay the same, so the web client and existing data keep
working.

## Before you upgrade

- Build the image again, or install Rust 1.95 or newer and a C compiler. Node.js is no longer
  used.
- Replace `npm start` with `cargo run`, or with `target/release/lxtranslator_server` after
  `cargo build --release`.
- `API_USAGE_RETENTION_DAYS` is gone. It was documented to delete usage records after 90 days,
  but nothing ever deleted them. `NODE_ENV` is not read either.
- An uploaded file that was still being translated when the old server stopped keeps the status
  `PROCESSING`. Run it again from the editor.

## Changed

- A request body that is not valid JSON gets 400 instead of 500, a body of `null` gets 422, and
  a body over 1 MB gets 413.
- A malformed identifier gets 404 on PostgreSQL instead of 500.
- An optional field that is empty in a new record is `null` instead of missing.
- Paths are case sensitive, and a slash at the end of a path is not accepted.
- `?limit=` accepts decimal numbers only.
- Reordering API keys with one key named twice gets 400.
- Languages are always listed in the order of their codes.
- Internal errors no longer carry a `debug` field in development, and responses have no `ETag`.
- Files that are being translated when the server stops are marked as failed.
- `SSL_CERT_FILE` replaces `NODE_EXTRA_CA_CERTS`.

## Fixed

- Two translations that finish at the same time on SQLite no longer fail with "database is
  locked".
- An assistant answer whose conversation was deleted no longer holds up the answers behind it.

## Security

- Outgoing HTTPS, PostgreSQL and mail connections offer the post-quantum key exchange
  X25519MLKEM768 first. Incoming connections depend on the proxy in front of the server. See
  [`env.md`](../../../../environments/env.md#encryption-in-transit).
- The 13 advisories `npm audit` reported are gone with the packages. `cargo audit` reports no
  vulnerability and warns that `chrono` is unmaintained.
