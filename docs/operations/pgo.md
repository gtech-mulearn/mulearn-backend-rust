# PGO build

The production binary is built with fat LTO, one codegen unit, `panic=abort`, and profile-guided optimisation ([ADR 0010](../adr/0010-pgo-fat-lto-release-build.md)).

```sh
CARGO_TARGET_DIR=/mnt/storage/mulearn-rs/target scripts/pgo_build.sh
# result: /mnt/storage/mulearn-rs/target-pgo-use/dist/mulearn-api (beside CARGO_TARGET_DIR, never under ~/.cache)
```

## Steps the script runs

1. **Instrumented build.** `cargo build --profile dist` with `-Cprofile-generate`, in its own target directory.
2. **Training runs.** The instrumented server runs on 127.0.0.1:8200 three times, each on its own database copy, so `mu_bench` and `mu_parity` are only read. Each run serves its mixes at half scale:
   - **`mu_parity_pgo`,** a copy of `mu_bench` with the wave-1 layer (`scripts/local_db.sh bench-w1`) and the wave-3 layer: the wave-0 mix (`tools/bench.py warm`, three fixture seeds, about 30,000 requests), then the wave-1, wave-2 and wave-3 mixes (`tools/bench_wave1.py --no-django`, about 33,000 requests);
   - **`mu_parity_pgo4`,** a copy of `mu_parity`, which has the events, circles, interns and career lab rows `mu_bench` lacks: the three wave-4 mixes;
   - **`mu_parity_pgo5`,** a copy of `mu_parity` with both wave-5 layers (`bench/scenarios/wave5a_layer.sql` and `wave5b_layer.sql`): the 5a and 5b mixes. The three files the 5b mix reads are written under the media root for this run (`tools/bench_wave5b_media.py`) and removed after.

   The load comes from one address, so the server runs with `MULEARN_RS_THROTTLE_FACTOR=100000`. After each run it gets SIGTERM, so it writes its profile on the normal shutdown path.
3. **Merge.** `llvm-profdata merge`, using rustup's `llvm-tools`, so the format matches rustc's LLVM. Only the server's profile is merged. Build scripts and proc-macros also write `.profraw` files during the instrumented build; they describe the compiler's work and are left out.
4. **Final build.** `cargo build --profile dist` with `-Cprofile-use`. It takes about 3 minutes on the reference machine.

## After a build

- Run the test suite and a parity run on the new binary: `scripts/parity_run.sh pgo` with `MULEARN_RS_BIN` set.
- Measure it with `scripts/bench_stage.sh` (median of 5, alternating with the plain `dist` build), then the per-operation benchmark.
- **Rebuild the profile when the code changes.** A profile from an older build still applies, but less of it matches.
- **Widen the training set as waves add routes.** Every wave so far has added its GET mixes to step 2; wave 5 added the third run.

## Profiles

| Profile | LTO | Codegen units | Panic | Use |
|---|---|---|---|---|
| `release` | thin | default | unwind | Development, tests, the `safe_rust` and `soa_simd` stages |
| `dist` | fat | 1 | abort | Production; the PGO build uses this profile |

Wave 0 whole-workload results: `dist` 4.16 s and PGO 4.02 s (141× Django), 47.8 MB peak RSS.
