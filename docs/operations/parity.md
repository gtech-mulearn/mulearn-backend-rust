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

- **MATCH:** identical after normalisation (key order, role lists as sets, tie groups as sets, floats within 1e-9).
- **INTENDED:** explained by a catalogued fix (a latent-bug number) or an accepted difference. Each rule rechecks the data behind it, for example by recomputing a karma sum in SQL. A status code alone never makes a difference INTENDED.
- **REGRESSION:** anything else. Bisect, fix, and rerun, up to 5 iterations per wave.

Wave 0 result: 5 seeds, 1,335 requests, 1,135 MATCH, 200 INTENDED, 0 REGRESSION (release binary, with B23 and B25). The PGO binary built before those two fixes also passed: 1,325 requests, 0 REGRESSION.

`scripts/serve_rust.sh` refuses a release or dist binary older than the sources, so a run cannot test stale code by mistake.

## Checking the harness itself

```sh
# Django against itself: must be all MATCH
scripts/parity_run.sh release --seeds 1 --reads-only --rust http://127.0.0.1:8101 --rs-db mu_parity_dj
# A corrupted Rust copy: must report REGRESSIONs
PARITY_MUTATE_SQL="UPDATE wallet SET karma = karma + 1" scripts/parity_run.sh release --seeds 1 --reads-only
```
