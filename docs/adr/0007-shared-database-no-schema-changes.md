# 0007. Share Django's MySQL schema; no schema changes during the migration

- Status: Accepted
- Date: 2026-12-16
- Deciders: product owner, migration lead

## Context

Django and Rust serve the API together for months ([ADR 0001](0001-rust-beside-django-route-by-route.md)). Schema changes in μLearn go through the `db-scripts` repository and a release process. Both backends must read each other's writes immediately, because a user's next request may go to either one.

## Decision

- Rust uses the existing schema as it is: same tables, columns, enum values (lowercase, case-insensitive in MySQL) and collation (`utf8mb4_0900_ai_ci`).
- Rust writes rows Django can read: UUID text ids, `created_by` and `updated_by` set as Django sets them, UTC naive datetimes, the same enum spellings.
- No migrations, no new tables, no new columns until the migration is complete. A change that needs the schema waits, or is done through `db-scripts` for both backends.
- Where Django keeps state outside MySQL that Rust's writes affect (Django's Redis cache of IG lists), Rust invalidates it the way Django does.

## Consequences

- Rollback of any route is lossless.
- Some fixes are bounded by the schema. For example, the soft delete in [ADR 0012](0012-account-deletion-is-soft-delete.md) must use existing columns.
- Rust's SQL must respect MySQL's case- and accent-insensitive comparisons. Security decisions (emails, tokens) are compared in code, not in SQL.

## Alternatives considered

- **A separate Rust database with sync.** Two sources of truth, and a rollback would lose writes.
- **Schema changes per wave.** Every change would need a matching Django release and a `db-scripts` alter, which couples the two backends' deploys.
