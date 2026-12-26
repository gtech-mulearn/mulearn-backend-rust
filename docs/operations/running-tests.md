# Running tests

```sh
source ~/.cargo/env
export CARGO_TARGET_DIR=/path/with/room/mulearn-rs/target   # about 11 GB; keep it off a small system disk
export MULEARN_RS_TEST_ENV_FILE="$PWD/../mulearnbackend/.env"

scripts/check.sh            # all of the below, plus the 400-line rule and the Python tool tests; non-zero on failure
```

What `scripts/check.sh` runs, for running one step alone:

```sh
cargo fmt --all -- --check                                  # rustfmt, 120 columns
cargo clippy --workspace --all-targets -- -D warnings       # all + pedantic; 0 warnings
cargo test --workspace --all-targets                        # unit, property and API tests
cargo test --workspace --doc                                # doc tests
cargo test -p server --test api vouchers::                  # one module's API tests
```

## What runs

| Kind | Where | Needs a database? |
|---|---|---|
| Unit tests | `#[cfg(test)]` in every crate | No |
| Property tests (`proptest`) | pagination windows, search folding, rank monotonicity | No |
| Doc tests | `///` examples on public functions | No |
| Integration tests | `crates/server/tests/api/*.rs` | Yes: `mu_test` |

The integration tests skip themselves when `MULEARN_RS_TEST_ENV_FILE` is not set, so a plain `cargo test` stays offline. When it is set, the harness:
- refuses any database host other than localhost, and any database not named `mu_test*`;
- starts a fake authserver and a fake Discord webhook on ephemeral local ports;
- signs tokens with a test key.

To use another test database, set `MULEARN_RS_TEST_DB=mu_test_other`. To see why a test got a 500, set `MULEARN_RS_TEST_LOG=error` (any `EnvFilter`): the server's log then shows in the failing test's output, unhandled error included.

## Coverage

```sh
cargo llvm-cov --workspace --summary-only
```

Stable Rust measures lines and regions; branch coverage needs nightly. The wave 0 result (measured 2026-12-17, with the request id and browser headers) was 96.0 % lines and 92.3 % regions. `server/src/main.rs` (signal handling only) is excluded; `serve()` is tested on a real socket.

## Concurrency tests

`crates/server/tests/api/concurrency.rs` fires 12 identical requests at once for each profile write (ig-edit, socials edit, PATCH communities) and checks that every one succeeds and that no rows are duplicated. They fail without the user-row lock ([ADR 0017](../adr/0017-lock-user-row-in-profile-writes.md)).

## Fixtures and parallel tests

The API tests run in parallel on one database. `common::pick` takes a seeded user by id at a test's own offset, and only among accounts older than the test process (`common::run_start`): signup tests create accounts whose random ids sort anywhere, and they must never shift another test's pick. A test that adds accounts holds `common::adding_accounts()` for its whole run, and a test that counts every account (the user list and export, the site's member count, a broadcast to everyone) holds `common::every_account()`, so no account appears while it counts. Module locks (`users::lock`, `groups::serial`) are taken after the accounts lock, never before.

Tests that need several users of one kind read them in one query (`users::bares`), so two picks can never name the same account while other tests change who matches. Lists that other tests add to (events, departments, colleges) are compared on the seed's rows only, or with `common::settled`. A test that fails, or a killed mutant, leaves its rows behind, and older leftovers count as seeded in the next run: rebuild a lane database from a clean dump when offsets start to drift.
