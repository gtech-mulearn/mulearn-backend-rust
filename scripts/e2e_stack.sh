#!/usr/bin/env bash
# The local end-to-end stack: mulearn-api, mulearn-worker, the authserver, a gateway and an SMTP sink, all on a
# fresh copy of the e2e database (scripts/local_db.sh e2e) and a Redis of its own. The dashboard runs against the
# gateway. The copy (E2E_DB, default mu_test_e2e_ui) is made from E2E_SOURCE (default mu_test_e2e) at each start,
# so what the browser runs write never reaches the source that parity and the load test copy from;
# E2E_KEEP_DB=1 keeps the copy of an earlier start.
#
#   scripts/e2e_stack.sh start API_BIN WORKER_BIN   start everything; logs and pids in $E2E_RUN
#   scripts/e2e_stack.sh stop                       stop what start started (by its pids only)
#   scripts/e2e_stack.sh status                     what answers
#
#   gateway      127.0.0.1:8080   the dashboard's API base (tools/e2e_gateway.py)
#   mulearn-api  127.0.0.1:8200
#   authserver   127.0.0.1:8001   the authserver checkout's rust-migration branch, venv $E2E_AUTH_VENV
#   worker       127.0.0.1:9211   /healthz; sends mail to the sink
#   smtp sink    127.0.0.1:2525   mails kept in $E2E_RUN/mails (tools/e2e_smtp.py)
#   redis        127.0.0.1:6391   container mulearn-e2e-redis (never 6379, another project's)
#
# Secrets: the run makes its own SECRET_KEY, PROTECTED_API_KEY and BACKEND_API_KEY, shared by mulearn-api and
# the authserver and never the real ones; tokens minted for the run are signed with that key. From the
# backend's .env it takes only the local database login (127.0.0.1:3306), passed to the authserver unprinted.
# Nothing leaves the machine: outbound HTTP goes to a dead proxy, push has no credentials, mail goes to the sink.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
ws="$(cd "$here/.." && pwd)"
root="$(cd "$ws/.." && pwd)"
run="${E2E_RUN:-/mnt/storage/mulearn-rs/e2e/run}"
db="${E2E_DB:-mu_test_e2e_ui}"
source_db="${E2E_SOURCE:-mu_test_e2e}"
front="${E2E_FRONT:-http://localhost:3100}"
auth_venv="${E2E_AUTH_VENV:-/mnt/storage/mulearn-rs/venvs/authserver}"
redis=redis://127.0.0.1:6391

[[ "$db" =~ ^mu_test[a-z0-9_]*$ ]] || { echo "E2E_DB must be a mu_test* database" >&2; exit 2; }

started() { [[ -f "$run/pids" ]] && grep -q . "$run/pids"; }

wait_for() {  # name url [tries]
    for _ in $(seq 1 "${3:-60}"); do
        curl -s -o /dev/null -m 2 "$2" && { echo "  $1 up"; return 0; }
        sleep 1
    done
    echo "  $1 did not answer at $2; see $run/$1.log" >&2
    return 1
}

