"""Rust-only load test: every read operation the parity harness knows, then a concurrency ramp, a soak and a spike.

    scripts/loadtest.sh BINARY [loadtest.py args...]

That script copies the e2e database (scripts/local_db.sh e2e: the dev clone's rows with the seeded world merged
on top) into mu_parity_load, starts mulearn-api on it and runs this file. Nothing here compares with Django: it
measures the Rust server alone, on real dev-shaped data.

1. Operations. The read requests of every parity wave (seed 1's fixtures, on the load copy), one per request
   name. Each runs for a fixed time at a fixed concurrency after one warm-up call, with oha. Recorded: throughput,
   latency percentiles, the HTTP status mix, the server's CPU time per request (utime + stime from /proc) and RSS.
2. Ramp. A mix of the fast, successful reads that share one caller, at rising concurrency.
3. Soak. The same mix at one concurrency for several minutes in windows: throughput, p99, RSS and MySQL's
   Threads_connected per window, so a leak or a pool that grows shows up.
4. Spike. A calm phase, a burst far above the pool size, then calm again: errors and how fast p99 recovers.

    tools/loadtest.py --db mu_parity_load --rust http://127.0.0.1:8202 --out bench/results/load.json
"""

from __future__ import annotations

import argparse
import collections
import datetime as dt
import json
import os
import platform
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from bench import OHA  # noqa: E402
from paritylib.core import ORIGIN, Upstream, call, sql  # noqa: E402

CLK_TCK = os.sysconf("SC_CLK_TCK")
SAFE = "/?&=%:@+,;~*'()!$[]#"


def read_ops(reqs: list[dict]) -> list[dict]:
    """The requests a load run can repeat: GETs without a body, a hook or a body view, one per name (the first).

    >>> read_ops([{"name": "a", "method": "GET", "path": "/x"}, {"name": "a", "method": "GET", "path": "/y"},
    ...           {"name": "b", "method": "POST", "path": "/z", "body": {}}, {"name": "c", "method": "GET",
    ...           "path": "/w", "before": print}])
    [{'name': 'a', 'method': 'GET', 'path': '/x'}]
    """
    seen, out = set(), []
    for r in reqs:
        if r["method"] != "GET" or "body" in r or r.get("before") or r.get("view") or r["name"] in seen:
            continue
        seen.add(r["name"])
        out.append(r)
    return out


def headers_of(req: dict) -> list[str]:
    """oha -H values for a request: Origin as a browser sends it, the caller's token, and the request's own headers.

    >>> headers_of({"token": "t", "headers": {"X-Key": "k"}})
    ['Origin: https://app.mulearn.org', 'Authorization: Bearer t', 'X-Key: k']
    """
    out = [f"Origin: {ORIGIN}"]
    if req.get("token"):
        out.append(f"Authorization: Bearer {req['token']}")
    out += [f"{k}: {v}" for k, v in (req.get("headers") or {}).items()]
    return out


def url_of(base: str, req: dict) -> str:
    """The full URL, with non-ASCII seed text percent-encoded as parity sends it.

    >>> url_of("http://h", {"path": "/api/v1/x/?q=Ré"})
    'http://h/api/v1/x/?q=R%C3%A9'
    """
    return base + urllib.parse.quote(req["path"], safe=SAFE)


def cpu_seconds(pids: list[str]) -> float:
    """utime + stime of the given processes, in seconds (fields 14 and 15 of /proc/<pid>/stat)."""
    total = 0
    for pid in pids:
        try:
            fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
            total += int(fields[11]) + int(fields[12])
        except (FileNotFoundError, ProcessLookupError, IndexError):
            continue
    return total / CLK_TCK


