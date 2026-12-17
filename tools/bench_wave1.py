#!/usr/bin/env python3
"""Wave 1 (public reads) workload benchmark: fixed request counts per scenario, like the wave 0
workload in tools/bench.py.

    scripts/bench_wave1.sh [BINARY]

That script copies mu_bench into mu_parity_w1, empties the bench Redis cache, starts Django on 8101
(gunicorn, 12 workers x 4 threads) and, when a BINARY is given, mulearn-api on 8201, and runs this
file. Without --rust only Django is measured: that is the wave's legacy_baseline.

For each scenario in bench/scenarios/wave1_get.json and each server: every distinct URL once as a
warm-up, then oha with the scenario's request count at the file's concurrency. It records
throughput, latency percentiles, the HTTP status mix, CPU time per request (utime + stime of every
server process, from /proc) and the peak RSS over the whole run. The total wall time is the sum of
the oha runs, so it is comparable between servers and between runs.

    tools/bench_wave1.py --db mu_parity_w1 --out bench/results/wave1_baseline.json
"""

from __future__ import annotations

import argparse
import json
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from bench import RssSampler, fetch, oha  # noqa: E402
from bench_ops import cpu_seconds  # noqa: E402
from parity import sql  # noqa: E402


def load(path: Path, db: str) -> tuple[dict, list[dict]]:
    """The scenario file with its ids filled in; stops if an id is not in `db`."""
    spec = json.loads(path.read_text())
    ids = {}
    for key, (table, value) in spec["ids"].items():
        if sql(db, f"SELECT COUNT(*) FROM {table} WHERE id = '{value}'")[0][0] != "1":
            raise SystemExit(f"{key}: {table} {value} is not in {db}")
        ids[key] = value
    scenarios = [{**sc, "path": sc["path"].format(**ids)} for sc in spec["scenarios"]]
    return spec, scenarios


def run_server(base: str, pattern: str, scenarios: list[dict], conc: int) -> dict:
    sampler = RssSampler(pattern)
    idle = sampler.sample()
    sampler.start()
    rows, total = {}, 0.0
    for sc in scenarios:
        url = f"{base}/{sc['path']}"
        fetch(url, {})
        cpu0 = cpu_seconds(pattern)
        res = oha([url], sc["n"], conc, [])
        cpu = cpu_seconds(pattern) - cpu0
        res.update(n=sc["n"], group=sc["group"], cpu_s=round(cpu, 3),
                   cpu_ms_per_req=round(cpu * 1000 / sc["n"], 4))
        rows[sc["name"]] = res
        total += res["wall_s"]
        print(f"  {sc['name']:<30} n={sc['n']:<5} {res['rps']:>9} rps  p50 {res['p50_ms']:>9} ms  "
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
    ap.add_argument("--only", help="comma-separated scenario names")
    ap.add_argument("--label", default="")
    ap.add_argument("--out", required=True)
    args = ap.parse_args()

    spec, scenarios = load(Path(args.scenarios), args.db)
    if args.only:
        scenarios = [sc for sc in scenarios if sc["name"] in args.only.split(",")]
    servers = {"django": (args.django, args.django_pgrep)}
    if args.rust:
        if not args.rust_pgrep:
            raise SystemExit("--rust needs --rust-pgrep")
        servers["rust"] = (args.rust, args.rust_pgrep)
    report = {"label": args.label, "db": args.db, "concurrency": spec["concurrency"],
              "scenario_file": Path(args.scenarios).name, "at": time.strftime("%Y-%m-%dT%H:%M:%S%z")}
    for name, (base, pattern) in servers.items():
        print(name, flush=True)
        report[name] = run_server(base, pattern, scenarios, spec["concurrency"])
        r = report[name]
        print(f"  total wall {r['total_wall_s']} s, idle RSS {r['idle_rss_mb']} MiB, peak RSS {r['peak_rss_mb']} MiB")
    Path(args.out).write_text(json.dumps(report, indent=1, ensure_ascii=False))
    print(f"-> {args.out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
