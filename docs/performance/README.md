# Performance: Django vs Rust

Open [django-vs-rust.html](django-vs-rust.html) in a browser. It is one self-contained file with no network access, and it follows the system's light or dark mode. It has:

- the headline numbers;
- the fixed workload, build by build, and each of its 11 request mixes;
- every wave 0 operation, with throughput, median latency, 99th percentile and CPU per request;
- rollups per module and per service;
- ten function-level cases;
- peak memory;
- how everything was measured.

Every chart has a table view below it.

## Wave 0 in numbers

| Measure | Django `dev` | Rust | Gain |
|---|---|---|---|
| Fixed workload, wall time | 567.3 s | 4.02 s (fat LTO + PGO) | 141× |
| Fixed workload, peak memory | 2,361 MB (12 workers) | 47.8 MB (one process) | 49× less |
| Throughput per operation | | | geometric mean ×31 over 38 operations |
| Slowest gain | authserver proxies, change-password | | about ×2 |
| Largest gain | paged and searched student boards | | over ×10,000 |
| CPU per request | | | median ×55 less |

The machine was an AMD Ryzen 5 5500U (6 cores, 12 threads) with MySQL 8.4 in a local container. Both servers used the same database copy, the same Redis and the same local fakes for the authserver and the Discord webhook.

## Reading the per-operation results

- **Throughput counts every answer, errors included.** Django answered some requests with 500 under load:
  - `PATCH ig-edit/`: 62 %. Parallel saves deadlock; this is B24, fixed in Rust by [ADR 0017](../adr/0017-lock-user-row-in-profile-writes.md).
  - `POST cover-pic/`: 12 %.
  - The public `user-profile/{muid}/`: 3.4 %.

  The page marks these rows with ⚠.
- **The proxies and change-password measure something else.** The four proxies wait on the same local fake authserver on both sides, so their gain of about ×2 mostly measures that fake. Change-password is bound by 600,000 PBKDF2 iterations on both sides.
- **Board and rank answers come from a snapshot.** Rust serves boards and ranks from an in-memory snapshot rebuilt every 60 s ([ADR 0006](../adr/0006-in-memory-ranked-snapshot.md), [ADR 0016](../adr/0016-sixty-second-freshness.md)). Django ranks with SQL on every paged or searched request. This is where the largest gains come from.

## Reading the function results

Six of the ten cases compare the same work. Four do not, and the page marks them `≠`:

- **`search_fold`:** Rust also strips accents. Python only casefolds.
- **`board_build`:** Rust also builds the columns and the folded search buffer. This runs once a minute in the background, and it is what makes `board_search` ×297 faster.
- **`board_page`:** Rust builds the 20 response rows. The Django case only slices its cached list.
- **`profile_rank`:** this one differs by design. Django runs SQL counts, Rust does a snapshot lookup.

In three of them Rust takes longer per call than the Django function:

- `search_fold` runs once per snapshot build and once per search term.
- `board_build` runs in the background.
- `board_page` takes 14 µs per request.

None of the three is on a slow path.

## Peak memory in the long run

The per-operation run also exercises every cache and every write. Its process peaks were 2,279 MB for Django's workers and 393 MB for Rust. The Rust peak grew during the run. Caches filling up and the allocator keeping freed memory are the likely causes. This has not been profiled yet.

## Rebuilding the page

```sh
scripts/bench_ops.sh $HOME/.cache/mulearn-rs/target-pgo-use/dist/mulearn-api --duration 8 --label wave0  # per operation
~/.cache/mulearn-rs/django-dev-venv/bin/python tools/microbench.py run --data ~/.cache/mulearn-rs/microbench_data.json \
    --db mu_parity_perf --out "$PWD/bench/results/micro_py.json"                                       # Django functions
cargo run --release -p server --example microbench -- ~/.cache/mulearn-rs/microbench_data.json \
    > bench/results/micro_rs.json                                                                     # Rust functions
python3 tools/perf_report.py                                                                          # writes django-vs-rust.html
```

The workload stages come from `bench/results/bench_*_warm.json` ([benchmarks.md](../operations/benchmarks.md)). Never compile while a benchmark runs.

The per-operation run used the PGO binary built before B23 and B25. Neither fix touches a measured hot path: one is an extra condition in the ig-edit role lookup, the other changes how the password is read and adds a length check. The function run used the current code, including the ASCII fast path in `search::fold`.
