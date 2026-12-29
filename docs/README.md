# mulearn-backend-rust documentation

`mulearn-backend-rust` is the μLearn backend, written in Rust: an HTTP API (`mulearn-api`) and a background worker (`mulearn-worker`) on one MySQL database.

These docs describe what is built, why it is built that way, and who can use what.

## Where to look

Coding agents start with [AGENTS.md](../AGENTS.md) at the repository root (Claude Code reads it through [CLAUDE.md](../CLAUDE.md)).

| Folder | What it holds |
|---|---|
| [architecture/](architecture/) | The system and its crates, the request path, the wire contract every route keeps, configuration; the decided plan for editable roles ([roles-as-data-plan.md](architecture/roles-as-data-plan.md)). |
| [engineering/](engineering/README.md) | How code is written here: code standards, architectural patterns, testing, the definition of done, documentation rules. |
| [adr/](adr/) | Architecture decision records: one file per decision, with its context and consequences. Includes the product owner's decisions. |
| [modules/](modules/) | One folder per crate. Each page explains a service: its routes, rules, roles, data and tests. |
| [roles/](roles/) | The μLearn role model: every role, how a user gets it, how roles relate, and what each role can reach in each module. |
| [operations/](operations/) | Runbooks: local databases, tests, benchmarks, PGO builds, deployment. |

## Conventions

- **Routes** are written relative to `/api/v1/`, e.g. `dashboard/profile/user-log/{muid}/`.
- **Security defects are not described here.** Report one privately to the maintainers.

## Building and checking

```sh
source ~/.cargo/env
export CARGO_TARGET_DIR=/path/with/room/mulearn-backend-rust/target   # about 11 GB for a debug build with tests
export MULEARN_RS_TEST_ENV_FILE="$PWD/.env"                 # enables the API tests on the local mu_test database
scripts/check.sh                                             # fmt, clippy -D warnings, 400-line rule, all tests
```

The database tests need a local throwaway database. See [operations/local-databases.md](operations/local-databases.md) and [operations/running-tests.md](operations/running-tests.md).
