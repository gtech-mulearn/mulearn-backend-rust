#!/usr/bin/env bash
# The end-to-end report's per-operation sweep (tools/e2e_sweep.py): every operation of the Django census, once
# logged out and once as each persona (E2E_SWEEP_AS: all, or keys such as learner,admin), against a second
# mulearn-api that serves a throwaway
# copy of the stack's database. The sweep deletes real rows on purpose, so it never runs on the database the
# browser runs use: the copy (mu_test_e2e_sweep) is made at the start and dropped at the end.
#
#   E2E_ADMIN_PASSWORD=... scripts/e2e_sweep.sh API_BIN CENSUS_JSON OUT_JSON
#
# Needs the e2e stack running (scripts/e2e_stack.sh start): logins go through its gateway and authserver, and
# the sweep's API checks those tokens with the stack's run keys. The sweep's API listens on 127.0.0.1:8202, has
# its own media folder, Redis databases 5 and 6 of the e2e Redis (no worker reads them, so no mail is sent), a
# dead authserver and dead outside services, and raised rate limits (MULEARN_RS_THROTTLE_FACTOR=50), so one
# persona's quick requests are not refused as a burst.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
ws="$(cd "$here/.." && pwd)"
root="$(cd "$ws/.." && pwd)"
api_bin="${1:?API binary}" census="${2:?census json}" out="${3:?output json}"
run="${E2E_RUN:-/mnt/storage/mulearn-rs/e2e/run}"
source_db="${E2E_DB:-mu_test_e2e_ui}"
db=mu_test_e2e_sweep
sweep_dir="$run/sweep"
port=8202
: "${E2E_ADMIN_PASSWORD:?set E2E_ADMIN_PASSWORD}"
[[ -s "$run/keys.env" ]] || { echo "no $run/keys.env: start the e2e stack first" >&2; exit 2; }
ss -ltn | grep -q ":$port " && { echo "port $port is busy" >&2; exit 2; }

"$here/local_db.sh" clone "$db" "$source_db"
mkdir -p "$sweep_dir/media" "$sweep_dir/app-logs"
podman exec mulearn-e2e-redis redis-cli -n 5 flushdb >/dev/null
podman exec mulearn-e2e-redis redis-cli -n 6 flushdb >/dev/null

(
    set -a; . "$run/keys.env"; set +a
    export HTTPS_PROXY=http://127.0.0.1:9 HTTP_PROXY=http://127.0.0.1:9 https_proxy=http://127.0.0.1:9 \
        http_proxy=http://127.0.0.1:9 NO_PROXY=127.0.0.1,localhost no_proxy=127.0.0.1,localhost
    export MULEARN_RS_ENV_FILE="$root/mulearnbackend/.env" DATABASE_NAME="$db" REDIS_HOST=127.0.0.1 REDIS_PORT=6391
    export MULEARN_RS_BIND="127.0.0.1:$port" MULEARN_RS_MEDIA_ROOT="$sweep_dir/media"
    MEDIA_GRANT_PRIVATE_KEY="$(openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 2>/dev/null)"
    export MEDIA_GRANT_PRIVATE_KEY MEDIA_GRANT_KEY_ID=sweep MEDIA_WORKER_URL=http://127.0.0.1:9 \
        MEDIA_SERVICE_SECRET=sweep MEDIA_PUBLIC_BASE_URL=http://media.invalid
    export SYSTEM_ADMIN_ID=00000000-0000-4000-8000-000000000001
    export FIREBASE_CREDENTIALS="" MULEARN_RS_FCM_BASE_URL=http://127.0.0.1:9/fcm
    export DISCORD_CLIENT_ID=sweep-discord DISCORD_CLIENT_SECRET=sweep-discord MULEARN_RS_DISCORD_API=http://127.0.0.1:9/discord
    export AUTH_DOMAIN=http://127.0.0.1:9 BE_DOMAIN_NAME="http://127.0.0.1:$port" FR_DOMAIN_NAME=http://localhost:3100
    export MULEARN_RS_TRUSTED_PROXIES=1 MULEARN_RS_THROTTLE_FACTOR=50
    export MULEARN_RS_CELERY_BROKER=redis://127.0.0.1:6391/5 MULEARN_RS_DJANGO_CACHE_REDIS=redis://127.0.0.1:6391/6
    export MULEARN_RS_WORKER_TASKS=mu_celery.task.send_email ORG_PARTNER_API_KEY="$PROTECTED_API_KEY"
    export RAZORPAY_ID=rzp_sweep RAZORPAY_SECRET=sweep-razorpay MULEARN_RS_RAZORPAY_BASE_URL=http://127.0.0.1:9
    export DISCORD_WEBHOOK_LINK=http://127.0.0.1:9/webhook LOGGER_DIR_PATH="$sweep_dir/app-logs"
    export MULEARN_RS_LOG_FORMAT=json RUST_LOG=warn
    exec setsid "$api_bin"
) > "$sweep_dir/api.log" 2>&1 &
api_pid=$!
cleanup() {
    pkill -TERM -s "$api_pid" 2>/dev/null || kill "$api_pid" 2>/dev/null || true
    bash "$root/_worktrees/.tools/devclone.sh" sql -e "DROP DATABASE IF EXISTS $db" >/dev/null 2>&1 || true
    podman exec mulearn-e2e-redis redis-cli -n 5 flushdb >/dev/null 2>&1 || true
    podman exec mulearn-e2e-redis redis-cli -n 6 flushdb >/dev/null 2>&1 || true
}
trap cleanup EXIT

for _ in $(seq 1 90); do
    curl -s -o /dev/null -m 2 "http://127.0.0.1:$port/api/v1/leaderboard/college/" && break
    sleep 1
done
python3 "$ws/tools/e2e_sweep.py" --census "$census" --api "http://127.0.0.1:$port" --out "$out" --as "${E2E_SWEEP_AS:-all}"
echo "server log: $sweep_dir/api.log"
