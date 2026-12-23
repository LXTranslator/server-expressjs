---
name: maintain-agent-docs
description: Keeps this repository's AGENTS.md and .agents files true after a change. Use it only when AGENTS.md, another agent doc or the user names it.
metadata:
  tags: agents/skill area/docs
  updated: "2026-12-23"
---

# Maintain Agent Docs

Keeps the agent docs in step with the code. They are written for AI agents; human
documentation lives in `wiki/`.

## When to Use

Every task that changes this repository, before it is reported done.

## Steps

1. Fix every statement the change made false, in the file that owns it. Source paths are
   cited across `.agents/architecture/`, `.agents/rules/` and `.agents/security/`, so search
   for the old path.
2. Add the change to its entry in `.agents/history/`, and list a new entry first in
   [[history-index]].
3. Update [[project-status]], [[open-work]] and [[known-issues]].
4. A new, renamed or removed file under `.agents/` changes its link in `AGENTS.md`.
5. A change a person would notice also updates the page in `wiki/` that describes it.

## Verification

```bash
find .agents -name '*.md' ! -name SKILL.md -exec basename {} \; | sort | uniq -d   # prints nothing
```

Every `[[file-name]]` link names a file under `.agents/`.
