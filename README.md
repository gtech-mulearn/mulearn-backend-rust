# mulearn-backend-rust

The μLearn backend, written in safe Rust. It serves the HTTP API behind the μLearn dashboard, the mobile app and the Discord bot: accounts and profiles, karma and leaderboards, learning circles, interest groups, events, campuses, mentors, companies, interns and the admin tools.

- **Two binaries.** `mulearn-api` serves the HTTP API; `mulearn-worker` runs the background jobs and the schedules.
- **One response format.** Every route answers with the same `{hasError, statusCode, message, response}` envelope ([wire contract](docs/architecture/wire-contract.md)).
- **Safe by construction.** No `unsafe` code, deny-by-default authentication, and permissions named in code.
- **Fast and small.** Leaderboards are read from an in-memory snapshot, large exports stream, and the release build is profile-guided (PGO).

## Architecture

```
      dashboard (web) · mobile app · Discord bot
                         │
                         ▼
                    nginx (proxy)
                         │
                         ▼
   ┌──────────────────────────────────────────┐
   │ mulearn-api        axum · sqlx · tokio   │
   └───┬──────────────┬───────────────┬───────┘
       │              │ queue, cache  │
       ▼              ▼               ▼
     MySQL          Redis        authserver, Discord, FCM,
       ▲              │          media worker, Razorpay
       │              ▼
   ┌───┴──────────────────────────────────────┐
   │ mulearn-worker     jobs · schedules      │──► SMTP, Discord, FCM
   └──────────────────────────────────────────┘
```

The workspace has 33 crates: `platform` (the shared runtime), `server` and `worker` (the two binaries) and one crate per domain. See [docs/architecture/overview.md](docs/architecture/overview.md).

## Getting started

### Requirements

- Rust (stable; the minimum version is `rust-version` in [Cargo.toml](Cargo.toml)), installed with `rustup`
- Podman with a MySQL 8.4 container named `mulearn-mysql` on 127.0.0.1:3306, holding `mu_dev`: a read-only local clone of the dev database. The scripts reach it through the workspace helper `_worktrees/.tools/devclone.sh`, which lives outside this repository ([local-databases.md](docs/operations/local-databases.md)).
- Redis on 127.0.0.1:6390 (the tests and the local scripts use this port)
- Python 3 for the seeding and benchmark tools

### Configure

```sh
cp .env.example .env      # then set SECRET_KEY and the database login; .env is git-ignored
export MULEARN_RS_ENV_FILE="$PWD/.env"
```

Use local values only: the binaries do not refuse real hosts or keys. Every setting: [docs/architecture/configuration.md](docs/architecture/configuration.md).

### Build and check

```sh
export CARGO_TARGET_DIR=/path/with/room/mulearn-backend-rust/target   # about 11 GB for a debug build with tests
cargo build --workspace
scripts/check.sh --quick                                     # fmt, clippy, the 400-line rule, tool tests
```

### Run the API locally

```sh
cargo build --release -p server                       # $CARGO_TARGET_DIR/release/mulearn-api
BENCH_DB=mu_test scripts/serve_rust.sh release 8200   # see below for mu_test
curl -i http://127.0.0.1:8200/api/v1/public/global-count/
```

[`scripts/serve_rust.sh`](scripts/serve_rust.sh) reads the file named by `MULEARN_RS_ENV_FILE`, then points the database name, Redis (127.0.0.1:6390), media, push and Discord at local stand-ins.

### Test

The API tests run against a local throwaway database. Build it once, then run the full gate:

```sh
scripts/local_db.sh seeded mu_test 1 3000             # a local copy plus deterministic seed data
export MULEARN_RS_TEST_ENV_FILE="$PWD/.env"
scripts/check.sh                                       # every check and every test
```

See [docs/operations/local-databases.md](docs/operations/local-databases.md) and [docs/operations/running-tests.md](docs/operations/running-tests.md).

## Deploy

One Docker image holds both binaries. CI builds it for each commit; `deploy/deploy.sh` puts it on the server without downtime and rolls it back. See [docs/operations/deployment.md](docs/operations/deployment.md).

```sh
docker build -t mulearn-backend .
```

## Branches

| Branch | Holds |
|---|---|
| `dev` | The default branch: finished work lands here, and pull requests target it |
| `staging` | What is being tested before a release |
| `master` | What is released |

## Documentation

| Start here | For |
|---|---|
| [docs/README.md](docs/README.md) | The map of all documentation |
| [docs/engineering/](docs/engineering/README.md) | Code standards, patterns, testing, the definition of done |
| [docs/modules/](docs/modules/) | Each crate's routes, rules and roles |
| [docs/api/](docs/api/README.md) | The OpenAPI 3.1 description, generated from the code |
| [docs/adr/](docs/adr/README.md) | Architecture decisions and the product owner's rulings |
| [docs/operations/](docs/operations/README.md) | Databases, tests, benchmarks, release builds and deployment |
| [AGENTS.md](AGENTS.md), [CLAUDE.md](CLAUDE.md) | Instructions for coding agents |

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md). In short: follow the patterns, test every change, keep the wire contract, and never point anything at a real database or service.

## License

[MIT](LICENSE) © 2026 μLearn Foundation.
