---
name: Injection Prevention
description: Prevent SQL, command and prototype pollution injection in the LXTranslator server.
tags: [agents/domain, area/security]
updated: 2026-12-23
---

# Injection Prevention

## SQL

1. **All database access goes through `src/infrastructure/db.rs`.** Values are bound as
   parameters, never interpolated into SQL text.
2. **Never put a value into a query with `format!`.** Write `?` and pass it in `vals!`.
   `format!` may join only constants from the code, such as a column list or `marks(count)`.
3. **Never place user input where a column, a table or a sort order goes.** Those are
   identifiers, not bound values. Map a user supplied sort key through an
   allowlist first.
4. **A `%` or `_` in searched text is a wildcard.** That is harmless in the conversation search,
   which filters by owner first. Escape them anywhere a wildcard would widen access.

## Operating system commands

The server executes no shell commands. If one ever becomes necessary, use
`std::process::Command` with separate arguments, never a shell with a composed
string, and validate every argument against an allowlist first.

## Prototype pollution

Rust has no prototypes, but the JavaScript that reads an exported file does. So
`src/core/json_tree.rs` refuses the key segments `__proto__`, `constructor` and `prototype`
on both `flatten` and `expand`, and an export format refuses them as field names.

## Header injection

`src/infrastructure/mailer.rs` rejects carriage returns and newlines in
recipient addresses and subject lines, because either would let an attacker
append arbitrary SMTP headers.

Download filenames are built from a locale code that has already passed a strict
pattern, so a response header cannot be split.

## Verification

```bash
cargo test                             # includes the refused key segments
git grep -nE "format!\(.*WHERE" src    # read each match: constants only
```
