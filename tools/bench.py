#!/usr/bin/env python3
"""HTTP load benchmark for the migrated slice, run against either backend.

Subcommands
-----------
prepare  Sample users/IGs from a local MySQL clone into a fixtures JSON.
warm     Run every scenario with oha at fixed request counts after one warm-up
         request, sample the server's peak RSS, and write a JSON report.
cold     For each cold scenario run --reset-cmd (e.g. flush Redis or restart
         the Rust server with its cache cleared), then time one request.

Both backends get the same fixtures, scenarios, request counts and
concurrency, so the reports are directly comparable. Only stdlib + oha.

    tools/bench.py prepare --db mu_bench --out $S/bench_fixtures.json
    tools/bench.py warm --base http://127.0.0.1:8100/api/v1 \
        --fixtures $S/bench_fixtures.json --pgrep 'gunicorn.*8100' \
        --label legacy_baseline --out $S/bench_django.json
"""
from __future__ import annotations

import argparse
import json
import os
import random
import subprocess
import sys
import tempfile
import threading
from concurrent.futures import ThreadPoolExecutor
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
WORKSPACE = HERE.parent.parent
DEVCLONE = WORKSPACE / "_worktrees/.tools/devclone.sh"
OHA = os.environ.get("OHA", str(Path.home() / ".cargo/bin/oha"))


def sql(db: str, query: str) -> list[list[str]]:
    """Run a read-only query on the local clone and return rows of strings."""
    out = subprocess.run(
        ["bash", str(DEVCLONE), "sql", db, "--default-character-set=utf8mb4", "-N", "-e", query],
        check=True, capture_output=True, text=True,
    ).stdout
    return [line.split("\t") for line in out.splitlines() if line]


def prepare(args: argparse.Namespace) -> None:
    rnd = random.Random(args.seed)
    public = sql(args.db, """
        SELECT u.muid FROM user u JOIN user_settings s ON s.user_id = u.id
        WHERE u.suspended_at IS NULL AND u.suspended_by IS NULL AND s.is_public = 1
        ORDER BY u.id""")
    muids = [r[0] for r in public]
    rnd.shuffle(muids)
    actors = sql(args.db, """
        SELECT u.id, u.muid FROM user u
        JOIN user_settings s ON s.user_id = u.id JOIN wallet w ON w.user_id = u.id
        JOIN user_role_link rl ON rl.user_id = u.id JOIN role r ON r.id = rl.role_id
        WHERE r.title = 'Student' AND u.suspended_at IS NULL AND u.suspended_by IS NULL
        ORDER BY u.id LIMIT 2000""")
    rnd.shuffle(actors)
    loguser = sql(args.db, """
        SELECT u.muid FROM karma_activity_log k JOIN user u ON u.id = k.user_id
        JOIN user_settings s ON s.user_id = u.id
        WHERE s.is_public = 1 AND k.appraiser_approved = 1 AND u.suspended_at IS NULL
        GROUP BY u.id ORDER BY COUNT(*) DESC, u.id LIMIT 20""")
    ig = sql(args.db, """
        SELECT entity_id FROM mentorship_session
        WHERE session_type = 'ig_session' AND status = 'completed'
        GROUP BY entity_id ORDER BY COUNT(*) DESC, entity_id LIMIT 1""")
    fixtures = {
        "db": args.db,
        "seed": args.seed,
        "public_muids": muids[:200],
        "actors": [{"id": a[0], "muid": a[1]} for a in actors[:20]],
        "log_muids": [r[0] for r in loguser],
        "ig_id": ig[0][0] if ig else None,
        "search_terms": ["raj", "anu", "das", "thomas", "kumar", "jos", "priya", "nair",
                         "sha", "al", "ann", "joseph", "arjun", "fathima", "kurian", "menon"],
    }
    Path(args.out).write_text(json.dumps(fixtures, ensure_ascii=False, indent=1))
    print(f"wrote {args.out}: {len(fixtures['public_muids'])} public muids, "
          f"{len(fixtures['actors'])} actors, ig={fixtures['ig_id']}")


def mint(user_id: str, muid: str) -> str:
    return subprocess.run(
        [sys.executable, str(HERE / "mint_token.py"), user_id, muid],
        check=True, capture_output=True, text=True,
    ).stdout.strip()


def q(muid: str) -> str:
    return urllib.parse.quote(muid, safe="@")


