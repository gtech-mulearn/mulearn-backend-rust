# Operations

Runbooks for working on `mulearn-rs` locally and for moving routes in production.

| Runbook | Use it to |
|---|---|
| [local-databases.md](local-databases.md) | Build the throwaway databases that tests, parity and benchmarks use |
| [running-tests.md](running-tests.md) | Run formatting, lints, unit, doc and integration tests |
| [parity.md](parity.md) | Compare Rust with Django on the same requests and data |
| [benchmarks.md](benchmarks.md) | Measure the whole workload, each operation, and single functions |
| [pgo.md](pgo.md) | Build the profile-guided production binary |
| [end-to-end.md](end-to-end.md) | Run the dashboard on mulearn-rs in a browser as every persona, parity on real data, and load tests |
| [cutover-and-rollback.md](cutover-and-rollback.md) | Move routes to Rust in nginx, watch them, move them back |
| [roles-seed.md](roles-seed.md) | Fill the grant tables from today's access, compare them with the code, and switch permission checks to them |

**Two rules apply everywhere:**
- Nothing here touches a remote database or a real outside service. Databases are local copies, and outbound calls go to fakes on 127.0.0.1.
- Never compile while a benchmark runs. Both compete for the same cores.
