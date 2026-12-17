#!/usr/bin/env python3
"""Per-operation benchmark: every migrated operation, Django dev against mulearn-api.

    scripts/bench_ops.sh [pgo|dist|release] [bench_ops.py args...]

That script copies mu_bench into mu_parity_perf, starts Django (gunicorn, 12 workers x 4 threads,
as in the baseline) on 8101 and mulearn-api on 8201, both on that copy, and runs this file. This file
serves the fake authserver and Discord webhook on 127.0.0.1:8199 (tools/parity.py's Upstream), so
nothing leaves the machine.

For each operation (and each variant, e.g. a board's top 20, a page, a search) it runs the same
load against Django and then Rust: oha for a fixed time at a fixed concurrency, one warm-up pass
first. It records throughput, latency percentiles, the HTTP status mix, the server's CPU time per
request (utime + stime of every server process, from /proc) and its peak RSS. Cover DELETE needs a
cover to delete, so it runs as POST + DELETE pairs from a Python client and only the DELETE is
timed. Writes use their own users of the copy and are repeatable (same values every time).

    tools/bench_ops.py --db mu_parity_perf --duration 8 --out bench/results/ops.json
"""

from __future__ import annotations

import argparse
import http.client
import json
import os
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from bench import OHA, RssSampler, q  # noqa: E402
from mint_token import mint  # noqa: E402
from parity import Upstream, django_hash, sql  # noqa: E402

P = "api/v1/dashboard/profile"
L = "api/v1/leaderboard"
A = "api/v1/auth"
PASSWORD = "perf-pass-1"
# A 1x1 PNG: the cover routes check the signature, so it must be a real image.
PNG = bytes.fromhex(
    "89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c489"
    "0000000d49444154789c6300010000000500010d0a2db40000000049454e44ae426082"
)


# ---------------------------------------------------------------- fixtures

def fixtures(db: str, bench_fixtures: Path) -> dict:
    """bench_fixtures.json (sampled from mu_bench, which db copies) plus writers and mentor scopes."""
    fx = json.loads(bench_fixtures.read_text())
    fx["writers"] = sql(db, """
        SELECT u.id, u.muid FROM user u
        JOIN user_settings s ON s.user_id = u.id JOIN wallet w ON w.user_id = u.id
        JOIN user_role_link rl ON rl.user_id = u.id JOIN role r ON r.id = rl.role_id
        WHERE r.title = 'Student' AND u.suspended_at IS NULL AND u.suspended_by IS NULL
        ORDER BY u.id LIMIT 16 OFFSET 3000""")
    fx["campus_id"] = sql(db, """
        SELECT entity_id FROM mentorship_session WHERE session_type = 'campus_session' AND status = 'completed'
        GROUP BY entity_id ORDER BY COUNT(*) DESC, entity_id LIMIT 1""")[0][0]
    # Company sessions store the company's org_id; the route takes company.id.
    fx["company_id"] = sql(db, """
        SELECT c.id FROM company c JOIN mentorship_session m ON m.entity_id = c.org_id
        WHERE m.session_type = 'company_session' AND m.status = 'completed' AND c.status = 'verified'
        GROUP BY c.id ORDER BY COUNT(*) DESC, c.id LIMIT 1""")[0][0]
    fx["igs"] = [r[0] for r in sql(db, "SELECT id FROM interest_group ORDER BY id LIMIT 3")]
    return fx


def setup_writes(db: str, fx: dict) -> None:
    """The change-password writer gets a known password (local copy only)."""
    uid = fx["writers"][3][0]
    sql(db, "UPDATE user SET password = %s WHERE id = %s", django_hash(PASSWORD, "perfsalt0123456789abcd"), uid)