def scenarios(fx: dict) -> list[dict]:
    """Scenario table: name, relative paths (rotated), auth, request count."""
    pages = range(1, 51)
    terms = fx["search_terms"]
    return [
        {"name": "students_top20", "paths": ["leaderboard/students/"], "n": 4000},
        {"name": "students_paged", "n": 120,
         "paths": [f"leaderboard/students/?pageIndex={p}&perPage=20" for p in pages]},
        {"name": "students_search", "n": 120,
         "paths": [f"leaderboard/students/?search={t}&perPage=20" for t in terms]},
        {"name": "monthly_search", "n": 2000,
         "paths": [f"leaderboard/students-monthly/?search={t}&perPage=20" for t in terms]},
        {"name": "college_paged", "n": 2000,
         "paths": [f"leaderboard/college/?pageIndex={p}&perPage=20" for p in range(1, 21)]},
        {"name": "college_monthly_top", "paths": ["leaderboard/college-monthly/"], "n": 4000},
        {"name": "public_profile", "n": 2000,
         "paths": [f"dashboard/profile/user-profile/{q(m)}/" for m in fx["public_muids"]]},
        {"name": "own_profile", "auth": True, "n": 2000, "paths": ["dashboard/profile/user-profile/"]},
        {"name": "user_levels", "n": 1000,
         "paths": [f"dashboard/profile/get-user-levels/{q(m)}/" for m in fx["public_muids"][:50]]},
        {"name": "user_log", "n": 2000,
         "paths": [f"dashboard/profile/user-log/{q(m)}/" for m in fx["log_muids"]]},
        {"name": "ig_mentor", "n": 2000, "paths": [f"leaderboard/ig-mentor/{fx['ig_id']}/"]},
    ]


COLD = ["students_top20", "students_paged", "monthly_search", "college_monthly_top"]


class RssSampler(threading.Thread):
    """Samples the summed RSS (MiB) of every process matching a pgrep -f pattern."""

    def __init__(self, pattern: str | None):
        super().__init__(daemon=True)
        self.pattern, self.peak, self._stop = pattern, 0.0, threading.Event()

    def sample(self) -> float:
        if not self.pattern:
            return 0.0
        pids = subprocess.run(["pgrep", "-f", self.pattern], capture_output=True,
                              text=True).stdout.split()
        total = 0
        for pid in pids:
            try:
                for line in Path(f"/proc/{pid}/status").read_text().splitlines():
                    if line.startswith("VmRSS:"):
                        total += int(line.split()[1])
            except (FileNotFoundError, ProcessLookupError, PermissionError):
                continue
        return total / 1024

    def run(self) -> None:
        while not self._stop.is_set():
            self.peak = max(self.peak, self.sample())
            time.sleep(0.2)

    def stop(self) -> float:
        self._stop.set()
        self.join(timeout=2)
        return self.peak


def oha(urls: list[str], n: int, c: int, headers: list[str]) -> dict:
    with tempfile.NamedTemporaryFile("w", suffix=".urls", delete=False) as fh:
        fh.write("\n".join(urls) + "\n")
        url_file = fh.name
    cmd = [OHA, "--no-tui", "--output-format", "json", "-n", str(n), "-c", str(c),
           "--urls-from-file", url_file]
    for h in headers:
        cmd += ["-H", h]
    try:
        start = time.perf_counter()
        out = subprocess.run(cmd, check=True, capture_output=True, text=True).stdout
        wall = time.perf_counter() - start
    finally:
        os.unlink(url_file)
    data = json.loads(out)
    s, pct = data["summary"], data.get("latencyPercentiles", {})
    return {
        "wall_s": round(wall, 3),
        "rps": round(s.get("requestsPerSec") or 0, 1),
        "success_rate": s.get("successRate"),
        "mean_ms": round((s.get("average") or 0) * 1000, 2),
        "p50_ms": round((pct.get("p50") or 0) * 1000, 2),
        "p95_ms": round((pct.get("p95") or 0) * 1000, 2),
        "p99_ms": round((pct.get("p99") or 0) * 1000, 2),
        "status": data.get("statusCodeDistribution", {}),
        "errors": data.get("errorDistribution", {}),
        # oha's successRate counts every HTTP answer (a 404 too); this is the 2xx share.
        "ok_2xx": round(sum(v for k, v in data.get("statusCodeDistribution", {}).items()
                            if str(k).startswith("2")) / max(1, sum(data.get("statusCodeDistribution", {}).values())), 4),
    }


def fetch(url: str, headers: dict) -> tuple[int, float]:
    req = urllib.request.Request(url, headers=headers)
    start = time.perf_counter()
    try:
        with urllib.request.urlopen(req, timeout=600) as resp:
            resp.read()
            code = resp.status
    except urllib.error.HTTPError as err:
        code = err.code
    return code, (time.perf_counter() - start) * 1000


