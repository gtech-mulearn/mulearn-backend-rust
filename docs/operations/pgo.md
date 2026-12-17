# PGO build

The production binary is built with fat LTO, one codegen unit, `panic=abort`, and profile-guided optimisation ([ADR 0010](../adr/0010-pgo-fat-lto-release-build.md)).

```sh
scripts/pgo_build.sh
# result: $HOME/.cache/mulearn-rs/target-pgo-use/dist/mulearn-api
```

## Steps the script runs

1. **Instrumented build.** `cargo build --profile dist` with `-Cprofile-generate`, in its own target directory.
2. **Training run.** The instrumented server runs on `mu_bench` (127.0.0.1:8200) and serves `tools/bench.py warm` with three fixture seeds at half scale, about 30,000 requests. It then gets SIGTERM, so it writes its profile on the normal shutdown path.
3. **Merge.** `llvm-profdata merge`, using rustup's `llvm-tools`, so the format matches rustc's LLVM. Only the server's profile is merged. Build scripts and proc-macros also write `.profraw` files during the instrumented build; they describe the compiler's work and are left out.
4. **Final build.** `cargo build --profile dist` with `-Cprofile-use`. It takes about 3 minutes on the reference machine.

## After a build

- Run the test suite and a parity run on the new binary: `scripts/parity_run.sh pgo` with `MULEARN_RS_BIN` set.
- Measure it with `scripts/bench_stage.sh` (median of 5, alternating with the plain `dist` build), then the per-operation benchmark.
- **Rebuild the profile when the code changes.** A profile from an older build still applies, but less of it matches.
- **Widen the training set as waves add routes.** Wave 1 will add its GET mix to step 2.

## Profiles

| Profile | LTO | Codegen units | Panic | Use |
|---|---|---|---|---|
| `release` | thin | default | unwind | Development, tests, the `safe_rust` and `soa_simd` stages |
| `dist` | fat | 1 | abort | Production; the PGO build uses this profile |

Wave 0 whole-workload results: `dist` 4.16 s and PGO 4.02 s (141× Django), 47.8 MB peak RSS.
