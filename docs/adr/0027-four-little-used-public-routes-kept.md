# 0027. Four little-used public routes are kept for now

- Status: Accepted (owner, 2026-12-17)
- Amended 2026-12-25: ported in wave 4d (owner). `beat-test-count` is served by `crates/site` (`beat.rs`), reading Django's cache key through the shared Django cache connection; it goes when the beat probe goes.
- Date: 2026-12-17
- Deciders: product owner

## Context

Four wave 1 routes have no caller in the workspace, and each has a defect:

| Route | What it does | Defect |
|---|---|---|
| `GET public/beat-test-count/` | Reads a Redis counter that Django's Celery beat increments every 60 s; its code calls itself temporary | none; it reports on Django's Celery |
| `GET public/gta-sandshore/` | Fetches college counts from an outside site for one event | W1-B19: an outbound call and a file write on every request; a missing or half-written file is a 500 |
| `GET top100/leaderboard/` | A karma board for the TOP100 programme, cached 600 s | W1-B18: its SQL is rejected under MySQL 8's default `ONLY_FULL_GROUP_BY`, so a cache miss is a 500 |
| `POST dashboard/coupon/verify-coupon/` | Checks a coupon code | W1-B20: the success answer is a constant outside the envelope |

The owner was asked whether to retire them and said: "keep them for now".

## Decision

- `gta-sandshore` is ported. Rust keeps the last good answer in memory for 5 minutes, fetches it once even when many requests arrive together, and writes no file. If the outside site fails, the last good answer is served. If there has never been one since start-up, the failure envelope is returned.
- `top100/leaderboard` is ported with SQL that is valid under `ONLY_FULL_GROUP_BY` and gives the same rows (`ANY_VALUE`/`MIN` on the per-user organisation columns), cached for 600 s as in Django.
- `verify-coupon` is ported with its answers unchanged, including the success shape outside the envelope, because a caller outside the workspace may depend on it.
- `beat-test-count` stays on Django. It reports on Django's Celery beat, and Rust has no Celery and no Redis client. It moves, or goes, with the scheduled jobs.

## Consequences

- Wave 1 ports 48 routes and 75 operations: 58 minus the 9 retired learning-circle routes (ADR 0022) minus `beat-test-count`.
- nginx keeps `public/beat-test-count/` on Django.
- Parity classes the `top100` answer on a cache miss as INTENDED under W1-B18 (Django answers 500 on MySQL 8 defaults).
- Retiring any of the four later only needs a nginx line and a code removal.

## Alternatives considered

- **Retire all four.** Recommended in the plan; the owner chose to keep them for now.
- **Port `beat-test-count` with a Redis client.** One more dependency and Django's cache key format, for a temporary probe of Django's own scheduler.
