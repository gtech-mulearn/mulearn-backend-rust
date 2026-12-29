#!/usr/bin/env bash
# Runs mulearn-api (the Rust backend) against a local benchmark database, beside the Django
# baseline started by tools/run_django.sh.
#
#   scripts/serve_rust.sh [profile] [port]     profile: release (default) | dist | pgo
#
#   release  target/release/mulearn-api                  (the safe_rust and soa_simd stages)
#   dist     target/dist/mulearn-api                     (fat LTO, 1 codegen unit, panic=abort)
#   pgo      $MULEARN_RS_BIN, a binary built elsewhere   (the PGO stages)
#
# Configuration: $MULEARN_RS_ENV_FILE (default: ../mulearnbackend/.env) is the base (secrets stay there, never echoed);
# the variables below override it, because dotenvy never replaces a variable that is already set.
# BENCH_DB selects the database (mu_bench or mu_parity); BENCH_REDIS_PORT the bench Redis.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
ws="$(cd "$here/.." && pwd)"
root="$(cd "$ws/.." && pwd)"
profile="${1:-release}"
port="${2:-8200}"
target="${CARGO_TARGET_DIR:-$ws/target}"

case "$profile" in
  release|dist) bin="$target/$profile/mulearn-api" ;;
  pgo) bin="${MULEARN_RS_BIN:?set MULEARN_RS_BIN to the PGO binary}" ;;
  *) echo "profile must be release, dist or pgo" >&2; exit 2 ;;
esac
[[ -x "$bin" ]] || { echo "no binary at $bin: build it first" >&2; exit 2; }
if [[ "$profile" != pgo ]] && stale="$(find "$ws/crates" "$ws/Cargo.toml" "$ws/Cargo.lock" -newer "$bin" -name '*.rs' -o -newer "$bin" -name 'Cargo.*' | head -1)" && [[ -n "$stale" ]]; then
    echo "$bin is older than $stale: rebuild it (cargo build --profile $profile)" >&2; exit 2
fi

export MULEARN_RS_ENV_FILE="${MULEARN_RS_ENV_FILE:-$root/mulearnbackend/.env}"
export DATABASE_NAME="${BENCH_DB:-mu_bench}"
export REDIS_HOST=127.0.0.1
export REDIS_PORT="${BENCH_REDIS_PORT:-6390}"
export MULEARN_RS_BIND="127.0.0.1:$port"
export MULEARN_RS_MEDIA_ROOT="$root/mulearnbackend/media"
# The five MEDIA_* settings are all or none (platform::config_media), and .env may hold real ones: set all five to
# stand-ins (as tools/run_django.sh) so no run reaches a real media worker. The worker URL is a dead local port
# (Rust takes https or a 127.0.0.1 URL); a media parity run passes its own test key and the fake on 8199. Rust checks
# the grant key at start, so without one this run gets a throwaway P-256 key that lives only in its environment.
if [[ -z "${MEDIA_GRANT_PRIVATE_KEY:-}" ]]; then
    MEDIA_GRANT_PRIVATE_KEY="$(openssl genpkey -algorithm EC -pkeyopt ec_paramgen_curve:P-256 2>/dev/null)"
    [[ $MEDIA_GRANT_PRIVATE_KEY == *"PRIVATE KEY"* ]] || { echo "serve_rust.sh: openssl made no P-256 key" >&2; exit 1; }
fi
export MEDIA_GRANT_PRIVATE_KEY MEDIA_GRANT_KEY_ID="${MEDIA_GRANT_KEY_ID:-bench}"
export MEDIA_WORKER_URL="${MEDIA_WORKER_URL:-http://127.0.0.1:9}" MEDIA_SERVICE_SECRET="${MEDIA_SERVICE_SECRET:-bench}"
export MEDIA_PUBLIC_BASE_URL="${MEDIA_PUBLIC_BASE_URL:-http://media.invalid}"
export SYSTEM_ADMIN_ID=00000000-0000-4000-8000-000000000001  # as tools/run_django.sh
# No push leaves this machine: empty credentials make push "not configured" (as on Django, see
# tools/run_django.sh), and the FCM origin is the local fake if anything sends anyway.
export FIREBASE_CREDENTIALS="" MULEARN_RS_FCM_BASE_URL=http://127.0.0.1:8199/fcm
# connect-discord: a stand-in app, exchanged at the parity fake; never the real Discord.
export DISCORD_CLIENT_ID=parity-discord-client DISCORD_CLIENT_SECRET=parity-discord-secret
export MULEARN_RS_DISCORD_API="http://127.0.0.1:8199/discord"
export MULEARN_RS_LOG_FORMAT="${MULEARN_RS_LOG_FORMAT:-json}"
export RUST_LOG="${RUST_LOG:-warn}"

exec "$bin"
