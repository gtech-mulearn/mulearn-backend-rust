#!/usr/bin/env bash
# One parity iteration from a clean state (BLUEPRINT.md section 4):
#   1. two fresh copies of mu_parity, or of PARITY_SOURCE (mu_parity_dj for Django, mu_parity_rs for Rust);
#      PARITY_SOURCE=mu_test_e2e compares on the dev clone's real rows (scripts/local_db.sh e2e);
#      PARITY_SETUP_SQL, when set, runs on both copies (the dev clone's schema drift, end-to-end.md);
#   2. the bench Redis cache db (1) emptied, so Django serves no board cached from an earlier run;
#   3. Django dev on 8101 (gunicorn) and mulearn-api on 8201, both pointed at the fake authserver
#      and Discord webhook that tools/parity.py serves on 127.0.0.1:8199;
#   4. tools/parity.py with the given arguments; both servers are stopped on exit.
#
#   scripts/parity_run.sh [release|dist|pgo] [parity.py args...]
#
# Two Rust builds instead of Django and Rust: PARITY_BASELINE_BIN=<an older mulearn-api> serves the
# Django side (8101, mu_parity_dj) with that binary, so a refactor that must change no answer (the
# roles-as-data plan's step 2) is checked build against build. The baseline gets its own Redis cache and
# broker dbs (11 and 12, emptied first): two Rust servers on one db would share throttle counters, role
# cache versions and one-time tokens. Any verdict but MATCH then needs a look: an INTENDED rule explains a
# difference from Django, not a change between two Rust builds.
#
# Self-tests of the harness itself:
#   scripts/parity_run.sh release --seeds 1 --reads-only --rust http://127.0.0.1:8101 --rs-db mu_parity_dj
#       Django against itself: must be all MATCH (normalisation adds no noise).
#   PARITY_MUTATE_SQL="UPDATE ..." scripts/parity_run.sh release --seeds 1 --reads-only
#       a corrupted Rust copy: must report REGRESSIONs.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
ws="$(cd "$here/.." && pwd)"
profile="${1:-release}"; shift || true
logs="${PARITY_LOGS:-${TMPDIR:-/tmp}/mulearn-parity}"
mkdir -p "$logs"

for port in 8101 8201 8199; do
    if ss -ltn | grep -q ":$port "; then echo "port $port is busy: stop what runs there first" >&2; exit 2; fi
done
source_db="${PARITY_SOURCE:-mu_parity}"
"$here/local_db.sh" clone mu_parity_dj "$source_db"
"$here/local_db.sh" clone mu_parity_rs "$source_db"
podman exec mulearn-bench-redis redis-cli -n 1 FLUSHDB >/dev/null
# The same SQL on both copies, e.g. a default for a column the dev clone has and db-scripts does not.
if [[ -n "${PARITY_SETUP_SQL:-}" ]]; then
    for db in mu_parity_dj mu_parity_rs; do
        bash "$ws/../_worktrees/.tools/devclone.sh" sql "$db" --default-character-set=utf8mb4 -e "$PARITY_SETUP_SQL"
    done
    echo "ran PARITY_SETUP_SQL on both copies"
fi
# Harness self-test: PARITY_MUTATE_SQL is run on the Rust copy only, so the run must report
# REGRESSIONs (a parity check that cannot fail proves nothing).
if [[ -n "${PARITY_MUTATE_SQL:-}" ]]; then
    bash "$ws/../_worktrees/.tools/devclone.sh" sql mu_parity_rs --default-character-set=utf8mb4 -e "$PARITY_MUTATE_SQL"
    echo "mutated mu_parity_rs for a harness self-test"
fi

pids=()
cleanup() { for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; wait 2>/dev/null || true; }
trap cleanup EXIT
export AUTH_DOMAIN=http://127.0.0.1:8199
# The fake authserver's key for its internal routes (tools/paritylib/core.py), never the real one.
export PROTECTED_API_KEY=parity-protection-key
# Rust's partner institute routes take their own key (W3-ORG-22); the same test value lets
# the og: requests compare both servers.
export ORG_PARTNER_API_KEY=parity-protection-key
# The worker key (achievement bulk-claim) is never the real one either: both servers take this value.
export BACKEND_API_KEY=parity-backend-key
# Donations: test Razorpay keys on both servers, never the account's, and Rust's Razorpay origin is a dead
# port. Django's client has a fixed origin, so the wave 5 donate areas send only requests answered before any
# Razorpay call, and the dead proxy below makes any call either server still tries fail on this machine.
export RAZORPAY_ID=rzp_parity_mulearn RAZORPAY_SECRET=parity-razorpay-secret
export MULEARN_RS_RAZORPAY_BASE_URL=http://127.0.0.1:9
# Nothing leaves the machine: an HTTP(S) call to any host but this one goes to a dead proxy.
export HTTPS_PROXY=http://127.0.0.1:9 HTTP_PROXY=http://127.0.0.1:9 https_proxy=http://127.0.0.1:9 \
    http_proxy=http://127.0.0.1:9 NO_PROXY=127.0.0.1,localhost no_proxy=127.0.0.1,localhost
