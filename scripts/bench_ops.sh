#!/usr/bin/env bash
# Per-operation benchmark, Django dev against mulearn-api (tools/bench_ops.py):
#   1. a fresh copy of mu_bench as mu_parity_perf (writes land there, never in mu_bench);
#   2. the bench Redis cache db (1) emptied;
#   3. Django dev on 8101 (gunicorn, 12 workers x 4 threads, as in the baseline) and mulearn-api on
#      8201, both on mu_parity_perf and both pointed at the fake authserver and webhook that
#      bench_ops.py serves on 127.0.0.1:8199;
#   4. tools/bench_ops.py with the given arguments; both servers are stopped on exit.
#
#   scripts/bench_ops.sh BINARY [bench_ops.py args...]
#
# BINARY is the mulearn-api to measure (e.g. the PGO build). Never compile while this runs.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
ws="$(cd "$here/.." && pwd)"
bin="${1:?binary}"; shift
[[ -x "$bin" ]] || { echo "no binary at $bin" >&2; exit 2; }
logs="${BENCH_LOGS:-${TMPDIR:-/tmp}/mulearn-bench-ops}"
mkdir -p "$logs"

for port in 8101 8201 8199; do
    if ss -ltn | grep -q ":$port "; then echo "port $port is busy: stop what runs there first" >&2; exit 2; fi
done
[[ "${BENCH_OPS_REUSE_DB:-0}" == 1 ]] || "$here/local_db.sh" clone mu_parity_perf mu_bench
podman exec mulearn-bench-redis redis-cli -n 1 FLUSHDB >/dev/null

pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; wait 2>/dev/null || true; }
trap cleanup EXIT
export AUTH_DOMAIN=http://127.0.0.1:8199
DISCORD_WEBHOOK_LINK=http://127.0.0.1:8199/webhook/dj BENCH_DB=mu_parity_perf \
    "$ws/tools/run_django.sh" gunicorn 8101 12 >"$logs/django.log" 2>&1 &
pids+=($!)
DISCORD_WEBHOOK_LINK=http://127.0.0.1:8199/webhook/rs BENCH_DB=mu_parity_perf MULEARN_RS_BIN="$bin" \
    "$here/serve_rust.sh" pgo 8201 >"$logs/rust.log" 2>&1 &
pids+=($!)

for _ in $(seq 1 120); do
    a=$(curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1:8101/api/v1/leaderboard/college/ || true)
    b=$(curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1:8201/api/v1/leaderboard/college/ || true)
    [[ $a == 200 && $b == 200 ]] && break
    sleep 1
done
[[ $a == 200 && $b == 200 ]] || { echo "servers not ready (django $a, rust $b); logs in $logs" >&2; exit 2; }
python3 "$ws/tools/bench_ops.py" --rust-pgrep "^${bin}\$" "$@"
