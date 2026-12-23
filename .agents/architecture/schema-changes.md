---
name: Schema Changes
description: What production does and does not apply when a table changes, and where new state must go.
tags: [agents/domain, area/data]
updated: 2026-12-23
source-paths: [src/infrastructure/schema_postgres.sql, src/infrastructure/schema_sqlite.sql]
---

# Schema Changes

At boot the server runs one schema file, `schema_postgres.sql` or `schema_sqlite.sql`. Every
statement says `IF NOT EXISTS`, so it creates missing tables and does nothing else:
**no new column on an existing table, and no new value in an existing ENUM type.** New
state therefore goes in a new table, and any column whose set of values might grow is
text with validation rather than an ENUM. Both would otherwise work on every fresh
database and in every test, then fail on the first insert against a real deployment.

- Write each change in both files, one statement to a line, because `create_tables` in
  `src/infrastructure/db.rs` runs them line by line.
- The row type is in `src/infrastructure/models.rs`, with its public JSON beside it.
- The tests run on SQLite only. Try a new table or query on PostgreSQL by hand.
