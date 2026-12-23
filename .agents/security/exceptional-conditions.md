---
name: Mishandling of Exceptional Conditions
description: Handle every error without leaking internal detail to clients in the LXTranslator server.
tags: [agents/domain, area/security]
updated: 2026-12-23
---

# Mishandling of Exceptional Conditions

## The rule

Only errors the application raised deliberately are described to a client.
Anything else becomes a generic message, with the full detail logged server
side.

Every handler ends with `Result<_, AppError>`. `AppError::into_response` in
`src/core/errors.rs` writes the reply: an internal error gets one fixed sentence, and every
other kind shows its message.

## Rules

1. **Return a typed error from `src/core/errors.rs`**, such as `AppError::not_found`.
2. **Put internal detail in `AppError::internal` only.** Its text is logged and never sent. The
   text of every other kind goes straight to the client. Database messages, stack traces and vendor response bodies do not
   belong there.
3. **A vendor error body is logged, never returned.** The provider adapters read
   the body for the operator log and raise a categorised `ProviderError` with a
   message of our own wording.
4. **A database error becomes an internal error** through `From<sqlx::Error>`, so `?` is safe
   on any query.
5. **Do not panic on anything a request can cause.** Use `expect` only for what the code itself
   guarantees, and say why in its message. A panic ends the connection with no answer.
6. **File processing never returns an error.** It records `FAILED` and a client safe
   message on the file, because the HTTP response has usually already been sent.
7. **A failed boot is fatal.** It is logged and the process exits with a failure.

## When adding a failure path

Ask what the client learns from the message. If the answer includes anything
about the schema, the filesystem or a third party, rewrite it.