def operations(fx: dict) -> list[dict]:
    """One entry per operation variant: module, Rust service, method, paths, token, body."""
    actor = fx["actors"][0]
    token = mint(actor["id"], actor["muid"])
    w = [mint(uid, muid) for uid, muid in fx["writers"]]
    terms = fx["search_terms"]
    pub = [q(m) for m in fx["public_muids"]]
    logs = [q(m) for m in fx["log_muids"]]
    ops: list[dict] = []

    def add(module, service, method, route, variant, paths, tok=None, body=None, kind="read", **kw):
        ops.append({"module": module, "service": service, "method": method, "route": route, "variant": variant,
                    "paths": paths, "token": tok, "body": body, "kind": kind, **kw})

    # leaderboard
    add("leaderboard", "boards", "GET", "leaderboard/students/", "top 20", [f"{L}/students/"])
    add("leaderboard", "boards", "GET", "leaderboard/students/", "page", [f"{L}/students/?pageIndex={p}&perPage=20" for p in range(1, 51)])
    add("leaderboard", "boards", "GET", "leaderboard/students/", "search", [f"{L}/students/?search={t}&perPage=20" for t in terms])
    add("leaderboard", "boards", "GET", "leaderboard/students-monthly/", "top 20", [f"{L}/students-monthly/"])
    add("leaderboard", "boards", "GET", "leaderboard/students-monthly/", "search", [f"{L}/students-monthly/?search={t}&perPage=20" for t in terms])
    add("leaderboard", "boards", "GET", "leaderboard/college/", "top 20", [f"{L}/college/"])
    add("leaderboard", "boards", "GET", "leaderboard/college/", "page", [f"{L}/college/?pageIndex={p}&perPage=20" for p in range(1, 21)])
    add("leaderboard", "boards", "GET", "leaderboard/college-monthly/", "top 20", [f"{L}/college-monthly/"])
    add("leaderboard", "wadhwani", "GET", "leaderboard/wadhwani-college/", "", [f"{L}/wadhwani-college/"])
    add("leaderboard", "wadhwani", "GET", "leaderboard/wadhwani-zonal/", "", [f"{L}/wadhwani-zonal/"])
    add("leaderboard", "mentor", "GET", "leaderboard/ig-mentor/{id}/", "", [f"{L}/ig-mentor/{fx['ig_id']}/"])
    add("leaderboard", "mentor", "GET", "leaderboard/campus-mentor/{id}/", "", [f"{L}/campus-mentor/{fx['campus_id']}/"])
    add("leaderboard", "mentor", "GET", "leaderboard/company-mentor/{id}/", "", [f"{L}/company-mentor/{fx['company_id']}/"])
    # identity (fake authserver on 8199)
    add("identity", "proxy", "POST", "auth/user-authentication/", "", [f"{A}/user-authentication/"],
        body={"emailOrMuid": "ok@mulearn.test", "password": "x"}, kind="proxy")
    add("identity", "proxy", "POST", "auth/google-mobile/", "", [f"{A}/google-mobile/"], body={"idToken": "g"}, kind="proxy")
    add("identity", "proxy", "POST", "auth/apple-mobile/", "", [f"{A}/apple-mobile/"],
        body={"identityToken": "a", "email": "a@example.test"}, kind="proxy")
    add("identity", "proxy", "POST", "auth/refresh-token/", "", [f"{A}/refresh-token/"], body={"refreshToken": "r"}, kind="proxy")
    # profile: account
    add("profile", "account", "GET", "dashboard/profile/", "", [f"{P}/"], token)
    add("profile", "account", "PATCH", "dashboard/profile/", "", [f"{P}/"], w[0], {"full_name": "Perf Writer"}, "write")
    add("profile", "account", "PUT", "dashboard/profile/share-user-profile/", "", [f"{P}/share-user-profile/"], w[1],
        {"is_public": True}, "write")
    add("profile", "account", "POST", "dashboard/profile/change-password/", "", [f"{P}/change-password/"], w[3],
        {"current_password": PASSWORD, "password": PASSWORD}, "write")
    # profile: profile
    add("profile", "profile", "GET", "dashboard/profile/user-profile/", "own", [f"{P}/user-profile/"], token)
    add("profile", "profile", "GET", "dashboard/profile/user-profile/{muid}/", "public", [f"{P}/user-profile/{m}/" for m in pub])
    # profile: activity
    add("profile", "activity", "GET", "dashboard/profile/user-log/", "own", [f"{P}/user-log/"], token)
    add("profile", "activity", "GET", "dashboard/profile/user-log/{muid}/", "public", [f"{P}/user-log/{m}/" for m in logs])
    add("profile", "activity", "GET", "dashboard/profile/badges/{muid}", "", [f"{P}/badges/{m}" for m in logs])
    # profile: levels
    add("profile", "levels", "GET", "dashboard/profile/get-user-levels/", "own", [f"{P}/get-user-levels/"], token)
    add("profile", "levels", "GET", "dashboard/profile/get-user-levels/{muid}/", "public",
        [f"{P}/get-user-levels/{m}/" for m in pub[:50]])
    add("profile", "levels", "GET", "dashboard/profile/user-level-feed/", "", [f"{P}/user-level-feed/"], token)
    # profile: socials
    add("profile", "socials", "GET", "dashboard/profile/socials/", "own", [f"{P}/socials/"], token)
    add("profile", "socials", "GET", "dashboard/profile/socials/{muid}/", "public", [f"{P}/socials/{m}/" for m in pub[:50]])
    add("profile", "socials", "PUT", "dashboard/profile/socials/edit/", "", [f"{P}/socials/edit/"], w[2],
        {"github": "perf-gh", "linkedin": "perf-li"}, "write")
    # profile: interests, feed
    add("profile", "interests", "GET", "dashboard/profile/ig-edit/", "", [f"{P}/ig-edit/"], token)
    add("profile", "interests", "PATCH", "dashboard/profile/ig-edit/", "", [f"{P}/ig-edit/"], w[4],
        {"interest_group": fx["igs"]}, "write")
    add("profile", "feed", "GET", "dashboard/profile/karma-feed/", "", [f"{P}/karma-feed/"], token)
    # profile: cover
    add("profile", "cover", "GET", "dashboard/profile/cover-pic/", "", [f"{P}/cover-pic/"], token)
    add("profile", "cover", "POST", "dashboard/profile/cover-pic/", "", [f"{P}/cover-pic/"], w[5], kind="write", multipart=True)
    add("profile", "cover", "DELETE", "dashboard/profile/cover-pic/", "", [f"{P}/cover-pic/"],
        [w[i] for i in range(6, 10)], kind="write", pairs=True)
    return ops


