---
name: Known Issues
description: Defects and limits that hold in this repository today.
tags: [agents/state]
updated: 2026-12-23
---

# Known Issues

## Security

- `npm audit` reports 13 advisories, 1 critical and 1 high, among them `tar`. `npm run audit:security` fails. Checked on 2026-12-23; [[supply-chain]] still describes the last clean audit.
- [[ssrf]] calls the AI providers the only egress. Provider sign in also calls github.com and gitlab.com.

## Limits

- No migration system. See [[schema-changes]].
- No CI workflow.
- Self hosted GitLab and GitHub Enterprise Server cannot be sign in providers, because [[ssrf]] refuses a configurable base URL.
- `provider` on a `ProviderError` is the adapter name on a translation call and the display label on a chat or embedding call.

## Tests

- `tests/security.test.ts` "stores the key encrypted rather than in the clear" failed once in nine full runs on 2026-12-23. Its message was not captured, and the cause is not known.
