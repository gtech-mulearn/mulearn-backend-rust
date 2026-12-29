#!/usr/bin/env bash
# Deploys an image on this server without downtime. Run it as root, from the folder that holds compose.yml
# and mulearn.env (docs/operations/deployment.md).
#
#   deploy.sh IMAGE               start IMAGE in the idle API slot, replace the worker, then move nginx over
#   deploy.sh --api-only IMAGE    the same without the worker (before the switch, while Celery still runs)
#   deploy.sh --rollback          deploy the image that served before this one
#   deploy.sh --status            what is serving
#
# Nothing moves until the new API and worker answer /readyz. If either does not, the old ones keep running
# and the script exits non-zero. It never touches the database: run the db-scripts alters first.
set -euo pipefail
cd "$(dirname "$0")"

BLUE_PORT="${BLUE_PORT:-8201}" GREEN_PORT="${GREEN_PORT:-8202}" WORKER_PORT="${WORKER_PORT:-9201}"
export BLUE_PORT GREEN_PORT WORKER_PORT
UPSTREAM="${UPSTREAM:-/etc/nginx/mulearn/upstream.conf}"   # included by nginx/mulearn-api.conf
READY_SECS="${READY_SECS:-90}"
DRAIN_SECS="${DRAIN_SECS:-35}"                             # longer than one request may take (30 s)
NGINX="${NGINX:-nginx}"
state=./state

say() { echo "[deploy] $*"; }
die() { echo "[deploy] FAILED: $*" >&2; exit 1; }
saved() { cat "$state/$1" 2>/dev/null || true; }
port_of() { if [[ $1 == blue ]]; then echo "$BLUE_PORT"; else echo "$GREEN_PORT"; fi; }
compose() { local image=$1; shift; IMAGE="$image" docker compose "$@"; }

ready() { # port
  local end=$((SECONDS + READY_SECS))
  while ((SECONDS < end)); do
    curl -fsS -m 3 -o /dev/null "http://127.0.0.1:$1/readyz" 2>/dev/null && return 0
    sleep 1
  done
  return 1
}

point_nginx() { # slot
  local new="$UPSTREAM.new" old="$UPSTREAM.old"
  mkdir -p "$(dirname "$UPSTREAM")"
  if [[ -f $UPSTREAM ]]; then cp "$UPSTREAM" "$old"; fi
  printf 'upstream mulearn_api { server 127.0.0.1:%s; keepalive 64; }\n' "$(port_of "$1")" >"$new"
  mv "$new" "$UPSTREAM"
  if "$NGINX" -t && "$NGINX" -s reload; then return 0; fi
  if [[ -f $old ]]; then mv "$old" "$UPSTREAM"; fi
  return 1
}

restore_worker() {
  if [[ -n $current && $(saved worker) == on ]]; then
    say "starting the previous worker again"
    compose "$current" up -d --no-deps worker
  else
    compose "$image" stop worker
  fi
}

with_worker=1 image=""
case "${1:-}" in
  --status)
    echo "slot: $(saved slot)  image: $(saved image)  previous: $(saved previous)  worker: $(saved worker)"
    exit 0 ;;
  --rollback)
    image="$(saved previous)"
    [[ -n $image ]] || die "no previous image is recorded"
    [[ $(saved worker) == on ]] || with_worker=0 ;;
  --api-only) with_worker=0 image="${2:-}" ;;
  -*) die "unknown option $1" ;;
  *) image="${1:-}" ;;
esac
[[ -n $image ]] || die "usage: deploy.sh [--api-only] IMAGE | --rollback | --status"
[[ -f mulearn.env ]] || die "mulearn.env is missing (see mulearn.env.example)"

mkdir -p "$state"
exec 9>"$state/lock"
flock -n 9 || die "another deploy is running"

current="$(saved image)" slot="$(saved slot)"
if [[ $slot == blue ]]; then next=green; else next=blue; fi

docker image inspect "$image" >/dev/null 2>&1 || docker pull "$image" || die "cannot pull $image"

say "starting $image in the $next slot"
compose "$image" up -d --no-deps --force-recreate "api-$next"
if ! ready "$(port_of "$next")"; then
  compose "$image" logs --tail 40 "api-$next" >&2 || true
  compose "$image" stop "api-$next"
  die "the new API did not become ready; the old one still serves"
fi

# The worker goes first: it must know every job the new API may queue.
if ((with_worker)); then
  say "replacing the worker"
  compose "$image" up -d --no-deps --force-recreate worker
  if ! ready "$WORKER_PORT"; then
    compose "$image" logs --tail 40 worker >&2 || true
    restore_worker
    compose "$image" stop "api-$next"
    die "the new worker did not become ready; the old version still serves"
  fi
fi

if ! point_nginx "$next"; then
  if ((with_worker)); then restore_worker; fi
  compose "$image" stop "api-$next"
  die "nginx refused the change; the old version still serves"
fi
echo "$next" >"$state/slot"
if [[ $image != "$current" ]]; then echo "$current" >"$state/previous"; fi
echo "$image" >"$state/image"
if ((with_worker)); then echo on >"$state/worker"; fi
say "$next serves $image"

if [[ -n $slot ]]; then
  say "letting the $slot slot finish its requests"
  sleep "$DRAIN_SECS"
  compose "$image" stop "api-$slot"
fi
say "done"