def summary(data: dict) -> dict:
    """The fields kept from oha's JSON output; ok_2xx is the share of answers with a 2xx status.

    >>> s = summary({"summary": {"requestsPerSec": 10.0, "successRate": 1.0, "average": 0.002},
    ...              "latencyPercentiles": {"p50": 0.001, "p95": 0.003, "p99": 0.004},
    ...              "statusCodeDistribution": {"200": 9, "403": 1}, "errorDistribution": {}})
    >>> (s["rps"], s["p50_ms"], s["p99_ms"], s["ok_2xx"], s["requests"])
    (10.0, 1.0, 4.0, 0.9, 10)
    """
    s, pct = data["summary"], data.get("latencyPercentiles") or {}
    codes = data.get("statusCodeDistribution") or {}
    answered = sum(codes.values())
    return {
        "rps": round(s.get("requestsPerSec") or 0, 1),
        "mean_ms": round((s.get("average") or 0) * 1000, 2),
        "p50_ms": round((pct.get("p50") or 0) * 1000, 2),
        "p95_ms": round((pct.get("p95") or 0) * 1000, 2),
        "p99_ms": round((pct.get("p99") or 0) * 1000, 2),
        "max_ms": round((s.get("slowest") or 0) * 1000, 2),
        "status": codes,
        "errors": data.get("errorDistribution") or {},
        "requests": answered,
        "ok_2xx": round(sum(v for k, v in codes.items() if str(k).startswith("2")) / max(1, answered), 4),
    }


def rss_mib(pids: list[str]) -> float:
    """The summed VmRSS of the given processes, in MiB; a pid that is gone counts 0."""
    total = 0
    for pid in pids:
        try:
            total += next(int(ln.split()[1]) for ln in Path(f"/proc/{pid}/status").read_text().splitlines()
                          if ln.startswith("VmRSS:"))
        except (FileNotFoundError, ProcessLookupError, StopIteration):
            continue
    return total / 1024


class Server:
    """The Rust process under test, found once by a pgrep -f pattern: its CPU time and RSS.

    The pids are fixed at the start, and pgrep processes are left out: another pgrep running at the same time
    carries the pattern in its own command line, and counting it made CPU deltas jump.
    """

    def __init__(self, pids: list[str]):
        self.pids = pids

    @classmethod
    def find(cls, pattern: str) -> Server:
        found = subprocess.run(["pgrep", "-f", pattern], capture_output=True, text=True).stdout.split()
        return cls([p for p in found if Path(f"/proc/{p}/comm").exists()
                    and Path(f"/proc/{p}/comm").read_text().strip() != "pgrep"])

    def cpu(self) -> float:
        return cpu_seconds(self.pids)

    def rss(self) -> float:
        return rss_mib(self.pids)


class PeakRss(threading.Thread):
    """The highest RSS of the server seen while a phase runs, sampled every 0.2 s."""

    def __init__(self, server: Server):
        super().__init__(daemon=True)
        self.server, self.peak, self._stop = server, 0.0, threading.Event()

    def run(self) -> None:
        while not self._stop.is_set():
            self.peak = max(self.peak, self.server.rss())
            self._stop.wait(0.2)

    def stop(self) -> float:
        self._stop.set()
        self.join(timeout=2)
        return max(self.peak, self.server.rss())


def threads_connected(db: str) -> int:
    """MySQL's open connections, all clients (the server under test, this tool's queries, anything else)."""
    return int(sql(db, "SHOW GLOBAL STATUS LIKE 'Threads_connected'")[0][1])


def oha(urls: list[str], headers: list[str], conc: int, seconds: float) -> dict:
    """oha for a fixed time at a fixed concurrency over the URLs (picked at random when there are several)."""
    with tempfile.NamedTemporaryFile("w", suffix=".urls", delete=False) as fh:
        fh.write("\n".join(urls) + "\n")
        url_file = fh.name
    cmd = [OHA, "--no-tui", "--output-format", "json", "-z", f"{seconds}s", "-c", str(conc),
           "--urls-from-file", url_file]
    for h in headers:
        cmd += ["-H", h]
    try:
        out = subprocess.run(cmd, check=True, capture_output=True, text=True).stdout
    finally:
        os.unlink(url_file)
    return summary(json.loads(out))


