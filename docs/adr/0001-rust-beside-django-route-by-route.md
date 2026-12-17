# 0001. Run Rust beside Django and move routes one at a time behind nginx

- Status: Accepted
- Date: 2026-12-16
- Deciders: product owner, migration lead

## Context

The Django backend serves 1,210 HTTP operations on 767 paths (route census of `dev`, December 2026). Production runs `manage.py runserver`, opens a MySQL connection per request, and has whole-table scans on hot read paths: the profile view took 1.7 s at p50 on 50,000 users. A big-bang rewrite of 1,210 operations cannot be tested or rolled back safely, and the dashboard, the mobile app and the Discord bot all depend on the API.

## Decision

- Build the Rust service (`mulearn-api`) as a separate process that runs beside Django.
- Point both at the same MySQL database ([ADR 0007](0007-shared-database-no-schema-changes.md)).
- nginx chooses the backend per method and path with one `map` block. A route moves to Rust, or back to Django, by editing one line.
- Migrate in waves of related routes (see [slices/](../slices/README.md)). Within a wave, move public reads first, then authenticated reads, then writes, watching `/metrics` between steps.

## Consequences

- Rollback is instant and loses no data, because both backends write the same tables.
- Both backends must agree on every shared rule for the whole migration: token checks, password hashes, cache keys Django reads (the IG-list version), Discord message formats.
- A route that Django and Rust both serve must behave the same. The parity harness enforces this ([ADR 0009](0009-ab-parity-harness.md)).
- Celery jobs stay in Python until wave 5. Rust replaces a job only when it owns every route that needs it (the leaderboard cron is already replaced by the in-process refresher).

## Alternatives considered

- **Rewrite everything, then switch.** No way to roll back part of it, and no production feedback for months.
- **Strangler inside Django (Rust via FFI or PyO3).** Keeps runserver and the per-request connections, the main sources of latency. It also adds `unsafe` boundaries.
- **A new API version (`/api/v2`).** Every client would have to change, and the mobile app ships through store review.
