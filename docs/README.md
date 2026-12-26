# mulearn-rs documentation

`mulearn-rs` is the Rust rewrite of the μLearn backend (`mulearnbackend`, Django). It runs beside Django on the same MySQL database. nginx sends each migrated route to Rust and everything else to Django, so routes move one at a time and can move back with a one-line change.

These docs describe what is built, why it is built that way, and who can use what.

## Where to look

| Folder | What it holds |
|---|---|
| [architecture/](architecture/) | How the service fits next to Django: the request path, the wire contract every route keeps, configuration; the draft plan for editable roles ([roles-as-data-plan.md](architecture/roles-as-data-plan.md)). |
| [adr/](adr/) | Architecture decision records: one file per decision, with its context and consequences. Includes the product owner's decisions. |
| [modules/](modules/) | One folder per crate (`platform`, `identity`, `leaderboard`, `profile`, `server`). Each page explains a service: its routes, rules, data, caching, and who may call it. |
| [roles/](roles/) | The μLearn role model: every role, how a user gets it, how roles relate, and what each role can reach in each module. |
| [slices/](slices/) | One document per migration wave: scope, routes, fixes, test and parity results, benchmarks, cutover map. |
| [operations/](operations/) | Runbooks: local databases, tests, parity, benchmarks, PGO builds, cutover and rollback. |
| [performance/](performance/) | The Django-versus-Rust comparison: per API, per module and per function, as an HTML report. |

## Status

| Wave | Scope | Status |
|---|---|---|
| 0 | Auth proxies, profile (21 operations), leaderboard: 30 paths, 34 operations | Done. 123 tests, parity 0 regressions, about 140× Django on the benchmark workload. See [slices/wave-0-auth-profile-leaderboard.md](slices/wave-0-auth-profile-leaderboard.md). |
| 1 | Public reads: public, calendar, top100, app, location, college, community-partner, coupon | Done. 321 workspace tests, parity 0 regressions over 2,580 requests (waves 0 and 1), ×24.8 geometric mean over 40 request mixes (none slower than Django), peak memory under 110 MB against Django's 2.4 GB. See [slices/wave-1-public-reads.md](slices/wave-1-public-reads.md). |
| 2 | Learner core: register, user, task (with IG tasks), IG, achievement, notification, push, the rest of profile: 185 operations | Discovery and blueprint done 2026-12-20; waiting for 6 owner decisions. See [slices/wave-2-learner-core.md](slices/wave-2-learner-core.md). |
| 3–5 | Organisations, programmes, admin and integrations | Planned, in [slices/README.md](slices/README.md). |

## Conventions

- **Routes** are written relative to `/api/v1/`, e.g. `dashboard/profile/user-log/{muid}/`.
- **Django references** point at `mulearnbackend` branch `dev` (`61d7c949` at the time of writing) as `file.py:line`.
- **Latent bugs** found in Django are numbered per wave (`B1`…`B22` in wave 0, `W1-B1`… in wave 1). Each is fixed in Rust, not copied.
- **Security findings are not described here.** Some latent bugs are security flaws that are still open in Django. These docs name them only by number and say they are fixed. The details are in the confidential blueprint, which stays out of this repository.

## Building and checking

```sh
source ~/.cargo/env
export CARGO_TARGET_DIR=$HOME/.cache/mulearn-rs/target
cargo fmt --all -- --check
cargo clippy --workspace --all-targets          # 0 warnings
MULEARN_RS_TEST_ENV_FILE="$PWD/../mulearnbackend/.env" cargo test --workspace
```

The database tests need a local throwaway database. See [operations/local-databases.md](operations/local-databases.md).
