"""Job parity of the queue-served jobs (send_email, onboard_user, the push family, the poster fetch)
and the two Rust-only mails, one seed per run.

    python3 -m tools.jobparity.run_y --seed 1 [--self-test] [--only job,job] [--keep]

Two fresh copies of mu_parity get the same seed layer (seed_y). Each job runs on Django
(`task.apply` in the driver) and then on Rust (the same message on a worker's queue, `served`), with
every outside service a local fake (`fakes`, under ports.lock: the caller takes it). A job compares
the rows both copies changed, the calls the fakes got (Discord, FCM sends; the FCM token requests are
not compared), the mail the SMTP sinks got, and what each side left waiting (deferrals, retries).
MATCH, INTENDED (every difference explained by rules_y) or REGRESSION; a Rust-only mail is OK when
its check finds nothing. `--self-test` turns off one of the first activity user's two devices on the
Rust copy, so `activity` must come out REGRESSION.
"""

from __future__ import annotations

import argparse
import collections
import concurrent.futures
import json
import subprocess
import sys
import time
from datetime import datetime, timezone
from pathlib import Path

from . import db, diff, fakes, rules_y, seed, seed_y, served, sides
from .jobs_y import Job, bind, jobs
from .run import DJ, OUT, RS, preflight, say, utcnow

FAKE = f"http://{fakes.HOST}:{fakes.HTTP_PORT}"
BOTH = {"FR_DOMAIN_NAME": "https://jobparity.example.test", "FROM_MAIL": "jobparity@example.test",
        "EMAIL_HOST": fakes.HOST, "EMAIL_HOST_USER": "", "EMAIL_HOST_PASSWORD": "", "PUSH_ENABLED": "True",
        "DISCORD_GUILD_ID": "100000000000000001", "DISCORD_BOT_TOKEN": "jobparity-bot-token"}


def service_account(path: Path, side: str) -> None:
    """A throwaway FCM service account (a fresh test RSA key) whose token endpoint is the fake."""
    key = subprocess.run(["openssl", "genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048"],
                         check=True, capture_output=True, text=True).stdout
    path.write_text(json.dumps({
        "type": "service_account", "project_id": "jobparity-test", "private_key_id": "jobparity", "private_key": key,
        "client_email": "jobparity@jobparity-test.iam.gserviceaccount.com", "client_id": "1",
        "token_uri": f"{FAKE}/{side}/fcm/token"}))
    path.chmod(0o600)


def envs(logs: Path) -> tuple[dict, dict]:
    for side in ("dj", "rs"):
        service_account(logs / f"sa-{side}.json", side)
    dj = {**BOTH, "EMAIL_PORT": str(fakes.SMTP_PORTS["dj"]), "JOBPARITY_SMTP_PORT": str(fakes.SMTP_PORTS["dj"]),
          "EMAIL_USE_TLS": "", "FIREBASE_CREDENTIALS": str(logs / "sa-dj.json"),
          "JOBPARITY_REWRITE": json.dumps({"https://discord.com/api": f"{FAKE}/dj/discord",
                                           "https://fcm.googleapis.com": f"{FAKE}/dj/fcm"})}
    rs = {**BOTH, "EMAIL_PORT": str(fakes.SMTP_PORTS["rs"]), "EMAIL_USE_TLS": "False", "EMAIL_USE_SSL": "False",
          "FIREBASE_CREDENTIALS": str(logs / "sa-rs.json"), "MULEARN_RS_DISCORD_API": f"{FAKE}/rs/discord",
          "MULEARN_RS_FCM_BASE_URL": f"{FAKE}/rs/fcm"}
    return dj, rs


def prepare(seed_no: int, self_test: bool) -> seed.Layer:
    with concurrent.futures.ThreadPoolExecutor(2) as pool:
        list(pool.map(db.clone, (DJ, RS)))
    layer = seed_y.layer(seed_no, utcnow())
    for name in (DJ, RS):
        db.execute(name, layer.script())
    if self_test:
        db.execute(RS, f"UPDATE user_push_device SET is_active = 0 WHERE token = 'ok-a1-1-{seed_no}';")
    return layer


