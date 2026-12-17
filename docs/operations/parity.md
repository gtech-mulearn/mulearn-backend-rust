# Parity runs

Parity sends the same requests to Django and Rust, each on its own identical copy of the data, and classifies every difference ([ADR 0009](../adr/0009-ab-parity-harness.md)).

```sh
scripts/parity_run.sh [release|dist|pgo] [tools/parity.py args...]
# e.g. the full run on the PGO binary:
MULEARN_RS_BIN=$HOME/.cache/mulearn-rs/target-pgo-use/dist/mulearn-api scripts/parity_run.sh pgo
```

## What the script does

1. Builds two fresh copies of `mu_parity`: `mu_parity_dj` for Django and `mu_parity_rs` for Rust.
2. Empties the bench Redis cache (db 1), so Django serves nothing cached from an earlier run.
3. Starts Django `dev` on 127.0.0.1:8101 (gunicorn) and `mulearn-api` on 127.0.0.1:8201.
4. Runs `tools/parity.py`. The harness also serves a fake authserver and Discord webhook on 127.0.0.1:8199, which both servers use.
5. Stops both servers on exit.

## Options of `tools/parity.py`

| Option | Default | Meaning |
|---|---|---|
| `--seeds` | `1 2 3 4 5` | Request-set seeds |
| `--reads-only` | off | Skip the writes |
| `--django`, `--rust` | 8101, 8201 | Server URLs |
| `--dj-db`, `--rs-db` | `mu_parity_dj`, `mu_parity_rs` | Databases compared after writes |
| `--out` | `bench/results/parity.json` | Report (gitignored: it holds full bodies) |

## Reading the result

Every request carries a browser `Origin`, as the dashboard's do. Besides the status, the body, the rows a write leaves and the Discord messages, the harness compares these response headers: `access-control-allow-origin`, the preflight headers (allowed methods and headers as sets, max age) and the four security headers. It also sends three preflights (a login route, a public board, a path Rust does not serve) and one request with no `Origin` ([ADR 0019](../adr/0019-cors-and-security-headers-as-django.md)).

- **MATCH:** identical after normalisation (key order, role lists as sets, tie groups as sets, floats within 1e-9).
- **INTENDED:** explained by a catalogued fix (a latent-bug number) or an accepted difference. Each rule rechecks the data behind it, for example by recomputing a karma sum in SQL. A status code alone never makes a difference INTENDED.
- **REGRESSION:** anything else, and any header difference: no rule may explain one. Bisect, fix, and rerun, up to 5 iterations per wave.

Wave 0 result: 5 seeds, 1,345 requests, 1,146 MATCH, 199 INTENDED, 0 REGRESSION (release binary, 2026-12-17, with the request id, the browser headers and Wadhwani removed). Each seed sends the 4 browser cases and no longer the 2 Wadhwani boards. The first run with header checks found 15 regressions: Rust sent the security headers on preflights, Django does not. That was fixed before this run. Earlier runs: 1,335 requests with B23 and B25, and the PGO binary built before those two fixes, 1,325 requests, both 0 REGRESSION.

`scripts/serve_rust.sh` refuses a release or dist binary older than the sources, so a run cannot test stale code by mistake.

## Checking the harness itself

```sh
# Django against itself: must be all MATCH
scripts/parity_run.sh release --seeds 1 --reads-only --rust http://127.0.0.1:8101 --rs-db mu_parity_dj
# A corrupted Rust copy: must report REGRESSIONs
PARITY_MUTATE_SQL="UPDATE wallet SET karma = karma + 1" scripts/parity_run.sh release --seeds 1 --reads-only
```
