# mulearn-rs

The μLearn backend in safe Rust. mulearn-rs replaces the Django backend ([`mulearnbackend`](https://github.com/gtech-mulearn/mulearnbackend)) route by route: it runs beside Django on the same MySQL database, keeps every URL and JSON response the dashboard and the apps rely on, and fixes the defects it finds along the way.

- **Two binaries.** `mulearn-api` serves the HTTP API; `mulearn-worker` runs the background jobs and schedules that Celery ran.
- **Same contract.** The same URLs, the same `{hasError, statusCode, message, response}` envelope, the same field names and messages, the same tokens and the same `.env`. Where Rust answers differently on purpose (a fixed defect), the module page records it.
- **Gradual cutover.** nginx sends each migrated route to Rust and the rest to Django. Moving a route back is a one-line change.
- **Safe by construction.** No `unsafe` code, deny-by-default authentication, permissions named in code, and every Django defect found during the port recorded with an id: fixed, or deferred with a reason.

## Status

All Django modules are ported (waves 0 to 5, finished 2026-12-26), apart from the ones the product owner retired and the deprecated Launchpad. Routes now move to Rust one at a time. Details per wave: [docs/slices/](docs/slices/README.md).

On the local benchmark workloads, the profile-guided (PGO) build compares with Django like this ([docs/performance/](docs/performance/README.md)):

| Wave | Workload | Faster than Django | Peak memory, Django → Rust |
|---|---|---|---|
| 1 | 20 public GET routes | ×18 | 2,528 → 92 MB |
| 2 | learner core | ×7.6 | 2,335 → 135 MB |
| 3 | organisations, campus, roles | ×5.7 | 1,846 → 158 MB |
| 4 | circles, events, careers, content | ×11.5 | 2,016 → 68 MB |
| 5a | admin tools, vouchers, links, donate | ×8.1 | 2,182 → 151 MB |
| 5b | integrations and media | ×4.9 | 2,105 → 75 MB |

Each result is checked for correctness first: an A/B parity harness sends the same requests to Django and Rust on identical database copies and compares every response and database write.

## Architecture

```
            ┌──────────── nginx: "$request_method $uri" → backend ───────────┐
            ▼                                                                ▼
   mulearn-api (Rust)                                              Django (mulearnbackend)
   axum · sqlx · tokio                                                       │
            │  same tokens, same .env, same tables                           │
            └────────────────────────────► MySQL ◄───────────────────────────┘
   mulearn-worker (Rust) ◄── Redis (Celery protocol queue) ──► Celery workers
```

The workspace has 33 crates: `platform` (the shared runtime), `server` and `worker` (the two binaries) and one crate per domain. See [docs/architecture/overview.md](docs/architecture/overview.md).

## Getting started

### Requirements

- Rust (stable; the minimum version is `rust-version` in [Cargo.toml](Cargo.toml)), installed with `rustup`
- Podman with a MySQL 8.4 container named `mulearn-mysql` on 127.0.0.1:3306, holding `mu_dev`: a read-only local clone of the dev database. The scripts reach it through the workspace helper `_worktrees/.tools/devclone.sh`, which lives outside this repository ([local-databases.md](docs/operations/local-databases.md)).
- Redis on 127.0.0.1:6390 (the tests and the local scripts use this port)
- Python 3 for the parity, seeding and benchmark tools
- A checkout of `mulearnbackend` beside this one, with a `.env` made from its `.env.sample`, for the shared settings and for parity runs

### Build and check

```sh
export CARGO_TARGET_DIR=/path/with/room/mulearn-rs/target   # about 11 GB for a debug build with tests
cargo build --workspace
scripts/check.sh --quick                                     # fmt, clippy, the 400-line rule, tool tests
```

### Run the API locally

```sh
cargo build --release -p server                       # $CARGO_TARGET_DIR/release/mulearn-api
BENCH_DB=mu_test scripts/serve_rust.sh release 8200   # see below for mu_test
curl -i http://127.0.0.1:8200/api/v1/public/global-count/
```

[`scripts/serve_rust.sh`](scripts/serve_rust.sh) reads `../mulearnbackend/.env` for the shared settings, then overrides everything that could reach a real system: the database name, Redis (127.0.0.1:6390), media, push and Discord all point at local stand-ins. Do not start `mulearn-api` or `mulearn-worker` with the raw `.env`: it may hold real hosts and credentials, and the API does not refuse them. Every setting: [docs/architecture/configuration.md](docs/architecture/configuration.md); a template with safe local values: [.env.example](.env.example).

### Test

The API tests run against a local throwaway database. Build it once, then run the full gate:

```sh
scripts/local_db.sh seeded mu_test 1 3000                     # a local copy plus deterministic seed data
export MULEARN_RS_TEST_ENV_FILE="$PWD/../mulearnbackend/.env"
scripts/check.sh                                               # every check and every test
```

See [docs/operations/local-databases.md](docs/operations/local-databases.md) and [docs/operations/running-tests.md](docs/operations/running-tests.md).

## Documentation

| Start here | For |
|---|---|
| [docs/README.md](docs/README.md) | The map of all documentation |
| [docs/engineering/](docs/engineering/README.md) | Code standards, patterns, testing, the definition of done |
| [docs/modules/](docs/modules/) | Each crate's routes, rules, roles and differences from Django |
| [docs/api/](docs/api/README.md) | The OpenAPI 3.1 description, generated from the code |
| [docs/adr/](docs/adr/README.md) | Architecture decisions and the product owner's rulings |
| [docs/operations/](docs/operations/README.md) | Databases, tests, parity, benchmarks, PGO, cutover and rollback |
| [AGENTS.md](AGENTS.md), [CLAUDE.md](CLAUDE.md) | Instructions for coding agents |

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md). In short: follow the patterns, test every change, keep the wire contract, and never point anything at a real database or service.

## License

[MIT](LICENSE) © 2026 μLearn Foundation.