# ---------------------------------------------------------------- measurement

def cpu_seconds(pattern: str) -> float:
    """utime + stime of every process matching a pgrep -f pattern, in seconds."""
    pids = subprocess.run(["pgrep", "-f", pattern], capture_output=True, text=True).stdout.split()
    tick = os.sysconf("SC_CLK_TCK")
    total = 0
    for pid in pids:
        try:
            fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
            total += int(fields[11]) + int(fields[12])  # utime, stime (fields 14 and 15 of stat)
        except (FileNotFoundError, ProcessLookupError, IndexError):
            continue
    return total / tick


def multipart(png: bytes) -> tuple[bytes, str]:
    boundary = "mulearnperfboundary7d3f"
    body = (f"--{boundary}\r\nContent-Disposition: form-data; name=\"cover\"; filename=\"cover.png\"\r\n"
            "Content-Type: image/png\r\n\r\n").encode() + png + f"\r\n--{boundary}--\r\n".encode()
    return body, f"multipart/form-data; boundary={boundary}"


def request(base: str, method: str, path: str, token: str | None, body: bytes | None, ctype: str | None) -> int:
    headers = {"Authorization": f"Bearer {token}"} if token else {}
    if ctype:
        headers["Content-Type"] = ctype
    req = urllib.request.Request(f"{base}/{path}", data=body, method=method, headers=headers)
    try:
        with urllib.request.urlopen(req, timeout=600) as resp:
            resp.read()
            return resp.status
    except urllib.error.HTTPError as err:
        return err.code


