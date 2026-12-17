#!/usr/bin/env python3
"""Writes docs/performance/django-vs-rust.html from the benchmark results.

    python3 tools/perf_report.py [--out docs/performance/django-vs-rust.html]

Reads bench/results/: the fixed workload per stage (bench_django_warm.json, bench_rust_*_warm.json),
the per-operation run (ops.json), the function cases (micro_py.json, micro_rs.json) and the parity
report (parity.json, optional). The page is one self-contained file: the data is embedded as JSON
and drawn as SVG by a small script, with a table view for every chart. Nothing is fetched.
"""

from __future__ import annotations

import argparse
import json
import math
from collections import defaultdict
from pathlib import Path

HERE = Path(__file__).resolve().parent
RESULTS = HERE.parent / "bench/results"

STAGES = [
    ("bench_django_warm.json", "Django dev", "gunicorn, 12 workers × 4 threads", "django"),
    ("bench_rust_safe_warm.json", "Rust: first safe port", "release build", "rust"),
    ("bench_rust_soa_warm.json", "Rust: boards as columns", "structure of arrays, release build", "rust"),
    ("bench_rust_dist_warm.json", "Rust: fat LTO", "one codegen unit, median of 5", "rust"),
    ("bench_rust_pgo_warm.json", "Rust: fat LTO + PGO", "profile-guided, median of 5", "rust"),
]

SCENARIOS = {
    "students_top20": "Student board, top 20",
    "students_paged": "Student board, paged",
    "students_search": "Student board, searched",
    "monthly_search": "Monthly student board, searched",
    "college_paged": "College board, paged",
    "college_monthly_top": "Monthly college board, top 20",
    "public_profile": "Public profile",
    "own_profile": "Own profile",
    "user_levels": "Levels",
    "user_log": "Karma log",
    "ig_mentor": "IG mentor board",
}

MICRO = {
    "token_verify": ("Verify an access token", True, ""),
    "password_check": ("Check a password (PBKDF2, 600,000 iterations)", True,
                       "Bound by the hash itself; both sides run the same algorithm."),
    "form_validate": ("Validate the profile form fields", True, ""),
    "page_window": ("Compute a page window", True, ""),
    "search_fold": ("Fold 1,000 names for search", False,
                    "Rust also strips accents (one rule for every board, B7); Python only casefolds."),
    "board_build": ("Build the 50k-row student board", False,
                    "Rust also builds the columns and the folded search buffer, once a minute in the "
                    "background. Django pays for search on every request instead (see the search case)."),
    "board_page": ("Serve page 37 of the student board", False,
                   "Rust builds the 20 response rows; the Django case only slices its cached list."),
    "board_search": ("Search the student board", True, ""),
    "envelope_top20": ("Serialise the top-20 response", True, ""),
    "profile_rank": ("Rank one user on the profile page", False,
                     "Different by design: Django counts in SQL on every profile view, Rust reads the "
                     "in-memory snapshot (ADR 0006)."),
}

OP_NOTES = {
    "dashboard/profile/user-profile/{muid}/": "Django answered 500 to 3.4% of requests under this load.",
    "dashboard/profile/ig-edit/|PATCH": "Django answered 500 to 62% of requests: parallel saves deadlock (B24).",
    "dashboard/profile/cover-pic/|POST": "Django answered 500 to 12% of requests under this load.",
    "auth/": "Proxy: both sides wait on the same local fake authserver, so this mostly measures it.",
    "dashboard/profile/change-password/": "Bound by PBKDF2 (600,000 iterations) on both sides.",
}


def load(name: str) -> dict:
    return json.loads((RESULTS / name).read_text())


def stamp(iso: str) -> str:
    """'2026-12-17T19:03:29+0530' or '...13:56:03.78+00:00' as '2026-12-17 19:03 (+05:30)'."""
    zone = "UTC" if iso.endswith(("+00:00", "Z", "+0000")) else "IST" if iso.endswith(("+0530", "+05:30")) else ""
    return f"{iso[:10]} {iso[11:16]} {zone}".strip()


def geomean(xs: list[float]) -> float:
    return math.exp(sum(math.log(x) for x in xs) / len(xs))


def side(m: dict) -> dict:
    return {"rps": m["rps"], "p50": m["p50_ms"], "p95": m["p95_ms"], "p99": m["p99_ms"],
            "cpu": m["cpu_ms_per_req"], "ok": m["ok_2xx"], "n": m["n"]}