def canon(value) -> str:
    return json.dumps(value, sort_keys=True, default=str)


def side_items(kind: str, dj: list, rs: list) -> list[dict]:
    """Items for records one side has and the other has not (multisets of canonical records)."""
    left, right = collections.Counter(map(canon, dj)), collections.Counter(map(canon, rs))
    return ([{"kind": kind, "side": "dj", "rec": json.loads(t)} for t in (left - right).elements()]
            + [{"kind": kind, "side": "rs", "rec": json.loads(t)} for t in (right - left).elements()])


def calls_of(http: list) -> list[dict]:
    return [{k: v for k, v in c.items() if k != "side"} for c in http if c["kind"] != "token"]


def mails_of(mail: list) -> list[dict]:
    return [{k: v for k, v in m.items() if k != "side"} for m in mail]


def waiting(queued: list) -> list[dict]:
    """What a side left waiting, by task and named arguments; the eta to the minute."""
    out = []
    for task, args, kwargs, countdown, eta in queued:
        named = bind(task, args, kwargs)
        if "now_iso" in named:
            named["now_iso"] = "~now"
        out.append({"task": task, "args": named, "countdown": countdown, "eta": (eta or "")[:16]})
    return out


def one(job: Job, django: sides.Django, calls: fakes.Calls, rs_env: dict, keys: dict, layer: seed.Layer,
        logs: Path) -> dict:
    if job.before:
        script = job.before()
        for name in (DJ, RS):
            db.execute(name, script)
    before = {name: diff.snapshot(name, job.tables, keys) for name in (DJ, RS)}
    calls.take()
    now = time.time()
    dj = ({"result": None, "error": None, "queued": [], "outcomes": [], "start": now, "end": now}
          if job.rust_only else django.call(job.task, job.kwargs, follow=job.follow))
    dj_http, dj_mail = calls.take()
    rs = served.serve(job.task, job.kwargs, rs_env, logs / "rust.log")
    rs_http, rs_mail = calls.take()
    after = {name: diff.snapshot(name, job.tables, keys) for name in (DJ, RS)}
    windows = {name: diff.Window(*(datetime.fromtimestamp(a[k], timezone.utc).replace(tzinfo=None)
                                   for k in ("start", "end"))) for name, a in ((DJ, dj), (RS, rs))}
    changes = {name: diff.change(before[name], after[name], windows[name]) for name in (DJ, RS)}
    stray = [f"{c['side']} reached the {c['kind']} fake on the other side's path"
             for side, got in (("dj", dj_http), ("rs", rs_http)) for c in got if c["side"] != side]
    stray += [f"{m['side']} sink got mail during the other side's run"
              for side, got in (("dj", dj_mail), ("rs", rs_mail)) for m in got if m["side"] != side]
    if job.rust_only:
        rows = sum(len(t) for part in (changes[RS].updated, changes[RS].added, changes[RS].deleted)
                   for t in part.values()) + len(changes[RS].unlisted)
        problems = stray + job.rust_only(rs_mail, rs_http) + [f"{rows} rows changed"] * bool(rows)
        problems += [f"rs: {rs['error']}"] * bool(rs.get("error"))
        items = [{"kind": "rust_only", "detail": p} for p in problems]
        status, unexplained, hits = ("OK" if not problems else "REGRESSION"), items, collections.Counter()
    else:
        items = (diff.compare(job.key, changes[DJ], changes[RS])
                 + side_items("http", calls_of(dj_http), calls_of(rs_http))
                 + side_items("mail", mails_of(dj_mail), mails_of(rs_mail))
                 + side_items("queue", waiting(dj["queued"]), waiting(rs["queued"]))
                 + [{"kind": "error", "detail": s} for s in stray])
        for side, answer in (("dj", dj), ("rs", rs)):
            if answer.get("error"):
                items.append({"kind": "error", "side": side, "detail": f"{side}: {answer['error']}"})
        ctx = rules_y.Ctx(job.key, DJ, layer.named, items)
        hits, unexplained = collections.Counter(), []
        for item in items:
            item["rule"] = rules_y.explain(item, ctx)
            if item["rule"]:
                hits[item["rule"]] += 1
            else:
                unexplained.append(item)
        status = "MATCH" if not items else "INTENDED" if not unexplained else "REGRESSION"
    work = {side: sum(len(t) for part in (c.updated, c.added, c.deleted) for t in part.values())
            for side, c in (("dj", changes[DJ]), ("rs", changes[RS]))}
    return {"job": job.key, "task": job.task, "status": status, "rows_changed": work, "rules": dict(hits),
            "calls": {"dj": len(calls_of(dj_http)), "rs": len(calls_of(rs_http))},
            "mails": {"dj": len(dj_mail), "rs": len(rs_mail)},
            "unexplained": [show(i) for i in unexplained], "explained": [f"{i['rule']}: {show(i)}" for i in items
                                                                         if i.get("rule")],
            "django": dj.get("outcomes"), "rust": rs.get("outcomes"), "items": items}


