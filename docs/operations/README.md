# Operations

Runbooks for working on `mulearn-backend-rust` locally, and for building and deploying releases.

| Runbook | Use it to |
|---|---|
| [local-databases.md](local-databases.md) | Build the throwaway databases that tests and benchmarks use |
| [running-tests.md](running-tests.md) | Run formatting, lints, unit, doc and integration tests |
| [benchmarks.md](benchmarks.md) | Measure the whole workload, each operation, and single functions |
| [deployment.md](deployment.md) | Set up AWS, GitHub and the server, deploy, roll back, and make the first release |
| [pgo.md](pgo.md) | Build the profile-guided production binary |
| [end-to-end.md](end-to-end.md) | Run the dashboard on mulearn-backend-rust in a browser as every persona, and load tests |
| [roles-seed.md](roles-seed.md) | Fill the grant tables from today's access, compare them with the code, and switch permission checks to them |

**Two rules apply everywhere except [deployment.md](deployment.md):**
- Nothing here touches a remote database or a real outside service. Databases are local copies, and outbound calls go to fakes on 127.0.0.1.
- Never compile while a benchmark runs. Both compete for the same cores.
