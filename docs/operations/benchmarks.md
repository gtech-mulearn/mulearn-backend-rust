# Benchmarks

Four benchmarks, all on local data and local fakes. The results feed the [performance report](../performance/django-vs-rust.html).

| Benchmark | Measures | Script | Output |
|---|---|---|---|
| Whole workload | One fixed mix of 20,240 requests: wall time and peak RSS per build stage | `scripts/bench_stage.sh` | `bench/results/bench_*_warm.json` |
| Per operation | Every migrated operation, Django and Rust side by side: requests/s, p50/p95/p99, CPU ms per request, peak RSS | `scripts/bench_ops.sh` | `bench/results/ops.json` |
| Wave 1 workload | Fixed request counts for each wave 1 GET, Django and Rust in one run: requests/s, p50/p95/p99, CPU ms per request, peak RSS | `scripts/bench_wave1.sh` | `bench/results/wave1_baseline.json` (Django alone), `wave1_<stage>.json`, `wave1_seeded_<stage>.json` |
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
BENCH_W1_LAYER=1 scripts/bench_wave1.sh BINARY -- \
    --scenarios "$PWD/bench/scenarios/wave1_seeded.json" --out "$PWD/bench/results/wave1_seeded_<stage>.json"
```

1. Copies `mu_bench` into `mu_parity_w1` and empties Redis db 1. With `BENCH_W1_LAYER=1` the copy also gets the wave-1 layer: `scripts/local_db.sh bench-w1` runs `tools/seed_w1.py` with mu_bench's own recipe (seed 42, 50,000 users, 2026-12-17). `BENCH_OPS_REUSE_DB=1` skips the copy.
2. Starts Django on 8101 and, with a binary, Rust on 8201, both on `mu_parity_w1`. Outbound URLs point at a closed local port. Every request comes from 127.0.0.1, so Rust runs with `MULEARN_RS_THROTTLE_FACTOR=100000`. Without it, its per-client limit on the public calendars (60 a minute) would turn the calendar scenarios into a test of 429 answers. Django has no limit on these routes. The limiter still counts every request.
3. Runs `tools/bench_wave1.py`. It checks that every id in the scenario file exists and mints a token for scenarios marked `auth`; a scenario's `headers` (a partner key, `If-Modified-Since`) are sent as well. It warms each URL once, then runs `oha -n <count> -c 16` per scenario and reads CPU time from `/proc`. The wall time is the sum of the oha runs.

**Two scenario files:**
- `bench/scenarios/wave1_get.json`: 20 GETs that work on `mu_bench` as it is. Its Django-only run is the wave's baseline.
- `bench/scenarios/wave1_seeded.json`: 20 GETs on routes that need the layer. They cover events (anonymous, with a login, searched, featured, one event), jobs (anonymous and with a login), career lab, colleges, community partners, the TOP100 board, the richest IG page, the event calendars and the logged-in dashboard calendar.

Both leave out `external/user` and `campus-details`: their limits are part of what the route does, and the coupon check is a POST.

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
