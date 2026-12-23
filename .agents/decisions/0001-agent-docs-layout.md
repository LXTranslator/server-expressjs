---
name: Agent Docs Layout
description: Why agent docs are split into domain docs, skills, state, history and decisions.
tags: [agents/decision]
date: 2026-12-23
status: accepted
---

# Agent Docs Layout

## Context

`AGENTS.md` told agents to load conventions from a connector named `lxagents-agents-base`.
Those conventions now come from installed plugins. Routing went through a separate set of
index files, and `memory/` mixed present state with past tasks.

## Decision

`AGENTS.md` is the only index. Present state is in `.agents/state/`, past work in
`.agents/history/`, decisions in `.agents/decisions/`, and procedures that only work here in
`.agents/skills/`. Organization conventions are not stored in this repository.

## Consequences

- `.agents/index/`, `.agents/memory/` and `.agents/wiki/` no longer exist.
- Task records written before 2026-12-23 still name those paths, because history is not rewritten.
