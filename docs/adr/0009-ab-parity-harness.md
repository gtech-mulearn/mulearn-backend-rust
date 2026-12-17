# 0009. Every wave passes an A/B parity run against Django before cutover

- Status: Accepted
- Date: 2026-12-17
- Deciders: migration lead

## Context

Unit and integration tests check what the Rust author expected. They cannot show that Rust answers like Django for inputs nobody thought of. The migration also changes answers on purpose ([ADR 0003](0003-fix-dont-copy.md)), so "identical output" is the wrong test.

## Decision

Before a wave's routes move, `scripts/parity_run.sh` runs:

1. Two identical database copies, `mu_parity_dj` and `mu_parity_rs`. The Django cache Redis database is emptied.
2. Django on 8101 and Rust on 8201, both pointed at a local fake authserver and webhook on 8199.
3. `tools/parity.py --seeds 1 2 3 4 5`. Per seed it draws users, boards, pages, searches, mentor scopes and token variants from the data. It sends all reads to both servers, then mutating writes on separate users per seed.
4. Each answer pair is normalised: key order, role lists as sets, rows inside one tie group as multisets, floats within ε = 1e-9. Then it is classed:
   - **MATCH**: identical;
   - **INTENDED**: every difference is explained by a named fix, and that fix's rule checked the data behind it;
   - **REGRESSION**: anything else. Exit code 1.
5. Writes are compared by the rows they leave in each copy, and by the Discord messages each server sent (message ids are masked only after the row is found in that side's database).

The harness tests itself:
- Django against Django must give 100% MATCH, so normalisation adds no noise;
- a deliberately corrupted Rust copy must give REGRESSIONs.

## Consequences

- Wave 0: 5 seeds, 1,335 requests, 0 regressions (1,325 before B23 and B25 added cases). The harness found two real bugs (B20: page 0 returned the last page; B22: 500 on change-password for accounts without a password) and one Rust regression (the UUID error message).
- Each wave adds its own request generators and rules to `tools/parity.py`.
- The harness exercises behaviour, not load. Concurrency bugs are caught by the per-operation benchmark and the concurrency tests ([ADR 0017](0017-lock-user-row-in-profile-writes.md)).

## Alternatives considered

- **Shadow traffic in production.** It would need request replay against a second database copy. That is good after cutover, too heavy before it.
- **Golden files.** Answers depend on time and data, so the files would go stale at once.
