---
name: Code Structure
description: Task record for splitting the largest modules by responsibility and moving the agent docs to their current layout.
tags: [agents/history]
date: 2026-12-23
---

# Code Structure

## Goal

Give each large service one responsibility and stop the pipeline from sending two
statements per key and language when it saves a file. No API, table or dependency changes.

## Tasks

| # | Title | Branch | PR |
|---|---|---|---|
| 1 | Agent docs layout and repository skills | `docs/agent-memory` | #46 |
| 2 | Split `file.service.ts` by responsibility | `refactor/file-service` | #47 |
| 3 | Save translations in batches | `perf/translation-persistence` | #48 |
| 4 | Move the login challenge out of `mfa.service.ts` | `refactor/mfa-challenge` | #49 |
| 5 | Move the credential chain out of `accountKey.service.ts` | `refactor/credential-chain` | #50 |
| 6 | Release | `release/0.26.1` | #51 |

Task 1 branches from `master` and each later task from the one before it.

Baseline: 600 tests in 19 suites, all passing, and a clean type check.

## Progress

### Task 1, docs/agent-memory

- Moved the repository map to `architecture/`, past task records to `history/`, and split the
  old state file into `state/` and the domain docs it was carrying.
- Removed the index files and the connector instructions from `AGENTS.md`.
- Added the repository skills, moving their steps out of `rules/repository.md`.
- Corrected source paths that still ended in `.js` or `.jsx`, and the policy that called the second factor unimplemented.

### Task 2, refactor/file-service

`src/modules/files/file.service.ts` keeps the file rules. Moved out without edits to the code:

- `file.content.ts`: the locale code and JSON checks. `file.schemas.ts` imports these instead
  of the service.
- `file.archive.ts`: the archived copy on disk.
- `file.pipeline.ts`: running the pipeline and saving its result.

Callers import from the file that owns the function. The service keeps no forwarders.

### Task 3, perf/translation-persistence

`persistPipelineResult` reads the translations it may overwrite in batches and inserts new
rows 500 at a time. A changed row is still updated on its own.

Measured on a local PostgreSQL 16, three rounds, 2,000 keys in 5 languages:

| Run | Before | After |
|---|---|---|
| New file | 22,005 statements, 10.0 to 15.2 s | 29 statements, 0.6 to 0.7 s |
| Rerun, nothing changed | 10,005 statements, 2.0 to 5.8 s | 9 statements, about 0.3 s |
| Rerun, every translation changed | 20,005 statements, 4.8 to 12.5 s | 10,009 statements, 2.2 to 6.0 s |

Existing rows are now read ahead of the writes, so they are locked for the length of the
transaction. An editor saving one of them waits for the run to commit instead of being
overwritten.

`tests/translationPersistence.test.ts` is new. Its four behaviour tests also pass on the old
code; the statement count does not, at 5,010.

### Task 4, refactor/mfa-challenge

The login challenge moved from `mfa.service.ts` to `mfaChallenge.service.ts`, unedited.
`auth.service.ts` and the start up purge in `src/index.ts` call it there.

### Task 5, refactor/credential-chain

Which stored credential pays, and in what order, moved from `accountKey.service.ts` to
`credentialChain.service.ts`, unedited. `accountKey.service.ts` keeps adding, editing,
ordering and removing keys, and no longer decrypts anything.

`tests/security.test.ts` "stores the key encrypted rather than in the clear" failed once in
nine full runs here. Its message was not captured and the cause is not known. See
[[known-issues]].

### Task 6, release/0.26.1

Version 0.26.1 in `package.json` and `package-lock.json`, and
`wiki/logs/0/26/1/CHANGELOG.md`. A patch, because no endpoint, response or table changed.
The tag waits for the owner.
