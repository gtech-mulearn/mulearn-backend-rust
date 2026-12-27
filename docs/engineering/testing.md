# Testing

**Every new or changed function gets a test in the same commit, helpers included.** Then prove the tests can fail (hand mutation, below). How to run the suites, and the rules that keep parallel database tests apart, are in [operations/running-tests.md](../operations/running-tests.md).

## The layers

| Layer | Where | Use it for |
|---|---|---|
| Unit tests | `#[cfg(test)] mod tests` in the module, or a sibling `*_tests.rs` / `tests.rs` file | Pure rules: forms, codes, formatting, decisions. Most tests belong here. |
| Doc tests | `///` examples on public functions | Showing and pinning a public function's contract. They run with `cargo test --doc`. |
| Property tests | `proptest!` blocks | Invariants over many inputs: pagination windows, search folding, rank order, code formats. |
| API tests | `crates/server/tests/api/<module>/` | A route end to end: real HTTP against the full router and a local `mu_test*` database, exact response bodies, rows written. |
| Concurrency tests | `crates/server/tests/api/concurrency.rs` and per-module bursts (`common::at_once`) | Writes that race: identical requests at once must all succeed or refuse cleanly, with no duplicate rows. |
| Worker tests | `crates/worker/src/**/*tests*.rs` (including `jobs/tests*.rs`) and `crates/worker/tests/binary.rs` | Message parsing, routing, scheduling, each job handler, and the binary starting and stopping. |
| Parity | `scripts/parity_run.sh`, `tools/parity.py` | Behaviour that must match Django: the same requests against Django and Rust on cloned databases ([parity.md](../operations/parity.md), [ADR 0009](../adr/0009-ab-parity-harness.md)). |
| Job parity | `scripts/job_parity.sh` | A Rust job against the Django task it replaces, on cloned databases. |
| Benchmarks | `scripts/bench_*.sh`, `tools/bench*.py` | Performance-sensitive changes ([benchmarks.md](../operations/benchmarks.md)). |

## What an API test checks

For each route a change touches:
- **access**: anonymous gets 403 with `statusCode` 1000 when the route needs a login; a user without the permission is refused; each role that should pass, passes (`common::roles` helps);
- **the exact body**, envelope included, compared as JSON, with Django's texts;
- **the database**: the rows written or not written, the audit row, the karma moved;
- **refusals**: each validation rule with its message;
- **side effects**: jobs queued on the test broker (`common::queue`), webhooks sent to the fake;
- for writes that can race, a burst of identical requests.

Use the helpers in `crates/server/tests/api/common/` (requests, fixtures, roles, fakes for the authserver, Discord, FCM and other upstreams). Read [running-tests.md](../operations/running-tests.md#fixtures-and-parallel-tests) before writing a test that creates or counts accounts: the suite runs in parallel on one database, and its account locks keep tests apart.

## Hand mutation

`cargo-mutants` is not part of the toolchain; mutation testing is done by hand, and it is required for non-trivial logic:

1. For each function you changed, make one deliberate wrong change: flip a comparison (`<` to `<=`), drop a condition, return early, change a constant by one, skip a write.
2. Run that function's tests. At least one must fail.
3. Revert the change, and repeat for the function's other important branches.
4. A change no test catches means a missing test: add it. A change that cannot alter behaviour (an equivalent mutant) is noted and skipped.

Report the result in the commit message for logic-heavy changes (for example `mutants 40/40`, or `mutants 3/5, 2 equivalent`).

Mutating a function that writes rows can leave rows behind in the test database when a test fails mid-way; see [running-tests.md](../operations/running-tests.md#fixtures-and-parallel-tests) for cleaning up.

## Test data and safety

- Tests use only local databases named `mu_test*`; the harness refuses any other host or name. Parity and benchmarks use their own local copies (`mu_parity*`, `mu_bench`) ([ADR 0008](../adr/0008-test-data-local-clone-only.md), [local-databases.md](../operations/local-databases.md)).
- **The API tests skip themselves when `MULEARN_RS_TEST_ENV_FILE` is not set.** A green run without it proves nothing about routes; `scripts/check.sh` fails in that case.
- Tests never reach a real outside service. Upstreams are local fakes on ephemeral ports, and keys are test keys.
- A test that creates rows names them so they are recognisable (the `rs-tmp-` prefix for throwaways) and does not depend on rows another test creates. A shared row a test creates on demand, such as a fixed role title the seed lacks, belongs to the seed's system account, never to the throwaway that happened to create it first: dropping that throwaway would cascade the row, and every other test's links to it, away (`common::creator_of`).

## Coverage

Aim for at least 95 % line coverage of new code, measured with `cargo llvm-cov --workspace --summary-only`. Stable Rust measures lines and regions, not branches, so pair coverage with hand mutation for branch-heavy logic.

## When parity is required

Run parity (seeds 1 and 2 are enough) when a change alters what a route answers or writes and the route still has a Django twin: a new route, a changed rule, a fix to a Django defect. A deliberate difference is marked INTENDED in the area's parity table with its latent-bug id; any REGRESSION blocks the change. Pure refactors that keep the API tests' exact bodies do not need a parity run.
