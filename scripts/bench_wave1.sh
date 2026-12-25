#!/usr/bin/env bash
# Wave 1 (public reads) workload benchmark (tools/bench_wave1.py):
#   1. a fresh copy of mu_bench as mu_parity_w1 (skip with BENCH_OPS_REUSE_DB=1); with
#      BENCH_W1_LAYER=1 the copy also gets the wave 1 layer (local_db.sh bench-w1), which
#      bench/scenarios/wave1_seeded.json needs; BENCH_LAYER_SQL=FILE runs that SQL file on the copy
#      afterwards (bench/scenarios/wave3_layer.sql for bench/scenarios/wave3_get.json); BENCH_SOURCE_DB=DB
#      copies DB instead of mu_bench (mu_parity for bench/scenarios/wave4a_get.json);
#   2. the bench Redis cache db (1) emptied;
#   3. Django dev on 8101 (gunicorn, 12 workers x 4 threads) and, when BINARY is given,
#      mulearn-api on 8201, both on mu_parity_w1;
#   4. tools/bench_wave1.py with the given arguments; the servers are stopped on exit.
#
#   scripts/bench_wave1.sh [BINARY] -- [bench_wave1.py args...]
#
# Without BINARY only Django runs (the wave's legacy_baseline). Never compile while this runs.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
ws="$(cd "$here/.." && pwd)"
bin=""
if [[ $# -gt 0 && "$1" != -- ]]; then bin="$1"; shift; fi
[[ "${1:-}" == -- ]] && shift
[[ -z "$bin" || -x "$bin" ]] || { echo "no binary at $bin" >&2; exit 2; }
logs="${BENCH_LOGS:-${TMPDIR:-/tmp}/mulearn-bench-wave1}"
mkdir -p "$logs"

for port in 8101 8201 8199; do
    if ss -ltn | grep -q ":$port "; then echo "port $port is busy: stop what runs there first" >&2; exit 2; fi
done
if [[ "${BENCH_OPS_REUSE_DB:-0}" != 1 ]]; then
    if [[ "${BENCH_W1_LAYER:-0}" == 1 ]]; then "$here/local_db.sh" bench-w1 mu_parity_w1
    else "$here/local_db.sh" clone mu_parity_w1 "${BENCH_SOURCE_DB:-mu_bench}"; fi
fi
if [[ -n "${BENCH_LAYER_SQL:-}" ]]; then
    bash "$ws/../_worktrees/.tools/devclone.sh" sql mu_parity_w1 --default-character-set=utf8mb4 -e "$(cat "$BENCH_LAYER_SQL")"
    echo "applied $BENCH_LAYER_SQL to mu_parity_w1"
fi
podman exec mulearn-bench-redis redis-cli -n 1 FLUSHDB >/dev/null

pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; wait 2>/dev/null || true; }
trap cleanup EXIT
# Nothing in this workload calls out, but point both servers at a closed local port to be sure.
export AUTH_DOMAIN=http://127.0.0.1:8199 DISCORD_WEBHOOK_LINK=http://127.0.0.1:8199/webhook
# Every request comes from 127.0.0.1, so Rust's per-client limits (60 a minute on the public
# calendars) would answer 429. Django has none on these routes: raise Rust's rates so both
# servers do the same work; the limiter still counts every request.
export MULEARN_RS_THROTTLE_FACTOR=100000
BENCH_DB=mu_parity_w1 "$ws/tools/run_django.sh" gunicorn 8101 12 >"$logs/django.log" 2>&1 &
pids+=($!)
extra=()
if [[ -n "$bin" ]]; then
    BENCH_DB=mu_parity_w1 MULEARN_RS_BIN="$bin" "$here/serve_rust.sh" pgo 8201 >"$logs/rust.log" 2>&1 &
    pids+=($!)
    extra=(--rust http://127.0.0.1:8201 --rust-pgrep "^${bin}\$")
fi

ready() { [[ "$(curl -s -o /dev/null -w '%{http_code}' "$1/api/v1/leaderboard/college/" || true)" == 200 ]]; }
for _ in $(seq 1 120); do
    ready http://127.0.0.1:8101 && { [[ -z "$bin" ]] || ready http://127.0.0.1:8201; } && break
    sleep 1
done
ready http://127.0.0.1:8101 || { echo "django not ready; logs in $logs" >&2; exit 2; }
python3 "$ws/tools/bench_wave1.py" "${extra[@]}" "$@"
