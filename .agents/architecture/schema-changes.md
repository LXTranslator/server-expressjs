---
name: Schema Changes
description: What production does and does not apply when a model changes, and where new state must go.
tags: [agents/domain, area/data]
updated: 2026-12-23
source-paths: [src/infrastructure/database/]
---

# Schema Changes

Production runs bare `sequelize.sync()`. It creates missing tables and does nothing else:
**no new column on an existing table, and no new value in an existing ENUM type.** New
state therefore goes in a new table, and any column whose set of values might grow is
`STRING` with validation rather than `ENUM`. Both would otherwise work on every fresh
database and in every test, then fail on the first insert against a real deployment.