def show(item: dict) -> str:
    if item["kind"] in ("http", "mail", "queue"):
        text = canon(item["rec"])
        return f"{item['kind']} only on {item['side']}: {text if len(text) <= 300 else text[:300] + '…'}"
    if item["kind"] == "rust_only":
        return item["detail"]
    return diff.show(item)


def report(results: list[dict], seed_no: int, label: str) -> None:
    say(f"\njob parity (queue-served jobs), seed {seed_no}{label}")
    for r in results:
        rules_ = " ".join(f"{k}x{v}" for k, v in sorted(r["rules"].items())) or "-"
        say(f"  {r['status']:<10} {r['job']:<16} rows dj={r['rows_changed']['dj']:<3} rs={r['rows_changed']['rs']:<3}"
            f" calls dj={r['calls']['dj']:<2} rs={r['calls']['rs']:<2} mails dj={r['mails']['dj']} "
            f"rs={r['mails']['rs']}  rules: {rules_}")
        for line in r["unexplained"][:12]:
            say(f"      ! {line}")
        if len(r["unexplained"]) > 12:
            say(f"      ! … {len(r['unexplained']) - 12} more in the JSON report")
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
    logs = OUT / f"queued-seed{args.seed}{label}"
    logs.mkdir(parents=True, exist_ok=True)
    for old in logs.glob("*.log"):
        old.unlink()
    preflight()
    t0 = time.time()
    say(f"cloning {db.SOURCE} into {DJ} and {RS}, queue-served jobs, seed {args.seed}{label} …")
    layer = prepare(args.seed, args.self_test)
    holder = db.rows(DJ, f"SELECT full_name, email FROM `user` WHERE id = {seed.q(layer.named['voucher_holder'])}")[0]
    chosen = [j for j in jobs(layer, lambda: seed_y.engagement_now(layer, utcnow()), tuple(holder))
              if not args.only or j.key in args.only.split(",")]
    say(f"seeded {len(layer.sql)} statements in {time.time() - t0:.0f}s; starting the fakes and Django …")
    results, keys = [], {}
    dj_env, rs_env = envs(logs)
    try:
        with fakes.running() as calls:
            django = sides.Django(logs / "django.log", dj_env)
            try:
                for job in chosen:
                    r = one(job, django, calls, rs_env, keys, layer, logs)
                    say(f"  {r['status']:<10} {job.key}")
                    results.append(r)
            finally:
                django.close()
    finally:
        for side in ("dj", "rs"):
            (logs / f"sa-{side}.json").unlink(missing_ok=True)
        db.redis_flush()
        if not args.keep:
            for name in (DJ, RS):
                db.drop(name)
    (logs.parent / f"queued-seed{args.seed}{label}.json").write_text(
        json.dumps({"seed": args.seed, "self_test": args.self_test, "planted": layer.named, "results": results},
                   indent=1, default=str))
    report(results, args.seed, label)
    say(f"done in {time.time() - t0:.0f}s; items in {logs.parent / f'queued-seed{args.seed}{label}.json'}")
    return 0 if all(r["status"] != "REGRESSION" for r in results) or args.self_test else 1


if __name__ == "__main__":
    sys.exit(main())
