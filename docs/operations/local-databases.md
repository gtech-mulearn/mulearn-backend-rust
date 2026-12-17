# Local databases

Every test, parity run and benchmark uses a database in the local MySQL container `mulearn-mysql` (MySQL 8.4, 127.0.0.1:3306). Nothing connects to the remote dev server ([ADR 0008](../adr/0008-test-data-local-clone-only.md)).

## The databases

| Name | What it is | Written by |
|---|---|---|
| `mu_dev` | A read-only clone of the remote dev database. Refreshed with `_worktrees/.tools/devclone.sh refresh`. | nobody; it is only read |
| `mu_bench` | `mu_dev` plus synthetic data: seed 42, 50,001 users, 374,172 karma logs, 36,119 board-eligible students | nobody after it was built; only cloned |
| `mu_test` | `mu_dev` plus `tools/seed.py` data (seed 1, 3,000 users). The integration tests run here. | the tests |
| `mu_parity`, `mu_parity_dj`, `mu_parity_rs` | Parity copies: one source, then one copy per server | the parity harness |
| `mu_parity_perf` | A fresh copy of `mu_bench` for the per-operation benchmark, which writes | `scripts/bench_ops.sh` |

## Building them

```sh
scripts/local_db.sh seeded mu_test 1 3000        # mu_dev + seed.py (seed 1, 3,000 users)
scripts/local_db.sh copy   mu_test_empty          # mu_dev only
scripts/local_db.sh clone  mu_parity_perf mu_bench   # copy an existing database
```

- The target name must match `mu_test*` or `mu_parity*`. The script refuses anything else, so a typo cannot overwrite `mu_dev` or `mu_bench`.
- `clone` accepts `mu_bench` or a `mu_test*`/`mu_parity*` database as its source.
- `seed.py` owns 32 tables (users, wallets, organisations, IGs, karma, mentors, …). It empties them and writes a deterministic dataset. Every other table keeps dev's rows, so the schema always matches dev.
- Copying `mu_bench` takes about 2 minutes.

## Secrets

- The remote database password lives in `~/.config/mulearn/devdb.cnf`. It is never written to a file in this repository, a command line or a log.
- The Django `.env` (`../mulearnbackend/.env`) is read by `dotenvy` and the scripts; values are never echoed.
- Tests sign tokens with a test key (`mulearn-rs-integration-test-key`), never with the real `SECRET_KEY`.

## Schema drift

The local clone follows remote dev. Remote dev has 232 differences from db-scripts `latest.sql`: tables and columns that were applied by hand. Some model fields that the `dev` code reads are missing from the clone. `tools/schema_drift.py`, run in the Django environment, prints `ALTER TABLE ... ADD COLUMN` statements for them. `tools/bench_schema_patch.sql` is the result for the benchmark databases: one column, `user_settings.preferred_mentor_tier`. Apply such patches to local copies only.
