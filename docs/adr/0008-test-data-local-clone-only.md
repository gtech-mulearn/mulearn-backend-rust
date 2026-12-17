# 0008. Tests, parity and benchmarks use local copies of the dev database only

- Status: Accepted
- Date: 2026-12-17
- Deciders: product owner ("use the local mysql as dev clone"; "you can seed as many data wanted to local clone")

## Context

Integration tests, parity runs and benchmarks write to the database (profile edits, karma awards, password changes). Some of Django's own tests flush whole databases. The remote dev database is shared by the team. Production data must never be touched.

## Decision

- A local MySQL 8.4 container (`mulearn-mysql`, 127.0.0.1:3306) holds `mu_dev`: a read-only dump of remote dev, refreshed with `_worktrees/.tools/devclone.sh refresh`. `mu_dev` itself is only read.
- Everything that writes uses a throwaway copy made by `scripts/local_db.sh`, and the copy's name must match `mu_test*` or `mu_parity*`:
  - `seeded TARGET SEED USERS`: `mu_dev` plus deterministic synthetic data from `tools/seed.py` (users, wallets, organisations, IGs, karma, mentors);
  - `copy TARGET`: `mu_dev` only;
  - `clone TARGET SOURCE`: a copy of `mu_bench` or another throwaway copy.
- `mu_bench` (seed 42, 50,001 users, 374,172 karma logs) is the fixed benchmark database. It is only read; per-operation benchmarks write to a `mu_parity_perf` copy.
- The test harness refuses any host other than 127.0.0.1/localhost and any database not named `mu_test*`. The parity tool refuses databases not named `mu_parity*`/`mu_test*`.
- Outbound calls during tests, parity and benchmarks go to local fakes: `AUTH_DOMAIN=http://127.0.0.1:8199` and a local webhook.
- Integration tests sign tokens with a test key, never the backend's `SECRET_KEY`.

## Consequences

- Tests and benchmarks can be destructive without risk.
- The synthetic data is deterministic, so benchmark numbers can be compared across runs.
- The local clone can drift from remote dev's schema. Refreshing `mu_dev` before each wave catches that.

## Alternatives considered

- **Tests against remote dev.** Shared state, flaky results, and the risk of damaging other people's data.
- **SQLite or mocks.** MySQL's collation, enum and window-function behaviour is exactly what parity has to match.