start() {
    local api_bin="${1:?API binary}" worker_bin="${2:?worker binary}"
    started && { echo "already started (pids in $run/pids); stop first" >&2; exit 2; }
    for port in 8080 8200 8001 9211 2525; do
        ss -ltn | grep -q ":$port " && { echo "port $port is busy" >&2; exit 2; }
    done
    podman exec mulearn-e2e-redis redis-cli ping >/dev/null || { echo "start the mulearn-e2e-redis container first" >&2; exit 2; }
    [[ "${E2E_KEEP_DB:-0}" == 1 ]] || "$here/local_db.sh" clone "$db" "$source_db"
    mkdir -p "$run/mails" && chmod 700 "$run"
    : > "$run/pids"
    umask 077
    # Keys for this run only, kept in a 0600 file so a restart of one server can reuse them.
    if [[ ! -s "$run/keys.env" ]]; then
        printf 'SECRET_KEY=%s\nPROTECTED_API_KEY=%s\nBACKEND_API_KEY=%s\n' \
            "$(openssl rand -hex 32)" "$(openssl rand -hex 24)" "$(openssl rand -hex 24)" > "$run/keys.env"
    fi
    set -a; . "$run/keys.env"; set +a
    export HTTPS_PROXY=http://127.0.0.1:9 HTTP_PROXY=http://127.0.0.1:9 https_proxy=http://127.0.0.1:9 \
        http_proxy=http://127.0.0.1:9 NO_PROXY=127.0.0.1,localhost no_proxy=127.0.0.1,localhost

    setsid python3 "$ws/tools/e2e_smtp.py" --listen 127.0.0.1:2525 --dir "$run/mails" > "$run/smtp.log" 2>&1 &
    echo $! >> "$run/pids"

    # mulearn-api: serve_rust.sh sets the stand-ins (media, push, Discord); these override it for the stack.
    (
        export BENCH_DB="$db" MULEARN_RS_BIN="$api_bin" BENCH_REDIS_PORT=6391
        export AUTH_DOMAIN=http://127.0.0.1:8001 BE_DOMAIN_NAME=http://127.0.0.1:8080 FR_DOMAIN_NAME="$front"
        export MULEARN_RS_TRUSTED_PROXIES=1 MULEARN_RS_THROTTLE_FACTOR="${E2E_THROTTLE_FACTOR:-1}"
        export MULEARN_RS_CELERY_BROKER="$redis/2" MULEARN_RS_DJANGO_CACHE_REDIS="$redis/1"
        export MULEARN_RS_WORKER_TASKS=mu_celery.task.send_email ORG_PARTNER_API_KEY="$PROTECTED_API_KEY"
        export RAZORPAY_ID=rzp_e2e_mulearn RAZORPAY_SECRET=e2e-razorpay-secret MULEARN_RS_RAZORPAY_BASE_URL=http://127.0.0.1:9
        export DISCORD_WEBHOOK_LINK=http://127.0.0.1:9/webhook LOGGER_DIR_PATH="$run/app-logs" RUST_LOG="${RUST_LOG:-info}"
        mkdir -p "$run/app-logs"
        exec setsid "$here/serve_rust.sh" pgo 8200
    ) > "$run/api.log" 2>&1 &
    echo $! >> "$run/pids"

    (
        export MULEARN_RS_ENV_FILE="$root/mulearnbackend/.env" DATABASE_NAME="$db" REDIS_HOST=127.0.0.1 REDIS_PORT=6391
        export MULEARN_RS_CELERY_BROKER="$redis/2" MULEARN_RS_DJANGO_CACHE_REDIS="$redis/1" MULEARN_RS_WORKER_ADDR=127.0.0.1:9211
        export MULEARN_RS_WORKER_NAME=e2e MULEARN_RS_WORKER_TASKS=mu_celery.task.send_email MULEARN_RS_WORKER_SCHEDULE=
        export EMAIL_HOST=127.0.0.1 EMAIL_PORT=2525 EMAIL_USE_TLS=False EMAIL_USE_SSL=False EMAIL_HOST_USER= \
            EMAIL_HOST_PASSWORD= FROM_MAIL=noreply@mulearn.test
        export FIREBASE_CREDENTIALS="" MULEARN_RS_FCM_BASE_URL=http://127.0.0.1:9/fcm FR_DOMAIN_NAME="$front"
        export MULEARN_RS_LOG_FORMAT=json RUST_LOG="${RUST_LOG:-info}"
        exec setsid "$worker_bin"
    ) > "$run/worker.log" 2>&1 &
    echo $! >> "$run/pids"

    # The authserver on the same database, with the backend's local login (read here, never printed).
    (
        cd "$root/authserver"
        set -a
        # shellcheck disable=SC1090
        . <(grep -E '^DATABASE_(USER|PASSWORD|HOST|PORT)=' "$root/mulearnbackend/.env" | tr -d '\r')
        set +a
        export DATABASE_ENGINE=django.db.backends.mysql DATABASE_NAME="$db" REDIS_HOST=127.0.0.1 REDIS_PORT=6391
        export DEBUG=False ALLOWED_HOSTS=127.0.0.1,localhost CORS_ALLOWED_ORIGINS="$front" CSRF_TRUSTED_ORIGINS="$front"
        export MULEARN_BACKEND_URL=http://127.0.0.1:8080 FR_DOMAIN_NAME="$front" ALLOW_LOCALHOST_REDIRECTS=True
        export AUTH_PUBLIC_URL=http://127.0.0.1:8001 OIDC_ISSUER=http://127.0.0.1:8001 LOGGER_DIR_PATH="$run/auth-logs"
        export EMAIL_BACKEND=django.core.mail.backends.smtp.EmailBackend EMAIL_HOST=127.0.0.1 EMAIL_PORT=2525 \
            EMAIL_USE_TLS=False EMAIL_HOST_USER= EMAIL_HOST_PASSWORD= FROM_MAIL=noreply@mulearn.test
        export SOCIAL_AUTH_GOOGLE_OAUTH2_KEY=e2e-web.apps.googleusercontent.com SOCIAL_AUTH_GOOGLE_OAUTH2_SECRET=e2e-google-secret \
            GOOGLE_ALLOWED_CLIENT_IDS=e2e-web.apps.googleusercontent.com RATE_LIMIT_TRUSTED_PROXIES=1
        OIDC_RSA_PRIVATE_KEY="$(openssl genrsa 2048 2>/dev/null)"; export OIDC_RSA_PRIVATE_KEY
        mkdir -p "$run/auth-logs"
        exec setsid "$auth_venv/bin/python" manage.py runserver --noreload 127.0.0.1:8001
    ) > "$run/auth.log" 2>&1 &
    echo $! >> "$run/pids"

    setsid python3 "$ws/tools/e2e_gateway.py" --listen 127.0.0.1:8080 --api http://127.0.0.1:8200 \
        --auth http://127.0.0.1:8001 > "$run/gateway.log" 2>&1 &
    echo $! >> "$run/pids"

    wait_for api http://127.0.0.1:8200/api/v1/leaderboard/college/ 90
    wait_for worker http://127.0.0.1:9211/healthz 30
    wait_for auth http://127.0.0.1:8001/api/v1/auth/token-verification/ 60
    wait_for gateway http://127.0.0.1:8080/api/v1/leaderboard/college/ 10
    echo "stack up: dashboard API base http://127.0.0.1:8080, logs in $run"
}

stop() {
    started || { echo "nothing started"; return 0; }
    while read -r pid; do
        # Each server runs in its own session (setsid): stop the whole session it leads.
        pkill -TERM -s "$pid" 2>/dev/null || kill "$pid" 2>/dev/null || true
    done < "$run/pids"
    : > "$run/pids"
    echo "stopped"
}

status() {
    for pair in gateway:http://127.0.0.1:8080/api/v1/leaderboard/college/ api:http://127.0.0.1:8200/api/v1/leaderboard/college/ \
                auth:http://127.0.0.1:8001/api/v1/auth/token-verification/ worker:http://127.0.0.1:9211/healthz; do
        printf '%-8s %s\n' "${pair%%:*}" "$(curl -s -o /dev/null -m 2 -w '%{http_code}' "${pair#*:}" || echo down)"
    done
}

case "${1:-}" in
    start) shift; start "$@" ;;
    stop) stop ;;
    status) status ;;
    *) sed -n '2,20p' "$0"; exit 2 ;;
esac
