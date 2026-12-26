# Contributing to mulearn-rs

Thank you for helping. This page is the short path from an idea to a merged change. The full rules are in the [engineering guide](docs/engineering/README.md); coding agents also read [AGENTS.md](AGENTS.md).

## Before you start

- **Read the module page** of the crate you will change (`docs/modules/<crate>/README.md`) and the ADRs it links. They say what the routes must do and why.
- **Talk first about anything big**: a new crate, a new dependency, a change to a shared rule in `platform`, a schema change, or a behaviour that differs from Django. Open an issue or a draft pull request describing the problem and the plan. A decision that others must follow becomes an ADR.
- **Schema changes do not happen here.** mulearn-rs shares Django's MySQL schema; alters go to the `db-scripts` repository ([ADR 0007](docs/adr/0007-shared-database-no-schema-changes.md)).

## Set up

1. Install Rust with `rustup`, Podman and Python 3. Run MySQL 8.4 in a Podman container named `mulearn-mysql` on 127.0.0.1:3306, holding `mu_dev` (a local, read-only clone of the dev database), and Redis on 127.0.0.1:6390. The scripts reach MySQL through the workspace helper `_worktrees/.tools/devclone.sh`, which is not in this repository; ask a maintainer for it and for the clone ([local-databases.md](docs/operations/local-databases.md)).
2. Check out `mulearnbackend` beside this repository and make its `.env` from `.env.sample`; it holds the settings both backends share.
3. Set `CARGO_TARGET_DIR` to a disk with about 15 GB free.
4. Build the local test database: `scripts/local_db.sh seeded mu_test 1 3000` ([local-databases.md](docs/operations/local-databases.md)).
5. Run `scripts/check.sh` once to see a green baseline.

Never point any of this at a remote, shared or production database, and never use production keys. Tests and parity use local copies and local fakes only.

## Make the change

- Follow [patterns.md](docs/engineering/patterns.md) and [code-standards.md](docs/engineering/code-standards.md): thin handlers, named permissions, one transaction per write, side effects after the commit, no N+1 queries, no `unsafe`, no `unwrap` on request data, files of at most 400 lines.
- Keep the wire contract: URLs, the envelope, field names and messages stay as Django sent them ([wire-contract.md](docs/architecture/wire-contract.md)).
- Fix the Django defects you find, and record each one with an id in the module page's table of differences ("Differences from Django"; older pages say "Changes from Django").
- Write tests with the code: every new or changed function gets one, and routes get API tests for access, exact bodies, refusals and rows written ([testing.md](docs/engineering/testing.md)).
- Update the docs your change makes wrong: the module page, the permission matrix, the configuration page, an ADR when you made a decision.

## Check it

```sh
export MULEARN_RS_TEST_ENV_FILE="$PWD/../mulearnbackend/.env"
scripts/check.sh
```

Then:
- break the logic you changed on purpose and confirm a test fails (hand mutation, [testing.md](docs/engineering/testing.md#hand-mutation));
- run parity (seeds 1 and 2) if a route that Django also serves now answers or writes differently ([parity.md](docs/operations/parity.md));
- benchmark if the change is performance-sensitive ([benchmarks.md](docs/operations/benchmarks.md));
- go through the [definition of done](docs/engineering/production-readiness.md).

## Commit and open a pull request

Maintainers commit straight to `main`; everyone else opens a pull request.

- One logical change per commit, each one passing `scripts/check.sh`.
- Subject: `<area>: <what changed>` in lower case, for example `vouchers: refuse a voucher for an inactive account`. The body explains why and gives the evidence (tests added, mutants caught, parity and benchmark results).
- Stage files by path. Never commit `.env` files, keys, parity dumps or the confidential files the `.gitignore` lists.
- Describe security fixes by their id only. Never describe how to exploit a flaw in a commit, an issue, a pull request or a doc: it may still be open in the Django backend. Report a new vulnerability privately to the maintainers instead of opening a public issue.
- In the pull request, say what changed, why, how you tested it, and anything a reviewer should look at closely. Changes to authentication, permissions, karma or money, deletion or data moves get an extra reviewer.

## License

By contributing you agree that your contribution is licensed under the [MIT License](LICENSE) of this repository.