def op_note(r: dict) -> str:
    notes = [r.get("note", "")]
    for key, text in OP_NOTES.items():
        route, _, method = key.partition("|")
        if r["route"].startswith(route) and (not method or method == r["method"]):
            if route != "dashboard/profile/user-profile/{muid}/" or r["variant"] == "public":
                notes.append(text)
    return " ".join(n for n in notes if n)


def build() -> dict:
    stages = []
    for file, label, detail, who in STAGES:
        d = load(file)
        stages.append({"label": label, "detail": detail, "who": who, "wall_s": d["total_wall_s"],
                       "peak_rss_mb": d["peak_rss_mb"], "idle_rss_mb": d["idle_rss_mb"]})
    dj, pgo = load("bench_django_warm.json"), load("bench_rust_pgo_warm.json")
    scenarios = [{"label": SCENARIOS.get(k, k), "dj_s": v["wall_s"], "rs_s": pgo["scenarios"][k]["wall_s"]}
                 for k, v in dj["scenarios"].items()]

    ops_doc = load("ops.json")
    ops = []
    for r in ops_doc["rows"]:
        ops.append({"module": r["module"], "service": r["service"], "method": r["method"], "route": r["route"],
                    "variant": r["variant"], "kind": r["kind"], "auth": r["auth"],
                    "dj": side(r["dj"]), "rs": side(r["rs"]), "note": op_note(r)})
    by_module, by_service = defaultdict(list), defaultdict(list)
    for o in ops:
        x = o["rs"]["rps"] / o["dj"]["rps"]
        by_module[o["module"]].append(x)
        by_service[(o["module"], o["service"])].append(x)
    modules = sorted(({"label": m, "ops": len(xs), "x": geomean(xs)} for m, xs in by_module.items()),
                     key=lambda r: -r["x"])
    services = sorted(({"label": f"{m} · {s}", "ops": len(xs), "x": geomean(xs)}
                       for (m, s), xs in by_service.items()), key=lambda r: -r["x"])
    cpu = sorted(o["dj"]["cpu"] / o["rs"]["cpu"] for o in ops if o["rs"]["cpu"])

    py, rs = load("micro_py.json"), load("micro_rs.json")
    micro = []
    for case, (label, fair, note) in MICRO.items():
        micro.append({"case": case, "label": label, "fair": fair, "note": note,
                      "py_ns": py["cases"][case]["ns_per_call"], "rs_ns": rs["cases"][case]["ns_per_call"]})

    parity = None
    if (RESULTS / "parity.json").exists():
        p = load("parity.json")
        counts = defaultdict(int)
        for s in p["seeds"]:
            for r in s["results"]:
                counts[r["verdict"]] += 1
        parity = {"seeds": len(p["seeds"]), "requests": sum(counts.values()), **counts}

    return {
        "meta": {"machine": "AMD Ryzen 5 5500U, 6 cores / 12 threads, Linux", "db": "MySQL 8.4 (local copy)",
                 "ops_at": stamp(ops_doc["at"]), "ops_db": ops_doc["db"], "concurrency": ops_doc["concurrency"],
                 "duration_s": ops_doc["duration_s"], "micro_at": stamp(rs["at"]),
                 "python": py.get("python"), "django": py.get("django"), "board_rows": py.get("rows")},
        "headline": {"workload_x": stages[0]["wall_s"] / stages[-1]["wall_s"], "ops_geomean": geomean(
            [o["rs"]["rps"] / o["dj"]["rps"] for o in ops]), "ops": len(ops),
            "rss_dj": stages[0]["peak_rss_mb"], "rss_rs": stages[-1]["peak_rss_mb"],
            "cpu_median_x": cpu[len(cpu) // 2],
            "run_rss_dj": max(o_["dj"]["peak_rss_mb"] for o_ in ops_doc["rows"]),
            "run_rss_rs": max(o_["rs"]["peak_rss_mb"] for o_ in ops_doc["rows"])},
        "stages": stages, "scenarios": scenarios, "ops": ops, "modules": modules, "services": services,
        "micro": micro, "parity": parity,
    }


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--out", default=str(HERE.parent / "docs/performance/django-vs-rust.html"))
    args = ap.parse_args()
    data = json.dumps(build(), separators=(",", ":")).replace("</", "<\\/")
    page = (HERE / "perf_report.html").read_text().replace("/*DATA*/null", data)
    Path(args.out).parent.mkdir(parents=True, exist_ok=True)
    Path(args.out).write_text(page)
    print(f"wrote {args.out}")


if __name__ == "__main__":
    main()
