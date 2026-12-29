# Engineering guide

How code is written, shaped, tested and shipped in mulearn-backend-rust. These pages apply to people and coding agents alike; `AGENTS.md` at the repository root is the short version an agent reads first.

| Page | What it covers |
|---|---|
| [code-standards.md](code-standards.md) | Lints, file size, naming, errors, types, async, SQL, logging, dependencies |
| [patterns.md](patterns.md) | Crate shape, the handler steps, writes and locks, reads without N+1, caching, time, configuration, outbound calls, jobs, security, observability |
| [testing.md](testing.md) | The test layers, what an API test checks, hand mutation, test data safety, coverage, when parity is required |
| [production-readiness.md](production-readiness.md) | The definition of done: the checklist every change meets |
| [openapi.md](openapi.md) | The OpenAPI description: how a crate documents its routes, the tests that hold it true |
| [documentation.md](documentation.md) | Where each kind of doc goes, module pages, ADRs, defect ids, security wording, style |

## Reading order for a first change

1. [architecture/overview.md](../architecture/overview.md): the system, the crates, one request's path.
2. [architecture/wire-contract.md](../architecture/wire-contract.md): what every response must keep.
3. [patterns.md](patterns.md) and [code-standards.md](code-standards.md).
4. The module page of the crate you will change, under [modules/](../modules/), and the ADRs it links.
5. [testing.md](testing.md), then [operations/running-tests.md](../operations/running-tests.md) to set up the test database.
6. [production-readiness.md](production-readiness.md) before you commit.

## The one command

```sh
scripts/check.sh            # everything; exits non-zero when anything fails
scripts/check.sh --quick    # no Rust tests: for docs and scripts
```