def auth_header(fx: dict) -> str:
    actor = fx["actors"][0]
    return f"Bearer {mint(actor['id'], actor['muid'])}"


def warm(args: argparse.Namespace) -> None:
    fx = json.loads(Path(args.fixtures).read_text())
    token = auth_header(fx)
    only = set(args.only.split(",")) if args.only else None
    sampler = RssSampler(args.pgrep)
    idle_rss = sampler.sample()
    sampler.start()
    results, total_wall = {}, 0.0
    for sc in scenarios(fx):
        if only and sc["name"] not in only:
            continue
        urls = [f"{args.base.rstrip('/')}/{p}" for p in sc["paths"]]
        headers = [f"Authorization: {token}"] if sc.get("auth") else []
        prime_headers = {"Authorization": token} if sc.get("auth") else {}
        with ThreadPoolExecutor(8) as pool:  # prime caches for every distinct URL once
            list(pool.map(lambda u: fetch(u, prime_headers), urls))
        n = max(1, int(sc["n"] * args.scale))
        res = oha(urls, n, args.concurrency, headers)
        res["n"] = n
        results[sc["name"]] = res
        total_wall += res["wall_s"]
        print(f"{sc['name']:<20} n={n:<5} {res['rps']:>9} rps  p50 {res['p50_ms']:>9} ms  "
              f"p99 {res['p99_ms']:>9} ms  2xx {res['ok_2xx']}  {res['status']}", flush=True)
    peak = sampler.stop()
    broken = [name for name, r in results.items() if r["ok_2xx"] < 0.5]
    if broken:  # a wrong base URL or a dead route would otherwise "benchmark" error pages
        raise SystemExit(f"refusing to write a report: under 50% 2xx in {broken} (check --base, e.g. .../api/v1)")
    report = {"label": args.label, "base": args.base, "concurrency": args.concurrency,
              "scale": args.scale, "fixtures": args.fixtures, "idle_rss_mb": round(idle_rss, 1),
              "peak_rss_mb": round(peak, 1), "total_wall_s": round(total_wall, 3),
              "scenarios": results, "at": time.strftime("%Y-%m-%dT%H:%M:%S%z")}
    Path(args.out).write_text(json.dumps(report, indent=1))
    print(f"total wall {total_wall:.1f}s, idle RSS {idle_rss:.0f} MiB, peak RSS {peak:.0f} MiB -> {args.out}")


def cold(args: argparse.Namespace) -> None:
    fx = json.loads(Path(args.fixtures).read_text())
    table = {sc["name"]: sc for sc in scenarios(fx)}
    results = {}
    for name in COLD:
        sc = table[name]
        subprocess.run(args.reset_cmd, shell=True, check=True)
        if args.ready_url:
            deadline = time.time() + 60
            while time.time() < deadline:
                try:
                    urllib.request.urlopen(args.ready_url, timeout=2).read()
                    break
                except OSError:
                    time.sleep(0.2)
        url = f"{args.base.rstrip('/')}/{sc['paths'][0]}"
        code, ms = fetch(url, {})
        code2, ms2 = fetch(url, {})
        results[name] = {"status": code, "cold_ms": round(ms, 1), "second_ms": round(ms2, 1)}
        print(f"{name:<20} cold {ms:>10.1f} ms   second {ms2:>9.1f} ms   [{code}/{code2}]", flush=True)
    report = {"label": args.label, "base": args.base, "scenarios": results,
              "at": time.strftime("%Y-%m-%dT%H:%M:%S%z")}
    Path(args.out).write_text(json.dumps(report, indent=1))


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("prepare")
    p.add_argument("--db", default="mu_bench")
    p.add_argument("--seed", type=int, default=7)
    p.add_argument("--out", required=True)
    for name in ("warm", "cold"):
        p = sub.add_parser(name)
        p.add_argument("--base", required=True)
        p.add_argument("--fixtures", required=True)
        p.add_argument("--label", required=True)
        p.add_argument("--out", required=True)
    w = sub.choices["warm"]
    w.add_argument("--concurrency", type=int, default=16)
    w.add_argument("--scale", type=float, default=1.0, help="multiply every request count")
    w.add_argument("--pgrep", help="pgrep -f pattern for the server processes (RSS)")
    w.add_argument("--only", help="comma-separated scenario names")
    c = sub.choices["cold"]
    c.add_argument("--reset-cmd", required=True, help="shell command that empties all caches")
    c.add_argument("--ready-url", help="poll this URL after the reset until it answers")
    args = ap.parse_args()
    {"prepare": prepare, "warm": warm, "cold": cold}[args.cmd](args)


if __name__ == "__main__":
    main()
