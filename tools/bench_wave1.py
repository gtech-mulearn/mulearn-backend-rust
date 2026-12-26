#!/usr/bin/env python3
"""Wave 1 (public reads) workload benchmark: fixed request counts per scenario, like the wave 0
workload in tools/bench.py.

    scripts/bench_wave1.sh [BINARY] -- [this file's arguments]

That script copies mu_bench into mu_parity_w1, empties the bench Redis cache, starts Django on 8101
(gunicorn, 12 workers x 4 threads) and, when a BINARY is given, mulearn-api on 8201, and runs this
file. Without --rust only Django is measured: that is the wave's legacy_baseline.

Two scenario files:
  bench/scenarios/wave1_get.json     20 GETs that work on mu_bench as it is (the default);
  bench/scenarios/wave1_seeded.json  events, jobs, career lab, colleges, partners, the TOP100 board,
                                     the event calendars and the dashboard calendar: they need the
                                     wave 1 layer (BENCH_W1_LAYER=1 scripts/bench_wave1.sh ...).

For each scenario and each server: every distinct URL once as a warm-up, then oha with the
scenario's request count at the file's concurrency. A scenario with "auth" sends a token for the
user its value names in "ids"; one with "headers" sends those too. It records throughput, latency
percentiles, the HTTP status mix, CPU time per request (utime + stime of every server process, from
/proc) and the peak RSS over the whole run. The total wall time is the sum of the oha runs, so it is
comparable between servers and between runs. scripts/pgo_build.sh reuses this file, Rust only and at
half scale, as training load.

    tools/bench_wave1.py --db mu_parity_w1 --out bench/results/wave1_baseline.json
"""

from __future__ import annotations

import argparse
import json
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from bench import RssSampler, fetch, mint, oha  # noqa: E402
from bench_ops import cpu_seconds  # noqa: E402
from paritylib.core import sql  # noqa: E402


def load(path: Path, db: str) -> tuple[dict, list[dict]]:
    """The scenario file with its ids filled in and its tokens minted; stops if an id is not in `db`."""
    spec = json.loads(path.read_text())
    ids = {}
    for key, (table, value) in spec["ids"].items():
        if sql(db, f"SELECT COUNT(*) FROM {table} WHERE id = %s", value)[0][0] != "1":
            raise SystemExit(f"{key}: {table} {value} is not in {db}")
        ids[key] = value
    tokens = {}
    for key in {sc["auth"] for sc in spec["scenarios"] if sc.get("auth")}:
        muid = sql(db, "SELECT muid FROM user WHERE id = %s", ids[key])[0][0]
        tokens[key] = {"Authorization": f"Bearer {mint(ids[key], muid)}"}
    scenarios = [{**sc, "path": sc["path"].format(**ids),
                  "headers": {**sc.get("headers", {}), **tokens.get(sc.get("auth"), {})}}
                 for sc in spec["scenarios"]]
    return spec, scenarios


def run_server(base: str, pattern: str, scenarios: list[dict], conc: int, scale: float = 1.0) -> dict:
    sampler = RssSampler(pattern)
    idle = sampler.sample()
    sampler.start()
    rows, total = {}, 0.0
    for sc in scenarios:
        url, n = f"{base}/{sc['path']}", max(1, int(sc["n"] * scale))
        fetch(url, sc["headers"])
        cpu0 = cpu_seconds(pattern)
        res = oha([url], n, conc, [f"{k}: {v}" for k, v in sc["headers"].items()])
        cpu = cpu_seconds(pattern) - cpu0
        res.update(n=n, group=sc["group"], cpu_s=round(cpu, 3), cpu_ms_per_req=round(cpu * 1000 / n, 4))
        rows[sc["name"]] = res
        total += res["wall_s"]
        print(f"  {sc['name']:<30} n={n:<5} {res['rps']:>9} rps  p50 {res['p50_ms']:>9} ms  "
              f"p99 {res['p99_ms']:>9} ms  2xx {res['ok_2xx']:<6} {res['status']}", flush=True)
    peak = sampler.stop()
    return {"idle_rss_mb": round(idle, 1), "peak_rss_mb": round(peak, 1), "total_wall_s": round(total, 3),
            "scenarios": rows}


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--db", default="mu_parity_w1")
    ap.add_argument("--scenarios", default=str(HERE.parent / "bench/scenarios/wave1_get.json"))
    ap.add_argument("--django", default="http://127.0.0.1:8101")
    ap.add_argument("--django-pgrep", default="gunicorn.*127.0.0.1:8101")
    ap.add_argument("--rust", help="base URL of mulearn-api; omit for the Django baseline")
    ap.add_argument("--rust-pgrep")
    ap.add_argument("--no-django", action="store_true", help="measure Rust only (PGO training)")
    ap.add_argument("--scale", type=float, default=1.0, help="multiply every request count")
    ap.add_argument("--only", help="comma-separated scenario names")
    ap.add_argument("--label", default="")
    ap.add_argument("--out", required=True)
    args = ap.parse_args()

    spec, scenarios = load(Path(args.scenarios), args.db)
    if args.only:
        scenarios = [sc for sc in scenarios if sc["name"] in args.only.split(",")]
    servers = {} if args.no_django else {"django": (args.django, args.django_pgrep)}
    if args.rust:
        if not args.rust_pgrep:
            raise SystemExit("--rust needs --rust-pgrep")
        servers["rust"] = (args.rust, args.rust_pgrep)
    report = {"label": args.label, "db": args.db, "concurrency": spec["concurrency"],
              "scenario_file": Path(args.scenarios).name, "at": time.strftime("%Y-%m-%dT%H:%M:%S%z")}
    for name, (base, pattern) in servers.items():
        print(name, flush=True)
        report[name] = run_server(base, pattern, scenarios, spec["concurrency"], args.scale)
        r = report[name]
        print(f"  total wall {r['total_wall_s']} s, idle RSS {r['idle_rss_mb']} MiB, peak RSS {r['peak_rss_mb']} MiB")
    Path(args.out).write_text(json.dumps(report, indent=1, ensure_ascii=False))
    print(f"-> {args.out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
