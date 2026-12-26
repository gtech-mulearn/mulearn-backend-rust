"""Job parity, one seed per run: two fresh copies of mu_parity with the same seed layer, every job run
on both in the same order (Django, then Rust straight after), and the two changes compared.

    python3 -m tools.jobparity.run --seed 1 [--self-test] [--only job,job] [--keep]

Each job is MATCH (no difference), INTENDED (every difference explained by a rule) or REGRESSION.
`--self-test` corrupts the Rust copy before the run (the planted recent job posting no longer
expires), so stale_jobs must come out REGRESSION. The report goes to stdout and, with every item, to
/mnt/storage/mulearn-rs/jobparity/seed<N>[-selftest].json; the sides' logs sit beside it.
"""

from __future__ import annotations

import argparse
import collections
import concurrent.futures
import json
import sys
import time
from datetime import datetime, timedelta, timezone
from pathlib import Path

from . import db, diff, rules, seed, sides
from .jobs import SKIPPED, jobs

OUT = Path("/mnt/storage/mulearn-rs/jobparity")
DJ, RS = "mu_jobs_dj", "mu_jobs_rs"


def utcnow() -> datetime:
    return datetime.now(timezone.utc).replace(tzinfo=None)


def say(text: str) -> None:
    print(text, flush=True)


def preflight() -> None:
    sizes = db.redis_sizes()
    if any(sizes.values()):
        raise SystemExit(f"the harness's Redis databases are not empty: {sizes} (another run? flush them first)")
    now = utcnow()
    for hour, minute, what in ((18, 30, "midnight in India (the intern jobs' date)"), (0, 0, "midnight UTC")):
        edge = now.replace(hour=hour, minute=minute, second=0, microsecond=0)
        if any(abs((now - (edge + timedelta(days=d))).total_seconds()) < 25 * 60 for d in (-1, 0, 1)):
            raise SystemExit(f"too close to {what}: the two sides could see different dates; try again later")


def prepare(seed_no: int, self_test: bool) -> seed.Layer:
    with concurrent.futures.ThreadPoolExecutor(2) as pool:
        list(pool.map(db.clone, (DJ, RS)))
    count = "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = '{}'"
    want = db.rows(db.SOURCE, count.format(db.SOURCE))
    if any(db.rows(name, count.format(name)) != want for name in (DJ, RS)):
        raise SystemExit("a clone is missing tables")
    layer = seed.layer(seed_no, utcnow())
    for name in (DJ, RS):
        db.execute(name, layer.script())
    if self_test:
        db.execute(RS, f"UPDATE company_jobs SET expires_at = expires_at + INTERVAL 30 DAY "
                       f"WHERE id = {seed.q(layer.named['job_recent'])};")
    return layer


def queue_items(dj_answer: dict) -> list[dict]:
    items = []
    dj_q = collections.Counter(m[0] for m in dj_answer.get("queued", []))
    rs_q = collections.Counter(m[0] for m in sides.rust_queued())
    if dj_q != rs_q:
        items.append({"kind": "queue", "detail": f"dj={dict(dj_q)} rs={dict(rs_q)}"})
    if dj_answer.get("mail"):
        items.append({"kind": "mail", "detail": f"Django sent {dj_answer['mail']}; the Rust jobs send none"})
    return items


