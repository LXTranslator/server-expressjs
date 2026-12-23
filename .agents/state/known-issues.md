---
name: Known Issues
description: Defects and limits that hold in this repository today.
tags: [agents/state]
updated: 2026-12-23
---

# Known Issues

## Security

- `cargo audit` reports no vulnerability and one warning: `chrono` is unmaintained (RUSTSEC-2026-0543). SQLx uses it too, so replacing it here alone gains nothing. Checked on 2026-12-23.

## Limits

- No migration system. See [[schema-changes]].
- No CI workflow.
- The tests run on SQLite only. See [[schema-changes]].
- Self hosted GitLab and GitHub Enterprise Server cannot be sign in providers, because [[ssrf]] refuses a configurable base URL.
- Usage records are never deleted while their account exists, so `api_usage_logs` only grows.
- A file that was being translated when the process was killed, rather than stopped, stays `PROCESSING` until somebody runs it again.
