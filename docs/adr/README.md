# Architecture decision records

Each record states one decision: the situation that forced it, what was decided, and what follows from it. Records are not edited after they are accepted. A later decision that changes one supersedes it, and both say so.

| # | Decision | Status |
|---|---|---|
| [0001](0001-rust-beside-django-route-by-route.md) | Run Rust beside Django and move routes one at a time behind nginx | Accepted |
| [0002](0002-keep-the-wire-contract.md) | Keep the wire contract byte-compatible | Accepted |
| [0003](0003-fix-dont-copy.md) | Fix Django's bugs during the port, log each one, never copy them silently | Accepted |
| [0004](0004-stack-axum-sqlx-tokio.md) | Stack: Rust 2024, tokio, axum, sqlx (MySQL), moka, arc-swap | Accepted |
| [0005](0005-deny-by-default-auth-extractor.md) | Authentication is an extractor: login-only or public, nothing in between | Accepted |
| [0006](0006-in-memory-ranked-snapshot.md) | Serve boards and ranks from an in-memory snapshot rebuilt every 60 s | Accepted |
| [0007](0007-shared-database-no-schema-changes.md) | Share Django's MySQL schema; no schema changes during the migration | Accepted |
| [0008](0008-test-data-local-clone-only.md) | Tests, parity and benchmarks use local copies of the dev database only | Accepted |
| [0009](0009-ab-parity-harness.md) | Every wave passes an A/B parity run against Django before cutover | Accepted |
| [0010](0010-pgo-fat-lto-release-build.md) | Production binary: fat LTO, one codegen unit, profile-guided optimisation | Accepted |
| [0011](0011-monthly-board-counts-approved-karma.md) | The monthly student board counts approved karma only | Accepted (owner, 2026-12-17) |
| [0012](0012-account-deletion-is-soft-delete.md) | Account deletion becomes a soft delete | Accepted (owner, 2026-12-17) |
| [0013](0013-keep-share-rank-permute-qrcode-routes.md) | Keep the share-profile, rank, permute and QR routes; port them with fixes later | Accepted (owner, 2026-12-17) |
| [0014](0014-passwords-are-not-trimmed.md) | Passwords are not trimmed | Accepted (owner, 2026-12-17) |
| [0015](0015-covers-move-to-r2-media-worker.md) | Cover pictures move to the R2 media worker | Accepted (owner, 2026-12-17) |
| [0016](0016-sixty-second-freshness.md) | Up to 60 s staleness is acceptable for boards, ranks and board pictures | Accepted (owner, 2026-12-17) |
| [0017](0017-lock-user-row-in-profile-writes.md) | Every profile write locks the user's row first | Accepted |
| [0018](0018-request-id-on-every-request.md) | Every request carries a request id, end to end | Accepted (owner, 2026-12-17) |
| [0019](0019-cors-and-security-headers-as-django.md) | Answer CORS and send the security headers exactly as Django does | Accepted |
| [0020](0020-wadhwani-is-retired.md) | The Wadhwani programme is retired: its routes are not ported | Accepted (owner, 2026-12-17) |
| [0021](0021-permissions-named-in-code-roles-as-data-later.md) | Check named permissions, not role titles; make roles and permissions editable after the migration | Interim rule accepted; editable roles accepted with the plan's decisions (owner, 2026-12-27) |
| [0022](0022-public-learning-circle-routes-retired.md) | The public learning-circle routes are retired: they are not ported | Accepted (owner, 2026-12-17) |
| [0023](0023-location-delete-refused-while-in-use.md) | A location cannot be deleted while anything uses it | Accepted (owner, 2026-12-17) |
| [0024](0024-day-and-month-boundaries-in-ist.md) | Days and months that users see follow Indian time (wave 1) | Superseded by 0026 (owner corrected to UTC, 2026-12-17) |
| [0025](0025-calendars-no-default-window-strict-month.md) | Calendars: no default window, and a malformed month is an error | Accepted (owner: no window; team: the rest) |
| [0026](0026-days-and-months-stay-utc.md) | Days and months stay in UTC, as Django computes them | Accepted (owner, 2026-12-17); supersedes 0024 |
| [0027](0027-four-little-used-public-routes-kept.md) | Four little-used public routes are kept for now | Accepted (owner, 2026-12-17) |
| [0028](0028-college-change-waits-for-campus-approval.md) | A college change waits for the campus to approve it | Accepted (owner, 2026-12-17) |
| [0029](0029-public-session-calendars-follow-the-dashboard.md) | Public session calendars follow the dashboard calendar's rule | Accepted (owner, 2026-12-17) |
| [0030](0030-one-event-visibility-rule.md) | One event visibility rule for every read | Accepted (owner, 2026-12-17) |
| [0031](0031-bad-token-on-dashboard-calendar-is-403-1000.md) | A bad token on the dashboard calendar gets the usual 403/1000 | Accepted (owner, 2026-12-17) |
| [0032](0032-ig-leads-edit-their-own-igs-partners.md) | IG leads can edit their own IG's community partners | Accepted (owner, 2026-12-17) |
| [0033](0033-private-profiles-on-public-reads.md) | Private profiles: boards keep names; the user lookup treats private as missing | Accepted (owner, 2026-12-17) |
| [0034](0034-read-committed-like-django.md) | Rust's MySQL connections use READ COMMITTED, as Django's do | Accepted (migration team, 2026-12-18) |
| [0035](0035-hackathon-module-retired.md) | The hackathon module is retired: its routes are not ported | Accepted (owner, 2026-12-25) |
| [0036](0036-rust-worker-at-least-once-due-entries-leader.md) | The Rust worker: its own list, acknowledgement after the handler, due entries, one scheduler leader | Accepted (migration team, 2026-12-26) |

## Template

```markdown
# NNNN. Title in the imperative

- Status: Proposed | Accepted | Superseded by NNNN
- Date: YYYY-MM-DD
- Deciders: who

## Context
What forces the decision. Facts, numbers, file references.

## Decision
What we do.

## Consequences
What becomes easier, what becomes harder, what must happen next.

## Alternatives considered
Each option and why it lost.
```
