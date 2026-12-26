#!/usr/bin/env bash
# Builds the PGO binary (BLUEPRINT.md section 5), the way the pgo_lto stage was measured:
#   1. an instrumented `dist` build (-Cprofile-generate) in its own target directory;
#   2. three training runs of the instrumented server (127.0.0.1:8200), each at half scale, Rust only,
#      then stopped with SIGTERM so it writes its profile on the normal shutdown path:
#      - on mu_parity_pgo, a copy of mu_bench with the wave 1 layer (local_db.sh bench-w1) and the wave
#        3 layer (bench/scenarios/wave3_layer.sql): the wave 0 mix (tools/bench.py warm, three fixture
#        seeds, about 30k requests), both wave 1 mixes, the wave 2 mix and the wave 3 mix
#        (tools/bench_wave1.py, about 33k requests);
#      - on mu_parity_pgo4, a copy of mu_parity (events, circles, interns, the career lab: mu_bench has
#        none): the wave 4 mixes (wave4a_get, wave4b_get, wave4cd_get);
#      - on mu_parity_pgo5, a copy of mu_parity with both wave 5 layers (bench/scenarios/wave5a_layer.sql
#        and wave5b_layer.sql; their tables do not overlap): wave5a_get and wave5b_get, with the three
#        files wave5b_get reads written under the media root for this run (tools/bench_wave5b_media.py)
#        and removed after;
#   3. llvm-profdata merge of the server's profiles only. The instrumented build also runs build
#      scripts and proc-macros, which write their own .profraw files into the same directory; their
#      profiles describe the compiler's work, not the server's, so they are left out;
#   4. the final `dist` build with -Cprofile-use, printed at the end.
#
#   CARGO_TARGET_DIR=/mnt/storage/mulearn-rs/target scripts/pgo_build.sh
#
# The two target directories and the profile go beside CARGO_TARGET_DIR (or under
# MULEARN_RS_PGO_DIR), never under ~/.cache: two fat-LTO builds fill the OS partition.
#
# Uses rustup's llvm-tools llvm-profdata, so the profile format matches rustc's LLVM. Do not run a
# benchmark at the same time. Outbound URLs point at localhost.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
ws="$(cd "$here/.." && pwd)"
cache="${MULEARN_RS_PGO_DIR:-${CARGO_TARGET_DIR:+$(dirname "$CARGO_TARGET_DIR")}}"
[[ -n "$cache" ]] || { echo "set CARGO_TARGET_DIR or MULEARN_RS_PGO_DIR (not under ~/.cache)" >&2; exit 2; }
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
"$here/local_db.sh" bench-w1 mu_parity_pgo
"$here/local_db.sh" clone mu_parity_pgo4 mu_parity
"$here/local_db.sh" clone mu_parity_pgo5 mu_parity
layer() { bash "$ws/../_worktrees/.tools/devclone.sh" sql "$1" --default-character-set=utf8mb4 -e "$(cat "$2")"; }
layer mu_parity_pgo "$ws/bench/scenarios/wave3_layer.sql"
layer mu_parity_pgo5 "$ws/bench/scenarios/wave5a_layer.sql"
layer mu_parity_pgo5 "$ws/bench/scenarios/wave5b_layer.sql"
rm -rf "$data" && mkdir -p "$data"
CARGO_TARGET_DIR="$gen" RUSTFLAGS="-Cprofile-generate=$data" cargo build --profile dist -p server
before="$(ls "$data")"

# serve DB: the instrumented server on 127.0.0.1:8200 on DB. The training load comes from one
# address: raise the per-client limits, as the benchmarks do.
serve() {
    AUTH_DOMAIN=http://127.0.0.1:8199 DISCORD_WEBHOOK_LINK= MULEARN_RS_THROTTLE_FACTOR=100000 \
        MULEARN_RS_BIN="$gen/dist/mulearn-api" BENCH_DB="$1" \
        "$here/serve_rust.sh" pgo 8200 >"$work/server-$1.log" 2>&1 &
    pid=$!
    for _ in $(seq 1 120); do
        [[ $(curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1:8200/api/v1/leaderboard/students/ || true) == 200 ]] && break
        sleep 1
    done
}
# mixes DB MIX...: each bench/scenarios/MIX.json at half scale, Rust only.
mixes() {
    local db="$1" mix
    shift
    for mix in "$@"; do
        python3 "$ws/tools/bench_wave1.py" --db "$db" --scenarios "$ws/bench/scenarios/$mix.json" --no-django \
            --rust http://127.0.0.1:8200 --rust-pgrep "^$gen/dist/mulearn-api\$" --scale 0.5 \
            --label pgo-train --out "$work/train-$mix.json"
    done
}
# stop: SIGTERM, so the server writes its profile on the normal shutdown path.
stop() { kill -TERM "$pid"; wait "$pid" || true; }

serve mu_parity_pgo
cp "$ws/bench/results/bench_fixtures.json" "$work/fx42.json"
for seed in 7 13; do python3 "$ws/tools/bench.py" prepare --db mu_parity_pgo --seed "$seed" --out "$work/fx$seed.json"; done
for fx in "$work"/fx*.json; do
    python3 "$ws/tools/bench.py" warm --base http://127.0.0.1:8200/api/v1 --fixtures "$fx" \
        --label pgo-train --scale 0.5 --out "$work/train-$(basename "$fx")"
done
mixes mu_parity_pgo wave1_get wave1_seeded wave2_get wave3_get
stop

# The wave 4 routes read rows mu_bench does not have: a second run on the mu_parity copy.
serve mu_parity_pgo4
mixes mu_parity_pgo4 wave4a_get wave4b_get wave4cd_get
stop

# The wave 5 routes read the wave 5 layers, and the 5b file routes three files under the media root
# (serve_rust.sh's MULEARN_RS_MEDIA_ROOT): written for this run and removed after. The wave5b_get
# profile user's Django cover is written only when it does not exist, and then removed too. Rust
# checks the media grant key at start: serve_rust.sh gives it a throwaway P-256 key.
media="$(cd "$ws/.." && pwd)/mulearnbackend/media"
cover="$media/user/cover/21bd8a8f-0506-4f32-b63f-00ddfbc1afe7.png"
made=("$media/bench5b")
[[ -e "$cover" ]] || made+=("$cover")
trap 'rm -rf "$work" "${made[@]}"' EXIT
python3 "$ws/tools/bench_wave5b_media.py" "$media" "${made[@]:1}"
serve mu_parity_pgo5
mixes mu_parity_pgo5 wave5a_get wave5b_get
stop
rm -rf "${made[@]}"
made=()

# The server's profiles are the files that appeared after the build: one per run, or fewer when
# the runtime merged runs into the same file.
mapfile -t server_profiles < <(comm -13 <(echo "$before") <(ls "$data") | grep '\.profraw$')
[[ ${#server_profiles[@]} -ge 1 && ${#server_profiles[@]} -le 3 ]] \
    || { echo "expected one to three new .profraw files, got: ${server_profiles[*]}" >&2; exit 2; }
"$profdata" merge -o "$data/merged.profdata" "${server_profiles[@]/#/$data/}"
CARGO_TARGET_DIR="$use" RUSTFLAGS="-Cprofile-use=$data/merged.profdata -Cllvm-args=-pgo-warn-missing-function" \
    cargo build --profile dist -p server
echo "PGO binary: $use/dist/mulearn-api"
