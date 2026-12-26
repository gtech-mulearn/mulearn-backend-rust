#!/usr/bin/env bash
# Benchmarks one mulearn-api binary on mu_bench: starts it on 127.0.0.1:8200, runs the fixed warm
# workload (tools/bench.py warm, c=16, bench/results/bench_fixtures.json) RUNS times, keeps every
# report, prints the median total wall time, and stops the server it started.
#
#   scripts/bench_stage.sh BINARY LABEL OUT_PREFIX [RUNS]
#
# Outbound URLs point at localhost (AUTH_DOMAIN, no Discord webhook), so a benchmark can never reach
# a real service. Never compile while this runs: the build would compete for the same cores.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
ws="$(cd "$here/.." && pwd)"
bin="${1:?binary}" label="${2:?label}" out="${3:?out prefix}" runs="${4:-3}"
[[ -x "$bin" ]] || { echo "no binary at $bin" >&2; exit 2; }
if ss -ltn | grep -q ":8200 "; then echo "port 8200 is busy" >&2; exit 2; fi

AUTH_DOMAIN=http://127.0.0.1:8199 DISCORD_WEBHOOK_LINK= MULEARN_RS_BIN="$bin" BENCH_DB=mu_bench \
    "$here/serve_rust.sh" pgo 8200 >"$out.server.log" 2>&1 &
pid=$!
trap 'kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true' EXIT
for _ in $(seq 1 120); do
    [[ $(curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1:8200/api/v1/leaderboard/students/ || true) == 200 ]] && break
    sleep 1
done

walls=()
for i in $(seq 1 "$runs"); do
    python3 "$ws/tools/bench.py" warm --base http://127.0.0.1:8200/api/v1 \
        --fixtures "$ws/bench/results/bench_fixtures.json" --label "$label" \
        --pgrep "^${bin}\$" --out "$out.run$i.json" >/dev/null
    walls+=("$(python3 -c "import json,sys; print(json.load(open(sys.argv[1]))['total_wall_s'])" "$out.run$i.json")")
done
python3 - "$out" "$runs" <<'EOF'
import json, statistics, sys
out, runs = sys.argv[1], int(sys.argv[2])
reports = [json.load(open(f"{out}.run{i}.json")) for i in range(1, runs + 1)]
walls = [r["total_wall_s"] for r in reports]
med = statistics.median(walls)
best = reports[walls.index(med)] if med in walls else reports[0]
print(json.dumps({"label": best["label"], "walls_s": walls, "median_wall_s": med,
                  "peak_rss_mb": max(r["peak_rss_mb"] for r in reports), "median_run": walls.index(med) + 1}))
EOF