def run_oha(base: str, op: dict, duration: float, conc: int) -> dict:
    urls = [f"{base}/{p}" for p in op["paths"]]
    cmd = [OHA, "--no-tui", "--output-format", "json", "-z", f"{duration}s", "-w", "-c", str(conc), "-m", op["method"]]
    tmp = []
    if len(urls) > 1:
        fh = tempfile.NamedTemporaryFile("w", suffix=".urls", delete=False)
        fh.write("\n".join(urls) + "\n")
        fh.close()
        tmp.append(fh.name)
        cmd += ["--urls-from-file", fh.name]
    else:
        cmd += [urls[0]]
    if op["token"]:
        cmd += ["-H", f"Authorization: Bearer {op['token']}"]
    if op.get("multipart"):
        body, ctype = multipart(PNG)
    elif op["body"] is not None:
        body, ctype = json.dumps(op["body"]).encode(), "application/json"
    else:
        body, ctype = None, None
    if body is not None:
        bf = tempfile.NamedTemporaryFile("wb", suffix=".body", delete=False)
        bf.write(body)
        bf.close()
        tmp.append(bf.name)
        cmd += ["-D", bf.name, "-T", ctype]
    try:
        out = subprocess.run(cmd, check=True, capture_output=True, text=True).stdout
    finally:
        for t in tmp:
            os.unlink(t)
    data = json.loads(out)
    s, pct = data["summary"], data.get("latencyPercentiles", {})
    status = {str(k): v for k, v in data.get("statusCodeDistribution", {}).items()}
    n = sum(status.values())
    return {
        "n": n,
        "rps": round(s.get("requestsPerSec") or 0, 1),
        "mean_ms": round((s.get("average") or 0) * 1000, 3),
        "p50_ms": round((pct.get("p50") or 0) * 1000, 3),
        "p95_ms": round((pct.get("p95") or 0) * 1000, 3),
        "p99_ms": round((pct.get("p99") or 0) * 1000, 3),
        "status": status,
        "errors": data.get("errorDistribution", {}),
        "ok_2xx": round(sum(v for k, v in status.items() if k.startswith("2")) / max(1, n), 4),
    }


def run_pairs(base: str, op: dict, duration: float) -> dict:
    """POST a cover then time its DELETE, one thread per user, for `duration` seconds."""
    host = urllib.parse.urlsplit(base)
    body, ctype = multipart(PNG)
    lat: list[float] = []
    statuses: dict[str, int] = {}
    lock = threading.Lock()
    deadline = time.perf_counter() + duration

    def worker(tok: str) -> None:
        conn = http.client.HTTPConnection(host.hostname, host.port, timeout=600)
        auth = {"Authorization": f"Bearer {tok}"}
        while time.perf_counter() < deadline:
            conn.request("POST", f"/{op['paths'][0]}", body=body, headers={**auth, "Content-Type": ctype})
            conn.getresponse().read()
            t0 = time.perf_counter()
            conn.request("DELETE", f"/{op['paths'][0]}", headers=auth)
            resp = conn.getresponse()
            resp.read()
            ms = (time.perf_counter() - t0) * 1000
            with lock:
                lat.append(ms)
                statuses[str(resp.status)] = statuses.get(str(resp.status), 0) + 1
        conn.close()

    threads = [threading.Thread(target=worker, args=(t,)) for t in op["token"]]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    lat.sort()
    n = len(lat)

    def pc(p: float) -> float:
        return round(lat[min(n - 1, int(p * n))], 3) if n else 0.0

    mean = sum(lat) / max(1, n)
    return {"n": n, "rps": round(len(threads) * 1000 / mean, 1) if n else 0.0, "mean_ms": round(mean, 3),
            "p50_ms": pc(0.50), "p95_ms": pc(0.95), "p99_ms": pc(0.99), "status": statuses, "errors": {},
            "ok_2xx": round(sum(v for k, v in statuses.items() if k.startswith("2")) / max(1, n), 4),
            "client": f"python, {len(threads)} threads, POST+DELETE pairs, DELETE timed; rps = threads / mean latency"}


