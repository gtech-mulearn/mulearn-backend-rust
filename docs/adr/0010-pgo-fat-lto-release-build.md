# 0010. Production binary: fat LTO, one codegen unit, profile-guided optimisation

- Status: Accepted
- Date: 2026-12-17
- Deciders: migration lead

## Context

The default `release` profile (thin LTO, 16 codegen units) builds quickly. LLVM can do better with the whole program in view (fat LTO, one codegen unit) and with a profile of real traffic (PGO). The rustup `llvm-tools` component ships an `llvm-profdata` that matches rustc's LLVM.

## Decision

- A `dist` profile: `lto = "fat"`, `codegen-units = 1`, `panic = "abort"`.
- `scripts/pgo_build.sh` builds the production binary:
  1. an instrumented `dist` build (`-Cprofile-generate`);
  2. a training run against `mu_bench`: the benchmark workload with three fixture seeds;
  3. `llvm-profdata merge` of the server's profile only (build scripts and proc macros also write profiles and are excluded);
  4. a `dist` build with `-Cprofile-use`.
- Benchmarks and the parity run are repeated on the PGO binary before it ships.

## Consequences

Wave 0 workload (median of 3 runs for `release`, 5 alternating runs for `dist` and PGO):

| Build | Wall time | Peak RSS |
|---|---|---|
| `release` | 4.86 s | 53 MB |
| `dist` | 4.16 s | 48 MB |
| `dist` + PGO | 4.02 s | 48 MB |

PGO adds 1–12% on board routes. Profile routes are bound by database round trips, so the next real gain there is fewer queries, not compiler work.

The PGO build takes several minutes and must not run during a benchmark. The training workload has to grow with each wave, or new routes are optimised blind.

## Alternatives considered

- **`-Ctarget-cpu=native`.** It ties the binary to the build machine's CPU. Useful only if build and production hardware match.
- **BOLT post-link optimisation.** Extra tooling for a small further gain. Revisit if CPU becomes the limit.
