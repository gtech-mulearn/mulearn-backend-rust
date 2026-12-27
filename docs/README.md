# mulearn-rs documentation

`mulearn-rs` is the Rust rewrite of the μLearn backend (`mulearnbackend`, Django). It runs beside Django on the same MySQL database. nginx sends each migrated route to Rust and everything else to Django, so routes move one at a time and can move back with a one-line change.

These docs describe what is built, why it is built that way, and who can use what.

## Where to look

Coding agents start with [AGENTS.md](../AGENTS.md) at the repository root (Claude Code reads it through [CLAUDE.md](../CLAUDE.md)).

| Folder | What it holds |
|---|---|
| [architecture/](architecture/) | How the service fits next to Django: the request path, the wire contract every route keeps, configuration; the decided plan for editable roles ([roles-as-data-plan.md](architecture/roles-as-data-plan.md)). |
| [engineering/](engineering/README.md) | How code is written here: code standards, architectural patterns, testing, the definition of done, documentation rules. |
| [adr/](adr/) | Architecture decision records: one file per decision, with its context and consequences. Includes the product owner's decisions. |
| [modules/](modules/) | One folder per crate. Each page explains a service: its routes, rules, roles, data, differences from Django and tests. |
| [roles/](roles/) | The μLearn role model: every role, how a user gets it, how roles relate, and what each role can reach in each module. |
| [slices/](slices/) | One document per migration wave: scope, routes, fixes, test and parity results, benchmarks, cutover map. |
| [operations/](operations/) | Runbooks: local databases, tests, parity, benchmarks, PGO builds, cutover and rollback. |
| [performance/](performance/) | The Django-versus-Rust comparison: per API, per module and per function, as an HTML report. |

## Status

Every Django module has been ported in waves 0 to 5 (finished 2026-12-26), except Launchpad (deprecated) and the modules the owner retired ([ADR 0020](adr/0020-wadhwani-is-retired.md), [ADR 0022](adr/0022-public-learning-circle-routes-retired.md), [ADR 0035](adr/0035-hackathon-module-retired.md)). Routes now move from Django to Rust one at a time ([operations/cutover-and-rollback.md](operations/cutover-and-rollback.md)). Per-wave scope, results and dates: [slices/README.md](slices/README.md).

## Conventions

- **Routes** are written relative to `/api/v1/`, e.g. `dashboard/profile/user-log/{muid}/`.
- **Django references** are `file.py:line` in `mulearnbackend` at the baseline commit each module page or slice doc names (`dev` at `61d7c949` for waves 0 and 1, `beb30fd0` for wave 2, `2e750fe1` for wave 3, `a36b53e6` for waves 4 and 5).
- **Latent bugs** found in Django are numbered per wave and area (`B1`…`B22` in wave 0, `W1-B1`… in wave 1, `W5-KV-2` later). Each is fixed in Rust, not copied ([engineering/documentation.md](engineering/documentation.md#ids-for-fixed-defects)).
- **Security findings are not described here.** Some latent bugs are security flaws that are still open in Django. These docs name them only by number and say they are fixed. The details are in the confidential blueprint, which stays out of this repository.

## Building and checking

```sh
source ~/.cargo/env
export CARGO_TARGET_DIR=/path/with/room/mulearn-rs/target   # about 11 GB for a debug build with tests
export MULEARN_RS_TEST_ENV_FILE="$PWD/../mulearnbackend/.env" # enables the API tests on the local mu_test database
scripts/check.sh                                             # fmt, clippy -D warnings, 400-line rule, all tests
```

The database tests need a local throwaway database. See [operations/local-databases.md](operations/local-databases.md) and [operations/running-tests.md](operations/running-tests.md).