def measured(server: Server, urls: list[str], headers: list[str], conc: int, seconds: float) -> dict:
    """One oha phase with the server's CPU per request and its peak RSS during the phase."""
    rss = PeakRss(server)
    rss.start()
    before = server.cpu()
    res = oha(urls, headers, conc, seconds)
    res["cpu_ms_per_req"] = round((server.cpu() - before) * 1000 / max(1, res["requests"]), 3)
    res["peak_rss_mib"] = round(rss.stop(), 1)
    res["concurrency"], res["seconds"] = conc, seconds
    return res


def operations(args, server: Server, ops: list[dict]) -> list[dict]:
    out = []
    for i, req in enumerate(ops, 1):
        warm = call(args.rust, req)
        res = measured(server, [url_of(args.rust, req)], headers_of(req), args.op_conc, args.op_seconds)
        res.update(name=req["name"], path=req["path"].split("?")[0], warm_status=warm["status"],
                   caller=bool(req.get("token")))
        out.append(res)
        print(f"[{i}/{len(ops)}] {req['name']}: {res['rps']} rps p50 {res['p50_ms']} p99 {res['p99_ms']} ms"
              f" 2xx {res['ok_2xx']}", flush=True)
    return out


def mix_of(ops: list[dict], results: list[dict], max_mean_ms: float) -> tuple[list[str], list[str]]:
    """The URLs of the ramp and soak mix: fast, all-2xx reads of the most common caller, and the public reads.

    One caller because oha sends one set of headers; public routes ignore the token.

    >>> ops = [{"name": "a", "path": "/a", "token": "t1"}, {"name": "b", "path": "/b", "token": "t1"},
    ...        {"name": "c", "path": "/c"}, {"name": "d", "path": "/d", "token": "t2"}]
    >>> res = [{"name": n, "ok_2xx": 1.0, "mean_ms": 1} for n in "abcd"]
    >>> mix_of(ops, res, 50)
    (['/a', '/b', '/c'], ['Origin: https://app.mulearn.org', 'Authorization: Bearer t1'])
    """
    by_name = {r["name"]: r for r in results}
    good = [o for o in ops if by_name.get(o["name"], {}).get("ok_2xx") == 1.0
            and by_name[o["name"]]["mean_ms"] <= max_mean_ms]
    tokens = collections.Counter(o["token"] for o in good if o.get("token"))
    token = tokens.most_common(1)[0][0] if tokens else None
    chosen = [o for o in good if o.get("token") in (token, None)]
    return [o["path"] for o in chosen], headers_of({"token": token})


class Sampler(threading.Thread):
    """Samples RSS and Threads_connected every few seconds while a phase runs."""

    def __init__(self, server: Server, db: str, every: float = 5.0):
        super().__init__(daemon=True)
        self.server, self.db, self.every, self.rows, self._stop = server, db, every, [], threading.Event()

    def run(self) -> None:
        start = time.monotonic()
        while not self._stop.is_set():
            self.rows.append({"t_s": round(time.monotonic() - start, 1), "rss_mib": round(self.server.rss(), 1),
                              "mysql_threads": threads_connected(self.db)})
            self._stop.wait(self.every)

    def stop(self) -> list[dict]:
        self._stop.set()
        self.join(timeout=10)
        return self.rows


def phases(args, server: Server, urls: list[str], headers: list[str]) -> dict:
    full = [args.rust + urllib.parse.quote(u, safe=SAFE) for u in urls]
    sampler = Sampler(server, args.db)
    sampler.start()
    ramp = []
    for conc in args.ramp:
        ramp.append(measured(server, full, headers, conc, args.ramp_seconds))
        print(f"ramp c={conc}: {ramp[-1]['rps']} rps p99 {ramp[-1]['p99_ms']} ms 2xx {ramp[-1]['ok_2xx']}", flush=True)
    soak = []
    for _ in range(args.soak_windows):
        soak.append(measured(server, full, headers, args.soak_conc, args.soak_window_seconds))
        print(f"soak window {len(soak)}: {soak[-1]['rps']} rps p99 {soak[-1]['p99_ms']} ms"
              f" rss {soak[-1]['peak_rss_mib']}", flush=True)
    spike = [measured(server, full, headers, c, s) for c, s in ((8, 10), (args.spike_conc, 10), (8, 10))]
    print(f"spike: {[(p['concurrency'], p['p99_ms'], p['ok_2xx']) for p in spike]}", flush=True)
    return {"ramp": ramp, "soak": soak, "spike": spike, "samples": sampler.stop(), "mix_size": len(urls)}