# The error log pages read LOGGER_DIR_PATH, where Django also writes its own logs: a fresh folder per run, the
# same for both servers (the wave 5 error-log area writes its files there through PARITY_APP_LOGS).
export PARITY_APP_LOGS="$logs/app-logs"
rm -rf "$PARITY_APP_LOGS" && mkdir -p "$PARITY_APP_LOGS"
export LOGGER_DIR_PATH="$PARITY_APP_LOGS"
# QSeverse: a run with wave 5 gives both servers the QSeverse fake on 8199 (tools/paritylib/upstream.py; Django
# appends paths to the base without a slash, so it ends in one) and its test key. Any other run keeps Rust's
# issuer https://vc.parity.example, which the wave 2 achievement link rule (W2-IGA-39) needs: Rust takes a
# credential link only from an https issuer host, so the fake's http URL would refuse wave 2's links.
qs_django=() qs_rust=(QSEVERSE_BASE_URL=https://vc.parity.example)
in_waves=0 wave5=0
for arg in "$@"; do
    case "$arg" in
        --waves) in_waves=1 ;;
        --*) in_waves=0 ;;
        5) if (( in_waves )); then wave5=1; fi ;;
    esac
done
if (( wave5 )); then
    qs_django=(QSEVERSE_BASE_URL=http://127.0.0.1:8199/qs/ QSEVERSE_API_KEY=parity-qseverse-key)
    qs_rust=("${qs_django[@]}")
    # Media (wave 5 media areas): both servers and the harness get the same test settings. The grant key is a P-256
    # key made for this run in the log folder (never committed, never .env's); the worker is the media-worker fake
    # on 8199, which checks grants with the public key (PARITY_MEDIA_PUBLIC_KEY). Any other run keeps the
    # launchers' stand-ins.
    mkdir -p "$logs/media" && chmod 700 "$logs/media"
    openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 -out "$logs/media/grant-key.pem" 2>/dev/null
    openssl pkey -in "$logs/media/grant-key.pem" -pubout -out "$logs/media/grant-pub.pem" 2>/dev/null
    MEDIA_GRANT_PRIVATE_KEY="$(cat "$logs/media/grant-key.pem")"
    export MEDIA_GRANT_PRIVATE_KEY MEDIA_GRANT_KEY_ID=parity-media-kid MEDIA_SERVICE_SECRET=parity-media-secret \
        MEDIA_PUBLIC_BASE_URL=https://media.parity.example MEDIA_WORKER_URL=http://127.0.0.1:8199/media-worker \
        PARITY_MEDIA_PUBLIC_KEY="$logs/media/grant-pub.pem"
fi
if [[ -n "${PARITY_BASELINE_BIN:-}" ]]; then
    [[ -x "$PARITY_BASELINE_BIN" ]] || { echo "PARITY_BASELINE_BIN is not an executable: $PARITY_BASELINE_BIN" >&2; exit 2; }
    for db in 11 12; do podman exec mulearn-bench-redis redis-cli -n "$db" FLUSHDB >/dev/null; done
    redis="redis://127.0.0.1:${BENCH_REDIS_PORT:-6390}"
    env DISCORD_WEBHOOK_LINK=http://127.0.0.1:8199/webhook/dj BENCH_DB=mu_parity_dj "${qs_rust[@]}" \
        MULEARN_RS_DJANGO_CACHE_REDIS="$redis/11" MULEARN_RS_CELERY_BROKER="$redis/12" \
        MULEARN_RS_BIN="$PARITY_BASELINE_BIN" "$here/serve_rust.sh" pgo 8101 >"$logs/baseline.log" 2>&1 &
else
    env DISCORD_WEBHOOK_LINK=http://127.0.0.1:8199/webhook/dj BENCH_DB=mu_parity_dj "${qs_django[@]}" \
        "$ws/tools/run_django.sh" gunicorn 8101 4 >"$logs/django.log" 2>&1 &
fi
pids+=($!)
env DISCORD_WEBHOOK_LINK=http://127.0.0.1:8199/webhook/rs BENCH_DB=mu_parity_rs "${qs_rust[@]}" \
    "$here/serve_rust.sh" "$profile" 8201 >"$logs/rust.log" 2>&1 &
pids+=($!)

for _ in $(seq 1 90); do
    a=$(curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1:8101/api/v1/leaderboard/college/ || true)
    b=$(curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1:8201/api/v1/leaderboard/college/ || true)
    [[ $a == 200 && $b == 200 ]] && break
    sleep 1
done
[[ $a == 200 && $b == 200 ]] || { echo "servers not ready (django $a, rust $b); logs in $logs" >&2; exit 2; }
python3 "$ws/tools/parity.py" "$@"
