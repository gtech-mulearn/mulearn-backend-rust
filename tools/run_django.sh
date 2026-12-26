#!/usr/bin/env bash
# Runs the legacy Django backend (the mulearnbackend checkout, branch dev, or DJANGO_DIR) against the local benchmark
# database, for the parity harness and the baseline benchmark.
#
#   tools/run_django.sh gunicorn [port] [workers]   # best-effort: gthread workers, 4 threads each
#   tools/run_django.sh runserver [port]            # as production runs it today (manage.py runserver)
#
# Reads mulearnbackend/.env for everything else (secrets stay there); the variables below override
# it, because python-decouple prefers the process environment over .env. The MEDIA_* values default to
# dummies (dev's settings require them); a media parity run passes its own test values. Nothing in
# the backend checkout is changed.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
mode="${1:-gunicorn}"
port="${2:-8100}"
workers="${3:-12}"
venv="${DJANGO_VENV:-$HOME/.cache/mulearn-rs/django-dev-venv}"

export DATABASE_NAME="${BENCH_DB:-mu_bench}"
export REDIS_HOST=127.0.0.1
export REDIS_PORT="${BENCH_REDIS_PORT:-6390}"
export DEBUG=False
export ALLOWED_HOSTS='*'
export SYSTEM_ADMIN_ID=00000000-0000-4000-8000-000000000001
export FROM_MAIL=bench@example.test
# Mail never leaves the process: role verification sends synchronously (dash_user_views.py:356), and
# .env names a real SMTP server.
export EMAIL_BACKEND=django.core.mail.backends.locmem.EmailBackend
export MEDIA_GRANT_KEY_ID="${MEDIA_GRANT_KEY_ID:-bench}" MEDIA_GRANT_PRIVATE_KEY="${MEDIA_GRANT_PRIVATE_KEY:-bench}"
export MEDIA_PUBLIC_BASE_URL="${MEDIA_PUBLIC_BASE_URL:-http://media.invalid}"
export MEDIA_SERVICE_SECRET="${MEDIA_SERVICE_SECRET:-bench}" MEDIA_WORKER_URL="${MEDIA_WORKER_URL:-http://media-worker.invalid}"
# No push leaves this machine: with empty credentials Django answers "Push is not configured".
export FIREBASE_CREDENTIALS=""
export R2_PUBLIC_BASE_URL=http://r2.invalid

# DJANGO_DIR picks another checkout of the backend (a worktree at a later baseline); it needs
# the same .env (a symlink) and a logs/ folder.
cd "${DJANGO_DIR:-$root/mulearnbackend}"
case "$mode" in
  gunicorn)
    exec "$venv/bin/python" -m gunicorn -k gthread --threads 4 -w "$workers" -b "127.0.0.1:$port" \
      --timeout 60 --access-logfile /dev/null mulearnbackend.wsgi ;;
  runserver)
    exec "$venv/bin/python" manage.py runserver --noreload "127.0.0.1:$port" ;;
  *) echo "mode must be gunicorn or runserver" >&2; exit 2 ;;
esac