def machine(args) -> dict:
    cpu = next((ln.split(":", 1)[1].strip() for ln in Path("/proc/cpuinfo").read_text().splitlines()
                if ln.startswith("model name")), "?")
    mem = next(int(ln.split()[1]) for ln in Path("/proc/meminfo").read_text().splitlines() if ln.startswith("MemTotal"))
    return {"cpu": cpu, "logical_cpus": os.cpu_count(), "mem_gib": round(mem / 1024 / 1024, 1),
            "kernel": platform.release(), "mysql": sql(args.db, "SELECT VERSION()")[0][0],
            "binary": args.binary, "db": args.db, "db_pool": os.environ.get("MULEARN_RS_DB_MAX_CONNECTIONS", "32"),
            "oha": subprocess.run([OHA, "--version"], capture_output=True, text=True).stdout.strip()}


def main() -> int:
    from parity import WAVES

    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--db", default="mu_parity_load")
    ap.add_argument("--rust", default="http://127.0.0.1:8202")
    ap.add_argument("--rust-pgrep", required=True, help="pgrep -f pattern of the server process")
    ap.add_argument("--binary", default="?")
    ap.add_argument("--waves", type=int, nargs="+", default=sorted(WAVES))
    ap.add_argument("--op-conc", type=int, default=16)
    ap.add_argument("--op-seconds", type=float, default=2.0)
    ap.add_argument("--ramp", type=int, nargs="+", default=[1, 8, 32, 64, 128, 256, 512])
    ap.add_argument("--ramp-seconds", type=float, default=15.0)
    ap.add_argument("--soak-conc", type=int, default=64)
    ap.add_argument("--soak-windows", type=int, default=10)
    ap.add_argument("--soak-window-seconds", type=float, default=30.0)
    ap.add_argument("--spike-conc", type=int, default=1024)
    ap.add_argument("--mix-max-mean-ms", type=float, default=50.0)
    ap.add_argument("--out", default=str(HERE.parent / "bench" / "results" / "load.json"))
    args = ap.parse_args()

    server = Server.find(args.rust_pgrep)
    if not server.pids:
        raise SystemExit(f"no process matches {args.rust_pgrep!r}")
    # The fake authserver, webhook and partner APIs on 127.0.0.1:8199, as in parity: a read that reaches out lands here.
    upstream = Upstream()
    threading.Thread(target=upstream.serve_forever, daemon=True).start()
    started = dt.datetime.now(dt.timezone.utc).isoformat(timespec="seconds")
    idle = round(server.rss(), 1)
    ops = []
    for w in args.waves:
        ops += read_ops(WAVES[w].read_requests(WAVES[w].fixtures(args.db, 1), 1))
    print(f"{len(ops)} read operations", flush=True)
    results = operations(args, server, ops)
    urls, headers = mix_of(ops, results, args.mix_max_mean_ms)
    report = {"started": started, "machine": machine(args), "operations": results,
              "idle_rss_mib": idle,
              "rss_after_operations_mib": round(server.rss(), 1), **phases(args, server, urls, headers)}
    upstream.shutdown()
    report["finished"] = dt.datetime.now(dt.timezone.utc).isoformat(timespec="seconds")
    Path(args.out).parent.mkdir(parents=True, exist_ok=True)
    Path(args.out).write_text(json.dumps(report, indent=1))
    print(f"wrote {args.out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
