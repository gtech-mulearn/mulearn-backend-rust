#!/usr/bin/env python3
"""Writes docs/performance/django-vs-rust.html from the benchmark results.

    python3 tools/perf_report.py [--out docs/performance/django-vs-rust.html]

Reads bench/results/: wave 0's fixed workload per stage (bench_django_warm.json,
bench_rust_*_warm.json), the per-operation run (ops.json), the function cases (micro_py.json,
micro_rs.json), wave 1's workload per Rust build (wave1_<stage>.json, wave1_seeded_pgo.json; each
run measures Django too) and the parity report (parity.json, optional). The page is one
self-contained file: tools/report/page.html with the data embedded as JSON and the scripts in
tools/report/ inlined (charts.js, then one file per wave), drawn as SVG with a table view for every
chart. Nothing is fetched.
"""

from __future__ import annotations

import argparse
import json
import math
from collections import defaultdict
from pathlib import Path

HERE = Path(__file__).resolve().parent
RESULTS = HERE.parent / "bench/results"
PARTS = HERE / "report"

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

# Wave 1: one run per Rust build, each with Django measured beside it on the same copy.
W1_STAGES = [
    ("wave1_release.json", "Rust: release", "thin LTO"),
    ("wave1_dist.json", "Rust: fat LTO", "one codegen unit, panic=abort"),
    ("wave1_pgo.json", "Rust: fat LTO + PGO", "profile-guided, trained on waves 0 and 1"),
]
W1_SEEDED = "wave1_seeded_pgo.json"
W1_LABELS = {
    "app_version": "App version", "global_count": "Global counts", "ig_list": "IG list",
    "location_countries": "Country dropdown", "location_states": "State dropdown", "location_zones": "Zone dropdown",
    "top100": "Public top 100", "levels": "Levels", "list_ig": "IG names", "list_country": "Countries",
    "list_state": "States of a country", "list_district": "Districts of a state",
    "list_college": "Colleges of a district", "profile_pic": "Profile picture", "ig_detail": "IG page",
    "ig_top100": "IG top 100 (2 IGs)", "company_sessions": "Company sessions",
    "company_sessions_month": "Company sessions, one month", "ig_mentor_sessions": "IG mentor sessions",
    "campus_mentor_sessions_month": "Campus mentor sessions, one month",
    "events_list": "Events", "events_list_viewer": "Events, logged in", "events_search": "Events, searched",
    "events_featured": "Featured events", "event_detail": "One event", "jobs": "Jobs",
    "jobs_viewer": "Jobs, logged in", "career_ongoing": "Career lab, ongoing", "career_previous": "Career lab, previous",
    "colleges": "College list", "college_one": "One college", "partners": "Community partners",
    "partner_one": "One community partner", "top100_board": "TOP100 board", "ig_detail_rich": "IG page, seeded IG",
    "calendar_events_month": "All events, one month", "calendar_ig_events": "IG event calendar",
    "calendar_campus_events": "Campus event calendar", "calendar_company_events": "Company event calendar",
    "dashboard_calendar": "Dashboard calendar, logged in",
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


def wave1() -> dict | None:
    """Wave 1's stages (Rust per build, Django beside each) and every scenario on the final build."""
    if not (RESULTS / W1_STAGES[-1][0]).exists():
        return None
    stages = []
    for file, label, detail in W1_STAGES:
        if (RESULTS / file).exists():
            d = load(file)
            stages.append({"label": label, "detail": detail, "wall_s": d["rust"]["total_wall_s"],
                           "peak_rss_mb": d["rust"]["peak_rss_mb"], "idle_rss_mb": d["rust"]["idle_rss_mb"],
                           "dj_wall_s": d["django"]["total_wall_s"], "dj_peak_rss_mb": d["django"]["peak_rss_mb"]})
    mixes = [("public", load(W1_STAGES[-1][0]))]
    if (RESULTS / W1_SEEDED).exists():
        mixes.append(("seeded", load(W1_SEEDED)))
    scenarios = [{"name": k, "label": W1_LABELS.get(k, k), "mix": mix, "group": dj["group"],
                  "dj": side(dj), "rs": side(doc["rust"]["scenarios"][k]),
                  "dj_s": dj["wall_s"], "rs_s": doc["rust"]["scenarios"][k]["wall_s"]}
                 for mix, doc in mixes for k, dj in doc["django"]["scenarios"].items()]
    total = {who: sum(doc[who]["total_wall_s"] for _, doc in mixes) for who in ("django", "rust")}
    return {"stages": stages, "scenarios": scenarios, "mixes": [m for m, _ in mixes],
            "wall_dj": total["django"], "wall_rs": total["rust"],
            "rss_dj": max(doc["django"]["peak_rss_mb"] for _, doc in mixes),
            "rss_rs": max(doc["rust"]["peak_rss_mb"] for _, doc in mixes),
            "requests": sum(sc["dj"]["n"] for sc in scenarios), "at": stamp(mixes[0][1]["at"]),
            "geomean": geomean([sc["rs"]["rps"] / sc["dj"]["rps"] for sc in scenarios])}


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
        counts, by_wave = defaultdict(int), defaultdict(lambda: defaultdict(int))
        for s in p["seeds"]:
            for r in s["results"]:
                counts[r["verdict"]] += 1
                by_wave[r.get("wave", "wave0")][r["verdict"]] += 1
        parity = {"seeds": len(p["seeds"]), "requests": sum(counts.values()), **counts,
                  "waves": {w: dict(c) for w, c in sorted(by_wave.items())}}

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
        "micro": micro, "parity": parity, "wave1": wave1(),
    }


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--out", default=str(HERE.parent / "docs/performance/django-vs-rust.html"))
    args = ap.parse_args()
    data = json.dumps(build(), separators=(",", ":")).replace("</", "<\\/")
    scripts = "".join((PARTS / name).read_text() for name in ("charts.js", "wave0.js", "wave1.js"))
    page = (PARTS / "page.html").read_text().replace("/*SCRIPTS*/\n", scripts).replace("/*DATA*/null", data)
    Path(args.out).parent.mkdir(parents=True, exist_ok=True)
    Path(args.out).write_text(page)
    print(f"wrote {args.out}")


if __name__ == "__main__":
    main()