def one(job, django: sides.Django, keys: dict, layer: seed.Layer, logs: Path) -> dict:
    before = {name: diff.snapshot(name, job.tables, keys) for name in (DJ, RS)}
    dj_answer = django.call(job.task, job.kwargs)
    if job.serve:
        rs_answer = sides.rust_serve(job.task, job.kwargs, logs / "rust.log")
    else:
        rs_answer = sides.rust_run(job.task, logs / "rust.log")
    after = {name: diff.snapshot(name, job.tables, keys) for name in (DJ, RS)}
    windows = {}
    for name, answer in ((DJ, dj_answer), (RS, rs_answer)):
        windows[name] = diff.Window(datetime.fromtimestamp(answer["start"], timezone.utc).replace(tzinfo=None),
                                    datetime.fromtimestamp(answer["end"], timezone.utc).replace(tzinfo=None))
    changes = {name: diff.change(before[name], after[name], windows[name]) for name in (DJ, RS)}
    items = diff.compare(job.key, changes[DJ], changes[RS]) + queue_items(dj_answer)
    for side, answer in (("dj", dj_answer), ("rs", rs_answer)):
        if answer.get("error"):
            items.append({"kind": "error", "detail": f"{side}: {answer['error']}"})
    ctx = rules.Ctx(job.key, DJ, windows[DJ].start, layer.today, job.kwargs)
    hits, unexplained = collections.Counter(), []
    for item in items:
        code = rules.explain(item, ctx) if item["kind"] in ("col", "only") else None
        item["rule"] = code
        if code:
            hits[code] += 1
        else:
            unexplained.append(item)
    status = "MATCH" if not items else "INTENDED" if not unexplained else "REGRESSION"
    work = {side: sum(len(t) for part in (c.updated, c.added, c.deleted) for t in part.values())
            for side, c in (("dj", changes[DJ]), ("rs", changes[RS]))}
    return {"job": job.key, "task": job.task, "status": status, "rows_changed": work, "rules": dict(hits),
            "unexplained": [diff.show(i) for i in unexplained], "explained": [f"{i['rule']}: {diff.show(i)}"
                                                                          for i in items if i.get("rule")],
            "django": dj_answer.get("result"), "rust": rs_answer.get("result"),
            "gap_seconds": round(rs_answer["start"] - dj_answer["end"], 2)}


def report(results: list[dict], seed_no: int, label: str) -> None:
    say(f"\njob parity, seed {seed_no}{label}")
    for r in results:
        rules_ = " ".join(f"{k}x{v}" for k, v in sorted(r["rules"].items())) or "-"
        say(f"  {r['status']:<10} {r['job']:<18} rows dj={r['rows_changed']['dj']:<4} rs={r['rows_changed']['rs']:<4}"
            f" rules: {rules_}")
        for line in r["unexplained"][:15]:
            say(f"      ! {line}")
        if len(r["unexplained"]) > 15:
            say(f"      ! … {len(r['unexplained']) - 15} more in the JSON report")
    for task, why in SKIPPED.items():
        say(f"  {'SKIPPED':<10} {task.rsplit('.', 1)[1]:<18} {why}")
    tally = collections.Counter(r["status"] for r in results)
    say("  " + ", ".join(f"{k} {v}" for k, v in sorted(tally.items())))


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--seed", type=int, required=True)
    ap.add_argument("--self-test", action="store_true")
    ap.add_argument("--only", default="")
    ap.add_argument("--keep", action="store_true", help="keep the two copies for inspection")
    args = ap.parse_args()
    label = "-selftest" if args.self_test else ""
    logs = OUT / f"seed{args.seed}{label}"
    logs.mkdir(parents=True, exist_ok=True)
    for old in logs.glob("*.log"):
        old.unlink()
    preflight()
    t0 = time.time()
    say(f"cloning {db.SOURCE} into {DJ} and {RS}, seed {args.seed}{' (self-test)' if args.self_test else ''} …")
    layer = prepare(args.seed, args.self_test)
    say(f"seeded {len(layer.sql)} statements in {time.time() - t0:.0f}s; IST date {layer.today}; starting Django …")
    chosen = [j for j in jobs(layer.today) if not args.only or j.key in args.only.split(",")]
    django = sides.Django(logs / "django.log")
    results, keys = [], {}
    try:
        for job in chosen:
            r = one(job, django, keys, layer, logs)
            say(f"  {r['status']:<10} {job.key} (rust {r['gap_seconds']}s after django)")
            results.append(r)
    finally:
        django.close()
        db.redis_flush()
        if not args.keep:
            for name in (DJ, RS):
                db.drop(name)
    (logs.parent / f"seed{args.seed}{label}.json").write_text(
        json.dumps({"seed": args.seed, "self_test": args.self_test, "planted": layer.named, "results": results},
                   indent=1, default=str))
    report(results, args.seed, label)
    say(f"done in {time.time() - t0:.0f}s; items in {logs.parent / f'seed{args.seed}{label}.json'}")
    return 0 if all(r["status"] != "REGRESSION" for r in results) or args.self_test else 1


if __name__ == "__main__":
    sys.exit(main())
