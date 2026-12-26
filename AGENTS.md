# AGENTS.md

Instructions for coding agents (and people) working in **mulearn-rs**. Read this first, then the pages it links. The full engineering guide is [docs/engineering/](docs/engineering/README.md).

## What this repository is

mulearn-rs is the Rust rewrite of the μLearn backend (`mulearnbackend`, Django). It builds two binaries:
- **`mulearn-api`** (crate `server`): the HTTP API;
- **`mulearn-worker`** (crate `worker`): background jobs and schedules, reading Celery-format messages from Redis.

Rust runs beside Django on the **same MySQL database**. nginx sends each migrated route to Rust and the rest to Django, so routes move one at a time and move back with a one-line change. Every Django module has been ported (waves 0 to 5, finished 2026-12-26), except those the owner retired ([ADR 0020](docs/adr/0020-wadhwani-is-retired.md), [ADR 0022](docs/adr/0022-public-learning-circle-routes-retired.md), [ADR 0035](docs/adr/0035-hackathon-module-retired.md)) and the deprecated Launchpad. The work now is the route-by-route cutover, fixes, and the planned editable roles system ([roles-as-data-plan.md](docs/architecture/roles-as-data-plan.md)).

## Rules that are never broken

1. **Keep the wire contract.** URLs, the `{hasError, statusCode, message, response}` envelope, field names, formats and Django's texts stay as they are ([ADR 0002](docs/adr/0002-keep-the-wire-contract.md), [wire-contract.md](docs/architecture/wire-contract.md)). A deliberate difference is recorded in the module page's table of differences ("Differences from Django"; older pages say "Changes from Django").
2. **Fix, don't copy.** A Django defect is fixed in Rust and recorded with an id ([ADR 0003](docs/adr/0003-fix-dont-copy.md)).
3. **No schema changes in this repository.** Rust shares Django's tables; alters live in the separate `db-scripts` repository ([ADR 0007](docs/adr/0007-shared-database-no-schema-changes.md)).
4. **Deny by default.** Authentication is an extractor; authorisation asks for a named permission, never a role title; roles come from verified database rows, never from token claims ([ADR 0005](docs/adr/0005-deny-by-default-auth-extractor.md), [ADR 0021](docs/adr/0021-permissions-named-in-code-roles-as-data-later.md)).
5. **Safe, clean Rust.** No `unsafe` (forbidden). Zero clippy warnings with `pedantic`. At most 400 lines per file, tests included.
6. **Tests with every change.** Every new or changed function gets a test in the same commit, helpers included, and hand mutation shows the tests catch wrong code ([testing.md](docs/engineering/testing.md)).
7. **Local data only.** Tests, parity and benchmarks use local MySQL databases named `mu_test*`, `mu_parity*` or `mu_bench`. Never connect to a remote, shared or production database. A local clone of real data is read-only: copy it, never write to it ([ADR 0008](docs/adr/0008-test-data-local-clone-only.md), [local-databases.md](docs/operations/local-databases.md)).
8. **No real outside services.** Mail, push, Discord, the authserver, payment and partner APIs are local fakes in tests and parity. Never use production keys; tests and parity have their own.
9. **Secrets stay secret.** Never print, log or commit a secret. Pass the path of an `.env` file to the tools that need it; do not open it to read values.
10. **Confidential material stays out of git.** `BLUEPRINT*.md`, `waves/*/confidential/`, `*.confidential.md`, `migration_telemetry.json` and `migration_infographic.html` are ignored on purpose; never force-add them. Public docs, comments, test names and commit messages name a security defect by its id only ([documentation.md](docs/engineering/documentation.md#security-findings)).
11. **Docs change with code.** The module page, ADRs, the permission matrix and the configuration page are updated in the same commit.

## Commands

```sh
source ~/.cargo/env
export CARGO_TARGET_DIR=/path/with/room/mulearn-rs/target   # a full debug build with tests is ~11 GB

scripts/check.sh              # the gate: fmt, clippy -D warnings, 400-line rule, all tests, doc tests
scripts/check.sh --quick      # without the Rust tests (docs and scripts only)

cargo test -p vouchers                                     # one crate's unit and doc tests
export MULEARN_RS_TEST_ENV_FILE="$PWD/../mulearnbackend/.env"   # enables the API tests (local mu_test DB)
cargo test -p server --test api vouchers::                 # one module's API tests
MULEARN_RS_TEST_LOG=error cargo test -p server --test api   # show the server log when a test gets a 500
```

Without `MULEARN_RS_TEST_ENV_FILE` the API tests **skip themselves and pass**; `scripts/check.sh` treats that as a failure. Setting up the test database: [running-tests.md](docs/operations/running-tests.md) and [local-databases.md](docs/operations/local-databases.md).

## Repository map

| Path | What it holds |
|---|---|
| `crates/platform` | Shared runtime: envelope and errors, auth extractors, permissions, forms, pagination, search, SQL helpers, audit, wallet, throttles, signed tokens, Celery broker, media, HTTP layers, telemetry ([docs](docs/modules/platform/README.md)) |
| `crates/server` | Wires every domain router into `mulearn-api`; holds the API test suite in `tests/api/` |
| `crates/worker` | `mulearn-worker`: queue consumer, scheduler, job handlers, mail templates ([docs](docs/modules/worker/README.md)) |
| `crates/<domain>` | One crate per domain: accounts, achievements, admin, calendar, campus, career_lab, catalog, circles, comics, companies, donate, email_verification, events, groups, identity, integrations, interns, leaderboard, links, media_content, mentors, notify, orgs, profile, projects, roles, site, tasks, users, vouchers. Each has `docs/modules/<crate>/` |
| `worker_templates/` | The mail templates the worker embeds at build time (`include_str!`) |
| `scripts/` | `check.sh`, local databases, serving, parity, job parity, benchmarks, PGO build |
| `tools/` | Python: parity harness, seeding, benchmark drivers, reports |
| `bench/` | Benchmark scenarios and results |
| `docs/` | Everything written down: [docs/README.md](docs/README.md) |

## How to make a change

1. **Read first.** The crate's module page (`docs/modules/<crate>/`), the ADRs it links, and the crate's `lib.rs` header. For behaviour that mirrors Django, read the Django source the module page cites.
2. **Follow the patterns** in [patterns.md](docs/engineering/patterns.md): thin handler (extractor, permission, parse, validate, transaction, after-commit side effects, envelope), queries in the feature's files, shared rules from `platform`.
3. **Write the tests** with the code: unit tests for the rules, API tests for routes (access, exact bodies, refusals, rows written), a burst test for racing writes.
4. **Run `scripts/check.sh`**, then hand mutation on the logic you changed. Run parity (seeds 1 and 2) when a route with a Django twin changes behaviour.
5. **Update the docs** that describe what changed, and the route's OpenAPI annotation if the crate is documented ([openapi.md](docs/engineering/openapi.md)); regenerate `docs/api/openapi.json`.
6. **Check the definition of done**: [production-readiness.md](docs/engineering/production-readiness.md).
7. **Commit** (below).

## Code conventions in brief

Details and reasons: [code-standards.md](docs/engineering/code-standards.md).
- Handlers return `ApiResult<Response>`; errors are `ApiError` values that match Django's answers; internal errors become a 500 with an `error_id`.
- No `unwrap`/`expect` on anything a request, the database or the network can influence.
- SQL is bound parameters only (`platform::sql` for dynamic filters); exact matches are compared in Rust, because the collation folds case and accents.
- No N+1 queries; large outputs stream.
- One transaction per write; lock the user row first; audit rows and karma inside the transaction; jobs and mails after the commit; job handlers idempotent.
- UTC everywhere; format with `platform::time`.
- Every public item documented; pure public functions have runnable examples; comments say why and cite `file.py:line` and defect ids.
- `tracing` with structured fields; never log secrets, tokens, codes, bodies or full email addresses.

## Git

- Maintainers and the agents working for them commit straight to `main` in small commits, each passing `scripts/check.sh`. Outside contributors open a pull request ([CONTRIBUTING.md](CONTRIBUTING.md)).
- Subject: `<area>: <what changed>`, lower case (`vouchers: …`, `perf(links): …`, `docs: …`). The body says why, and the evidence: tests, mutants, parity, benchmark numbers.
- Stage explicit paths; never `git add -A` or `git add .` (confidential files sit in the tree).
- Never force-push or rewrite pushed history. No AI attribution or `Co-Authored-By` trailers.
- Each git worktree needs its own `CARGO_TARGET_DIR`: worktrees sharing one target directory produce stale builds.

## Known traps

- MySQL 8.4: wrap a correlated `JSON_TABLE` in `(EXISTS (...)) = 1`, never a bare `EXISTS`; never use `COLLATE` in a `FOR UPDATE` query (it scans and locks the table); `lead` is a reserved word.
- Django's unordered lists follow whichever index MySQL picks; Rust always orders explicitly.
- DRF renders Python `None` as `null`; keep it.
- A failing test, or a killed mutant, leaves rows in the test database. When fixture picks start to drift, rebuild the database from a clean dump.
- Parallel test runs need more MySQL connections than the default 151.
- Freshly restored databases need `ANALYZE TABLE` before parity or benchmarks, or the planner picks cross products.
- Never compile while a benchmark runs; benchmark snapshot binaries. `MULEARN_RS_THROTTLE_FACTOR` raises the rate limits for load runs.

## Where to find things

| Need | Read |
|---|---|
| The system, crates, request path | [architecture/overview.md](docs/architecture/overview.md) |
| What every response must keep | [architecture/wire-contract.md](docs/architecture/wire-contract.md) |
| Settings and environment variables | [architecture/configuration.md](docs/architecture/configuration.md) |
| The OpenAPI description and how to extend it | [api/README.md](docs/api/README.md), [engineering/openapi.md](docs/engineering/openapi.md) |
| Why things are the way they are | [adr/README.md](docs/adr/README.md) |
| A crate's routes, rules and differences | `docs/modules/<crate>/README.md` |
| Roles and who may do what | [roles/README.md](docs/roles/README.md), [roles/permission-matrix.md](docs/roles/permission-matrix.md) |
| Tests, databases, parity, benchmarks, PGO | [operations/README.md](docs/operations/README.md) |
| Moving a route from Django, and back | [operations/cutover-and-rollback.md](docs/operations/cutover-and-rollback.md) |
| How we write code | [engineering/README.md](docs/engineering/README.md) |
| What each migration wave delivered | [slices/README.md](docs/slices/README.md) |
| Performance against Django | [performance/README.md](docs/performance/README.md) |
