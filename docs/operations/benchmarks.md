# Benchmarks

Four benchmarks, all on local data and local fakes. The results feed the [performance report](../performance/django-vs-rust.html).

| Benchmark | Measures | Script | Output |
|---|---|---|---|
| Whole workload | One fixed mix of 20,240 requests: wall time and peak RSS per build stage | `scripts/bench_stage.sh` | `bench/results/bench_*_warm.json` |
| Per operation | Every migrated operation, Django and Rust side by side: requests/s, p50/p95/p99, CPU ms per request, peak RSS | `scripts/bench_ops.sh` | `bench/results/ops.json` |
| Wave 1 workload | Fixed request counts for each wave 1 GET: requests/s, p50/p95/p99, CPU ms per request, peak RSS; Django alone until wave 1 has Rust code | `scripts/bench_wave1.sh` | `bench/results/wave1_baseline.json` |
| Per function | The core functions in isolation: ns per call, Python and Rust | `tools/microbench.py`, `crates/server/examples/microbench.rs` | `bench/results/micro_py.json`, `micro_rs.json` |

**Machine for the published numbers:** AMD Ryzen 5 5500U (6 cores, 12 threads), MySQL 8.4 in rootless podman, Redis in podman on port 6390. Django runs on gunicorn with 12 workers × 4 threads.

## Whole workload

```sh
tools/run_django.sh gunicorn 8100 12            # baseline server, in its own terminal
scripts/bench_stage.sh BINARY LABEL OUT_PREFIX [RUNS]
```

- The script starts the binary on 127.0.0.1:8200 against `mu_bench`, runs `tools/bench.py warm` (concurrency 16, fixtures from `bench/results/bench_fixtures.json`) `RUNS` times, and prints the median wall time.
- Outbound URLs point at localhost, so nothing leaves the machine.

## Per operation

```sh
scripts/bench_ops.sh $HOME/.cache/mulearn-rs/target-pgo-use/dist/mulearn-api --duration 8 --out bench/results/ops.json
```

1. Copies `mu_bench` into `mu_parity_perf`, because the write scenarios change data. Set `BENCH_OPS_REUSE_DB=1` to skip the copy.
2. Empties Redis db 1.
3. Starts Django on 8101 and Rust on 8201, both on `mu_parity_perf`, with a fake authserver and webhook on 8199.
4. Runs `tools/bench_ops.py`. Options:
   - `--duration` (seconds per operation, default 8);
   - `--concurrency` (default 16);
   - `--only` (a substring filter on routes).

How it measures:
- **Each operation:** one warm-up, then `oha -z <duration>s -c 16 -w` against each server. CPU time comes from `/proc/<pid>/stat` (user + system time of all server processes) before and after, divided by the requests served.
- **Writes:** each uses its own writer account, so repeated requests do not conflict.
- **Cover DELETE:** each DELETE needs a cover to delete, so a small Python client posts a cover and then times the DELETE, on 4 threads.
- **Ports:** the script refuses to start if 8101, 8201 or 8199 is in use.

## Wave 1 workload

```sh
scripts/bench_wave1.sh -- --out "$PWD/bench/results/wave1_baseline.json"            # Django only
scripts/bench_wave1.sh BINARY -- --out "$PWD/bench/results/wave1_<stage>.json"      # Django and Rust
```

1. Copies `mu_bench` into `mu_parity_w1` (`BENCH_OPS_REUSE_DB=1` skips the copy) and empties Redis db 1.
2. Starts Django on 8101 and, with a binary, Rust on 8201, both on `mu_parity_w1`. Outbound URLs point at a closed local port.
3. Runs `tools/bench_wave1.py`. It checks that every id in `bench/scenarios/wave1_get.json` exists, warms each URL once, then runs `oha -n <count> -c 16` per scenario and reads CPU time from `/proc`. The wall time is the sum of the oha runs.

The scenario file leaves out the two throttled routes and everything that needs seeded data.

## Per function

```sh
# 1. Data for both sides, from the per-op database (reads only)
~/.cache/mulearn-rs/django-dev-venv/bin/python tools/microbench.py prepare --db mu_parity_perf \
    --out ~/.cache/mulearn-rs/microbench_data.json
# 2. Python (Django's own functions, with django.setup())
~/.cache/mulearn-rs/django-dev-venv/bin/python tools/microbench.py run \
    --data ~/.cache/mulearn-rs/microbench_data.json --out bench/results/micro_py.json
# 3. Rust (the same cases)
cargo run --release -p server --example microbench -- ~/.cache/mulearn-rs/microbench_data.json \
    > bench/results/micro_rs.json
```

**Cases:**
- `token_verify`
- `password_check` (600,000 PBKDF2 iterations)
- `form_validate`
- `page_window`
- `search_fold`
- `board_build` (36,119 rows)
- `board_page`
- `board_search`
- `envelope_top20`
- `profile_rank` (includes the database on the Python side)

Each case runs in calibrated batches and reports the median ns per call.

## Rules

- **Never compile while a benchmark runs.**
- Stop only the servers the scripts started. The scripts stop their own on exit.
- **Report medians.** Whole-workload results are the median of 3 (release) or 5 alternating runs (dist and PGO).
- Treat a result as valid only if both sides answer 2xx at the same rate. A row where both sides fail measures error paths, and the report marks it.
