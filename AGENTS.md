---
name: Agent Entry File
description: Entry point for AI agents working in server-expressjs, with links to its rules, state, history and skills.
tags: [agents/entry]
updated: 2026-12-23
---

# Agent Entry File

Written for AI agents. Express backend for LXTranslator, a translation management application. It turns JSON
locale files into an English master, translates them through a configurable AI provider on
worker threads, and serves the results with change tracking. The web interface is a
separate repository, `LXTranslator/client-reactjs`, which calls this API over HTTP.

Node.js 20 or newer, strict TypeScript compiled to CommonJS, Express 5, Sequelize 6
(PostgreSQL when `PROD=true`, SQLite otherwise), Jest with Supertest.

## Before Any Change

1. Read [Repository Rules — server-expressjs](.agents/rules/repository.md) and [Project Status](.agents/state/project-status.md).
2. Read [Open Work](.agents/state/open-work.md) and [Known Issues](.agents/state/known-issues.md).
3. Read the rows below that match the task.

Organization conventions for planning, branches, commits and pull requests come from the
installed LXAgents plugins and are not stored here.

## Boundaries

- A layer calls only the one below it: `src/routes/`, `src/modules/`, `src/infrastructure/`, `src/core/`. The last two stay free of Express.
- The server and `npm test` run with no configuration on a clean clone.
- Pipeline work runs on worker threads, which never open a database connection.
- Records are reached through namespace resolution, never by a bare request identifier.

## Architecture and Domain

| Read | When |
|---|---|
| [Repository Map — server-expressjs](.agents/architecture/repository-map.md) | Where things live, commands, entry points and gotchas |
| [Sign In](.agents/architecture/sign-in.md) | Before changing login, the second factor or provider sign in |
| [Shared Modules](.agents/architecture/shared-modules.md) | Before writing a helper |
| [Schema Changes](.agents/architecture/schema-changes.md) | Before changing any model |
| [Translation Domain](.agents/knowledge/domain.md) | Translation vocabulary and pipeline invariants |

## Security

Read the policy before you change or add what its row names.

| Policy | Covers |
|---|---|
| [Broken Access Control](.agents/security/broken-access-control.md) | An authorization check or role |
| [Broken Object Level Authorization](.agents/security/bola.md) | Resolving a record from a request |
| [Broken Object Property Level Authorization](.agents/security/bopla.md) | A request schema or a returned model |
| [Authentication Failures](.agents/security/authentication-failures.md) | Sessions, login, lockout or tokens |
| [Secrets Management](.agents/security/secrets-management.md) | A secret or environment value |
| [Cryptographic Failures](.agents/security/cryptographic-failures.md) | Encryption, hashing or stored credentials |
| [Injection Prevention](.agents/security/injection.md) | A query, command or object merge |
| [Path Traversal Prevention](.agents/security/path-traversal.md) | A filesystem path |
| [Secure File Upload](.agents/security/secure-file-upload.md) | An upload |
| [Prompt Injection](.agents/security/prompt-injection.md) | Anything sent to or returned by an AI provider |
| [Excessive Agency](.agents/security/excessive-agency.md) | An action a model can trigger |
| [Sensitive Information Disclosure](.agents/security/sensitive-information-disclosure.md) | What leaves the system |
| [Server Side Request Forgery](.agents/security/ssrf.md) | An outbound request |
| [Mishandling of Exceptional Conditions](.agents/security/exceptional-conditions.md) | An error path |
| [Security Logging and Alerting](.agents/security/logging-and-alerting.md) | Logging |
| [Unrestricted Resource Consumption](.agents/security/unrestricted-resource-consumption.md) | An expensive operation or limit |
| [Security Misconfiguration](.agents/security/security-misconfiguration.md) | Deployment settings or headers |
| [Software Supply Chain](.agents/security/supply-chain.md) | A dependency |

## Skills

| Skill | When |
|---|---|
| [Add a Feature Module](.agents/skills/add-feature-module/SKILL.md) | Adding an API feature |
| [Maintain Agent Docs](.agents/skills/maintain-agent-docs/SKILL.md) | Finishing any change here |

## State and History

- [History Index](.agents/history/history-index.md)
- [Decisions Index](.agents/decisions/decisions-index.md)

Human documentation is in `wiki/`, and release notes are in `wiki/logs/`.