def measure(base: str, pattern: str, op: dict, duration: float, conc: int) -> dict:
    # Warm-up: every distinct URL once (reads), or one request (writes).
    if not op.get("pairs"):
        body, ctype = (multipart(PNG) if op.get("multipart") else
                       ((json.dumps(op["body"]).encode(), "application/json") if op["body"] is not None else (None, None)))
        paths = op["paths"] if op["kind"] == "read" else op["paths"][:1]
        with ThreadPoolExecutor(8) as pool:
            list(pool.map(lambda p: request(base, op["method"], p, op["token"], body, ctype), paths))
    sampler = RssSampler(pattern)
    sampler.start()
    cpu0 = cpu_seconds(pattern)
    res = run_pairs(base, op, duration) if op.get("pairs") else run_oha(base, op, duration, conc)
    cpu1 = cpu_seconds(pattern)
    res["peak_rss_mb"] = round(sampler.stop(), 1)
    res["cpu_s"] = round(cpu1 - cpu0, 3)
    res["cpu_ms_per_req"] = round((cpu1 - cpu0) * 1000 / max(1, res["n"]), 4)
    return res


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--db", default="mu_parity_perf")
    ap.add_argument("--django", default="http://127.0.0.1:8101")
    ap.add_argument("--rust", default="http://127.0.0.1:8201")
    ap.add_argument("--django-pgrep", default="gunicorn.*127.0.0.1:8101")
    ap.add_argument("--rust-pgrep", required=True, help="pgrep -f pattern for the Rust server process")
    ap.add_argument("--fixtures", default=str(HERE.parent / "bench/results/bench_fixtures.json"))
    ap.add_argument("--duration", type=float, default=8.0, help="seconds per operation per server")
    ap.add_argument("--concurrency", type=int, default=16)
    ap.add_argument("--only", help="comma-separated route substrings")
    ap.add_argument("--label", default="")
    ap.add_argument("--out", default=str(HERE.parent / "bench/results/ops.json"))
    args = ap.parse_args()

    upstream = Upstream()
    threading.Thread(target=upstream.serve_forever, daemon=True).start()
    fx = fixtures(args.db, Path(args.fixtures))
    setup_writes(args.db, fx)
    rows = []
    for op in operations(fx):
        if args.only and not any(s in op["route"] for s in args.only.split(",")):
            continue
        row = {k: op[k] for k in ("module", "service", "method", "route", "variant", "kind")}
        row["auth"] = op["token"] is not None
        row["dj"] = measure(args.django, args.django_pgrep, op, args.duration, args.concurrency)
        row["rs"] = measure(args.rust, args.rust_pgrep, op, args.duration, args.concurrency)
        dj, rs = row["dj"], row["rs"]
        row["speedup_rps"] = round(rs["rps"] / dj["rps"], 2) if dj["rps"] else None
        row["speedup_p50"] = round(dj["p50_ms"] / rs["p50_ms"], 2) if rs["p50_ms"] else None
        rows.append(row)
        name = f"{op['method']} {op['route']}" + (f" ({op['variant']})" if op["variant"] else "")
        print(f"{name:<62} dj {dj['rps']:>9} rps p50 {dj['p50_ms']:>9} 2xx {dj['ok_2xx']:<6} | "
              f"rs {rs['rps']:>9} rps p50 {rs['p50_ms']:>8} 2xx {rs['ok_2xx']:<6} | x{row['speedup_rps']}", flush=True)
    upstream.shutdown()
    report = {"label": args.label, "db": args.db, "duration_s": args.duration, "concurrency": args.concurrency,
              "at": time.strftime("%Y-%m-%dT%H:%M:%S%z"), "rows": rows}
    Path(args.out).write_text(json.dumps(report, indent=1, ensure_ascii=False))
    print(f"-> {args.out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
