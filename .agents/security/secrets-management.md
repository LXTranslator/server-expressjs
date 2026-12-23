---
name: Secrets Management
description: Prevent API keys, passwords and tokens from being written into source, logs or responses in the LXTranslator server.
tags: [agents/domain, area/security]
updated: 2026-12-23
---

# Secrets Management

## Rules

1. **Never write a credential into source.** Every sensitive value is read
   through `src/config.rs`, which resolves it from the environment.
2. **`.env` is excluded from version control.** It is listed in `.gitignore` and
   `.dockerignore`. Never commit one, and never add an example file carrying a
   realistic value.
3. **Development defaults are the single exception, and they are contained.**
   `src/config.rs` holds publicly known placeholders so the server runs
   with no configuration. Every one carries the marker
   `lxtranslator_development_`, and the server refuses to boot when
   `PROD=true` if any is still in use. Do not remove those guards, and do not
   add a default that lacks the marker.
4. **Provider API keys are user data, not configuration.** They arrive through
   the API, are encrypted with `SecretBox::encrypt` before they touch the database,
   and are decrypted in exactly one function anywhere in the application:
   `load` in `src/modules/account_keys/credentials.rs`. Translation
   and the assistant both go through it. A project holds no credentials, so nothing
   below the account layer ever needs to decrypt anything.
5. **No endpoint returns a key.** `ApiKey::public` in `src/infrastructure/models.rs` names every
   field a client gets, and the encrypted key is not one of them. Client responses carry only a
   label and the last four characters.
6. **Logs are redacted at the sink.** `src/core/logger.rs` replaces any field
   whose name resembles a password, token, key, secret or authorization header.
   Redacting centrally means a new call site cannot forget.

## When adding code

- Adding a field that holds a secret? Add its name to `REDACTED` in the
  logger and leave it out of the model's `public`.
- Adding an endpoint that touches credentials? Assert in a test that the
  response body does not contain the plaintext, as
  `tests/translation.rs` does.
- Needing a new production secret? Read it with `Env::secret` or `Env::required` in the
  config, document it in `wiki/environments/env.md` with a `your_*` placeholder, and
  never give it a default.

## Verification

```bash
cargo test                     # includes credential exposure tests
git grep -nE "sk_live|sk-ant-|-----BEGIN"   # must return nothing
```
