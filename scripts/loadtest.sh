#!/usr/bin/env bash
# Rust-only load test on the e2e database (tools/loadtest.py):
#   1. a fresh copy of mu_test_e2e (scripts/local_db.sh e2e: the dev clone's rows, the seeded world merged on top)
#      as mu_parity_load, analysed; the bench Redis cache db (1) emptied;
#   2. mulearn-api on 8202 on that copy, rate limits raised (MULEARN_RS_THROTTLE_FACTOR) and the open-file limit
#      raised for the spike phase; the fake authserver and webhook on 127.0.0.1:8199 (served by loadtest.py);
#   3. tools/loadtest.py with the given arguments, under an exclusive quiet.lock so no build runs meanwhile.
#
#   scripts/loadtest.sh BINARY [loadtest.py args...]
#
# BINARY is the mulearn-api to measure (e.g. the PGO build). LOAD_SOURCE picks another source database.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
ws="$(cd "$here/.." && pwd)"
bin="${1:?binary}"; shift
[[ -x "$bin" ]] || { echo "no binary at $bin" >&2; exit 2; }
logs="${LOAD_LOGS:-${TMPDIR:-/tmp}/mulearn-load}"
mkdir -p "$logs"
for port in 8202 8199; do
    if ss -ltn | grep -q ":$port "; then echo "port $port is busy: stop what runs there first" >&2; exit 2; fi
done
exec 9>/mnt/storage/mulearn-rs/quiet.lock
flock -x 9
"$here/local_db.sh" clone mu_parity_load "${LOAD_SOURCE:-mu_test_e2e}"
# A restored copy has no index statistics: without ANALYZE the planner picks cross products.
dc="$ws/../_worktrees/.tools/devclone.sh"
bash "$dc" sql -N -e "SELECT CONCAT('ANALYZE TABLE \`', table_name, '\`;') FROM information_schema.tables
                      WHERE table_schema = 'mu_parity_load' AND table_type = 'BASE TABLE'" \
    | bash "$dc" sql mu_parity_load >/dev/null
podman exec mulearn-bench-redis redis-cli -n 1 FLUSHDB >/dev/null

pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; wait 2>/dev/null || true; }
trap cleanup EXIT
export AUTH_DOMAIN=http://127.0.0.1:8199 PROTECTED_API_KEY=parity-protection-key BACKEND_API_KEY=parity-backend-key
export MULEARN_RS_THROTTLE_FACTOR="${MULEARN_RS_THROTTLE_FACTOR:-100000}"
export HTTPS_PROXY=http://127.0.0.1:9 HTTP_PROXY=http://127.0.0.1:9 https_proxy=http://127.0.0.1:9 \
    http_proxy=http://127.0.0.1:9 NO_PROXY=127.0.0.1,localhost no_proxy=127.0.0.1,localhost
export LOGGER_DIR_PATH="$logs/app-logs" && mkdir -p "$LOGGER_DIR_PATH"
# The soft limit only: `ulimit -n` lowers the hard limit too, and then `podman exec` (devclone.sh sql, which
# loadtest.py's fixtures use) cannot give the container its own limit (crun: setrlimit RLIMIT_NOFILE: EPERM).
ulimit -Sn 65536
DISCORD_WEBHOOK_LINK=http://127.0.0.1:8199/webhook/rs BENCH_DB=mu_parity_load MULEARN_RS_BIN="$bin" \
    QSEVERSE_BASE_URL=https://vc.parity.example "$here/serve_rust.sh" pgo 8202 >"$logs/rust.log" 2>&1 &
pids+=($!)
for _ in $(seq 1 90); do
    b=$(curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1:8202/api/v1/leaderboard/college/ || true)
    [[ $b == 200 ]] && break
    sleep 1
done
[[ $b == 200 ]] || { echo "server not ready ($b); log in $logs" >&2; exit 2; }
python3 "$ws/tools/loadtest.py" --db mu_parity_load --rust http://127.0.0.1:8202 --rust-pgrep "^${bin}\$" \
    --binary "$(basename "$bin")" "$@"
