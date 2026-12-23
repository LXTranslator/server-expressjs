---
name: Security Logging and Alerting
description: Log security relevant events with sensitive values redacted in the LXTranslator server.
tags: [agents/domain, area/security]
updated: 2026-12-23
---

# Security Logging and Alerting

## What is logged

| Event | Level | Location |
|---|---|---|
| Account registered, login succeeded or failed, account locked | info / warn | `auth/service.rs` |
| Password reset requested and completed | info | `auth/service.rs` |
| Second factor enabled, removed, accepted, rejected | info / warn | `auth/mfa.rs`, `auth/service.rs` |
| Provider account linked, unlinked, refused | info / warn | `auth/oauth.rs` |
| Session or API token revoked | info | `auth/sessions.rs` |
| Settings token denied | warn | `accounts/service.rs` |
| Organization membership changes | info | `orgs/service.rs` |
| Credential added, updated, removed, reordered | info | `account_keys/service.rs` |
| Credential failed to decrypt | error | `account_keys/credentials.rs` |
| File created, processed, failed | info / error | `files/service.rs`, `files/jobs.rs` |
| Request refused | warn | `src/middleware/context.rs` |
| Request failed, with the internal detail | error | `src/middleware/context.rs` |

Locations without `src/` are under `src/modules/`.

## Rules

1. **Redaction happens at the sink, not the call site.**
   `src/core/logger.rs` walks every logged object and replaces any field whose
   name resembles a password, token, key, secret, credential or authorization
   header. Redacting centrally means a new call site cannot forget.
2. **Never log a request body wholesale.** Log the specific fields that matter.
3. **Never log an API key, a JWT, or a reset link.** The console mail transport
   logs a reset link at `debug` only, so it never reaches a shipped log at the
   default level.
4. **Log identifiers, not contents.** An account id is useful; an email address
   in every line is unnecessary exposure.
5. **Logs are structured JSON on one line**, with a `requestId` that ties every
   line for a request together.
6. **Errors go to stderr, everything else to stdout**, so a container runtime
   can separate them.

## Alerting

The application emits the signal; the deployment decides what to do with it.
Recommended alerts:

- A spike in `Account locked` — credential stuffing in progress.
- Any `A stored account API key could not be decrypted` — likely a botched passphrase
  rotation.
- A sustained rate of `Request failed.` at level `error` — a regression in production.
- `File processing failed.` recurring — a defect in the pipeline or a provider outage.

## When adding a log line

Include enough context to investigate without including anything that would
itself be a finding if the log leaked.
