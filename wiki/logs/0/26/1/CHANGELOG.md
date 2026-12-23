# 0.26.1

2026-12-23. Saving a translated file takes far fewer database statements, and the largest
services are split by responsibility. No endpoint, response, table, setting or dependency
changed, so an existing deployment has nothing to do.

## Changed

- Saving a translated file reads existing translations in batches and inserts new rows 500
  at a time. On a local PostgreSQL 16, a new file with 2,000 keys in 5 languages went from
  22,005 statements and 10 to 15 seconds to 29 statements and under 1 second. A rerun that
  changes every translation is about twice as fast, because a changed row is still updated
  on its own.
- While a run saves, the translations it may overwrite are locked. Someone saving a
  correction to that file waits for the run to commit.
- `file.service.ts` keeps the file rules. The content checks, the archived copy and the
  pipeline run moved to `file.content.ts`, `file.archive.ts` and `file.pipeline.ts`.
- The login challenge moved from `mfa.service.ts` to `mfaChallenge.service.ts`.
- Choosing and decrypting AI credentials moved from `accountKey.service.ts` to
  `credentialChain.service.ts`.
- The agent docs moved to `.agents/state/`, `history/`, `decisions/`, `architecture/` and
  `knowledge/`. Anyone who linked to `.agents/index/`, `.agents/memory/` or `.agents/wiki/`
  should start from `AGENTS.md` instead.

## Security

`npm audit` reports 13 advisories in dependencies, 1 of them critical. They were present
before this release, which does not fix them.
