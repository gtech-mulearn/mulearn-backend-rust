#!/usr/bin/env bash
# Builds the PGO binary (BLUEPRINT.md section 5), the way the pgo_lto stage was measured:
#   1. an instrumented `dist` build (-Cprofile-generate) in its own target directory;
#   2. the instrumented server on mu_bench (127.0.0.1:8200), driven by tools/bench.py warm with
#      three fixture seeds at half scale (about 30k requests), then stopped with SIGTERM so it
#      writes its profile on the normal shutdown path;
#   3. llvm-profdata merge of the server's profile only. The instrumented build also runs build
#      scripts and proc-macros, which write their own .profraw files into the same directory; their
#      profiles describe the compiler's work, not the server's, so they are left out;
#   4. the final `dist` build with -Cprofile-use, printed at the end.
#
#   scripts/pgo_build.sh
#
# Uses rustup's llvm-tools llvm-profdata, so the profile format matches rustc's LLVM. Do not run a
# benchmark at the same time. Outbound URLs point at localhost.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
ws="$(cd "$here/.." && pwd)"
cache="$HOME/.cache/mulearn-rs"
data="$cache/pgo-data"
gen="$cache/target-pgo-gen"
use="$cache/target-pgo-use"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
source "$HOME/.cargo/env"
profdata="$(rustc --print sysroot)/lib/rustlib/x86_64-unknown-linux-gnu/bin/llvm-profdata"
[[ -x "$profdata" ]] || { echo "missing $profdata: rustup component add llvm-tools" >&2; exit 2; }
if ss -ltn | grep -q ":8200 "; then echo "port 8200 is busy" >&2; exit 2; fi

cd "$ws"
rm -rf "$data" && mkdir -p "$data"
CARGO_TARGET_DIR="$gen" RUSTFLAGS="-Cprofile-generate=$data" cargo build --profile dist -p server
before="$(ls "$data")"

AUTH_DOMAIN=http://127.0.0.1:8199 DISCORD_WEBHOOK_LINK= MULEARN_RS_BIN="$gen/dist/mulearn-api" BENCH_DB=mu_bench \
    "$here/serve_rust.sh" pgo 8200 >"$work/server.log" 2>&1 &
pid=$!
for _ in $(seq 1 120); do
    [[ $(curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1:8200/api/v1/leaderboard/students/ || true) == 200 ]] && break
    sleep 1
done
cp "$ws/bench/results/bench_fixtures.json" "$work/fx42.json"
for seed in 7 13; do python3 "$ws/tools/bench.py" prepare --db mu_bench --seed "$seed" --out "$work/fx$seed.json"; done
for fx in "$work"/fx*.json; do
    python3 "$ws/tools/bench.py" warm --base http://127.0.0.1:8200/api/v1 --fixtures "$fx" \
        --label pgo-train --scale 0.5 --out "$work/train-$(basename "$fx")"
done
kill -TERM "$pid"
wait "$pid" || true

# The server's profile is the one file that appeared after the build.
server_profile="$(comm -13 <(echo "$before") <(ls "$data") | grep '\.profraw$')"
[[ $(echo "$server_profile" | wc -l) == 1 ]] || { echo "expected one new .profraw, got: $server_profile" >&2; exit 2; }
"$profdata" merge -o "$data/merged.profdata" "$data/$server_profile"
CARGO_TARGET_DIR="$use" RUSTFLAGS="-Cprofile-use=$data/merged.profdata -Cllvm-args=-pgo-warn-missing-function" \
    cargo build --profile dist -p server
echo "PGO binary: $use/dist/mulearn-api"
