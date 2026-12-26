#!/usr/bin/env python3
"""Function-level benchmarks: Django dev's functions against their Rust ports, on the same data.

    python3 tools/microbench.py prepare --db mu_parity_perf --out ~/.cache/mulearn-rs/microbench_data.json
    ~/.cache/mulearn-rs/django-dev-venv/bin/python tools/microbench.py run \\
        --data ~/.cache/mulearn-rs/microbench_data.json --db mu_parity_perf --out bench/results/micro_py.json
    cargo run --release -p server --example microbench -- ~/.cache/mulearn-rs/microbench_data.json \\
        > bench/results/micro_rs.json

`prepare` exports the 50k-row all-time student board, the first college of each user, a token, a
password hash and form values from a local copy into one JSON file that both sides read. `run`
imports dev's own code (it must run in the Django virtualenv, from any directory) and times each
case: calibrated batches of about 50 ms, 11 batches, median time per call. The Rust example
(crates/server/examples/microbench.rs) uses the same method and the same case names.

Case `profile_rank` is not like-for-like on purpose: Django counts in SQL on every profile view
(two queries), Rust looks the rank up in the in-memory snapshot. Every other case runs in memory.
"""

from __future__ import annotations

import argparse
import json
import os
import statistics
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
BACKEND = HERE.parents[1] / "mulearnbackend"
KEY = "mulearn-rs-microbench-key"  # test-only signing key; never the backend's SECRET_KEY
PASSWORD = "perf-pass-1"
TERMS = ["raj", "anu", "das", "thomas", "kumar", "jos", "priya", "nair"]


def prepare(args: argparse.Namespace) -> None:
    sys.path.insert(0, str(HERE))
    from mint_token import mint
    from paritylib.core import django_hash, sql

    eligible = """u.suspended_at IS NULL AND u.suspended_by IS NULL AND u.exist_in_guild = 1
        AND EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id
                    WHERE rl.user_id = u.id AND r.title = 'Student')
        AND EXISTS (SELECT 1 FROM user_organization_link l JOIN organization o ON o.id = l.org_id
                    WHERE l.user_id = u.id AND o.org_type = 'College')"""
    rows = sql(args.db, f"""
        SELECT u.id, u.muid, u.full_name, CAST(COALESCE(w.karma, 0) AS SIGNED)
        FROM `user` u LEFT JOIN wallet w ON w.user_id = u.id WHERE {eligible}
        ORDER BY w.karma DESC, w.updated_at DESC, w.created_at ASC, u.id ASC""")
    firsts = sql(args.db, """SELECT l.user_id, o.title FROM user_organization_link l
        JOIN organization o ON o.id = l.org_id WHERE o.org_type = 'College' ORDER BY l.user_id, l.id""")
    step = max(1, len(rows) // 50)
    data = {
        "db": args.db,
        "key": KEY,
        "token": mint(rows[0][0], rows[0][1], key=KEY),
        "password": PASSWORD,
        "encoded": django_hash(PASSWORD, "microbenchsalt12345678"),
        "rows": [[r[0], r[1], r[2], int(r[3])] for r in rows],
        "firsts": firsts,
        "rank_users": [rows[i][0] for i in range(0, len(rows), step)][:50],
        "terms": TERMS,
        "form": {"full_name": "  Perf Writer  ", "email": "perf.writer@example.test", "gender": "Female",
                 "dob": "2001-02-03", "uuid": "0b6c0d3e-4f4a-4c1e-9a8e-3c9f6a2d1b7e", "is_public": "true"},
    }
    out = Path(os.path.expanduser(args.out))
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(data, ensure_ascii=False))
    print(f"wrote {out}: {len(rows)} board rows, {len(firsts)} college links")


def timed(fn, budget_s: float = 0.05, batches: int = 11) -> dict:
    """Median seconds per call over `batches` batches sized to about `budget_s` each."""
    fn()
    t0 = time.perf_counter()
    fn()
    one = max(time.perf_counter() - t0, 1e-9)
    iters = max(1, int(budget_s / one))
    per_call = []
    for _ in range(batches):
        t0 = time.perf_counter()
        for _ in range(iters):
            fn()
        per_call.append((time.perf_counter() - t0) / iters)
    return {"ns_per_call": round(statistics.median(per_call) * 1e9, 1),
            "min_ns": round(min(per_call) * 1e9, 1), "iters": iters, "batches": batches}


def run(args: argparse.Namespace) -> None:
    os.environ.setdefault("DATABASE_NAME", args.db)
    os.environ.update({"DEBUG": "False", "ALLOWED_HOSTS": "*", "REDIS_HOST": "127.0.0.1", "REDIS_PORT": "6390",
                       "SYSTEM_ADMIN_ID": "00000000-0000-4000-8000-000000000001",
                       "FROM_MAIL": "bench@example.test", "MEDIA_GRANT_KEY_ID": "bench",
                       "MEDIA_GRANT_PRIVATE_KEY": "bench", "MEDIA_PUBLIC_BASE_URL": "http://media.invalid",
                       "MEDIA_SERVICE_SECRET": "bench", "MEDIA_WORKER_URL": "http://media-worker.invalid",
                       "R2_PUBLIC_BASE_URL": "http://r2.invalid"})
    os.environ.setdefault("DJANGO_SETTINGS_MODULE", "mulearnbackend.settings")
    os.chdir(BACKEND)
    sys.path.insert(0, str(BACKEND))
    import django

    django.setup()
    import jwt
    from django.contrib.auth.hashers import check_password
    from django.core.paginator import Paginator
    from rest_framework import serializers
    from rest_framework.renderers import JSONRenderer

    from api.leaderboard.boards import ranked_rows, student_profile_rank
    from db.user import User
    from utils.permission import _bearer_token, _check_main_claims
    from utils.response import CustomResponse
    from utils.utils import CommonUtils

    data = json.loads(Path(os.path.expanduser(args.data)).read_text())
    rows = [{"id": r[0], "muid": r[1], "full_name": r[2], "total_karma": r[3]} for r in data["rows"]]
    firsts: dict[str, str] = {}
    for uid, title in data["firsts"]:
        firsts.setdefault(uid, title)
    ranked = ranked_rows(rows)
    top20 = [{"full_name": r["full_name"], "muid": r["muid"], "total_karma": r["total_karma"],
              "institution": firsts.get(r["id"]), "profile_pic": None} for r in rows[:20]]
    header = f"Bearer {data['token']}".encode()
    form = data["form"]
    fields = {"char": serializers.CharField(max_length=150), "email": serializers.EmailField(max_length=200),
              "choice": serializers.ChoiceField(choices=["Male", "Female", "Others"]),
              "date": serializers.DateField(), "uuid": serializers.UUIDField(), "bool": serializers.BooleanField()}
    names = [r["full_name"] for r in rows]

    class Req:  # what CommonUtils._paginate_list reads from a DRF request
        def __init__(self, params: dict) -> None:
            self.query_params = params

    def token_verify():
        payload = jwt.decode(_bearer_token(header), data["key"], algorithms=["HS256"])
        return _check_main_claims(payload)

    def form_validate():
        return (fields["char"].run_validation(form["full_name"]), fields["email"].run_validation(form["email"]),
                fields["choice"].run_validation(form["gender"]), fields["date"].run_validation(form["dob"]),
                fields["uuid"].run_validation(form["uuid"]), fields["bool"].run_validation(form["is_public"]))

    def page_window():
        page = Paginator(range(len(rows)), 20).page(37)
        return {"count": page.paginator.count, "totalPages": page.paginator.num_pages, "isNext": page.has_next(),
                "isPrev": page.has_previous(), "nextPage": page.next_page_number() if page.has_next() else None}

    search_i = [0]

    def board_search():
        search_i[0] = (search_i[0] + 1) % len(data["terms"])
        return CommonUtils._paginate_list(ranked, Req({"search": data["terms"][search_i[0]], "perPage": "20"}),
                                          ["full_name", "muid"], {}, True)

    users = list(User.objects.filter(id__in=data["rank_users"]))
    rank_i = [0]

    def profile_rank():
        rank_i[0] = (rank_i[0] + 1) % len(users)
        return student_profile_rank(users[rank_i[0]])

    cases = {
        "token_verify": token_verify,
        "password_check": lambda: check_password(data["password"], data["encoded"]),
        "form_validate": form_validate,
        "page_window": page_window,
        "search_fold": lambda: [n.casefold() for n in names[:1000]],
        "board_build": lambda: ranked_rows(rows),
        "board_page": lambda: CommonUtils._paginate_list(ranked, Req({"pageIndex": "37", "perPage": "20"}),
                                                         ["full_name", "muid"], {}, True),
        "board_search": board_search,
        "envelope_top20": lambda: JSONRenderer().render(CustomResponse(response=top20).get_success_response().data),
        "profile_rank": profile_rank,
    }
    only = set(args.only.split(",")) if args.only else None
    results = {}
    for name, fn in cases.items():
        if only and name not in only:
            continue
        budget = 0.5 if name in ("password_check", "board_build", "board_search", "board_page") else 0.05
        results[name] = timed(fn, budget, 5 if name == "password_check" else 11)
        print(f"{name:<16} {results[name]['ns_per_call']:>16,.1f} ns/call", flush=True)
    out = {"side": "django", "python": sys.version.split()[0], "django": django.get_version(),
           "rows": len(rows), "at": time.strftime("%Y-%m-%dT%H:%M:%S%z"), "cases": results}
    Path(args.out).write_text(json.dumps(out, indent=1))
    print(f"-> {args.out}")


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("prepare")
    p.add_argument("--db", default="mu_parity_perf")
    p.add_argument("--out", default="~/.cache/mulearn-rs/microbench_data.json")
    r = sub.add_parser("run")
    r.add_argument("--data", default="~/.cache/mulearn-rs/microbench_data.json")
    r.add_argument("--db", default="mu_parity_perf")
    r.add_argument("--only")
    r.add_argument("--out", default=str(HERE.parent / "bench/results/micro_py.json"))
    args = ap.parse_args()
    {"prepare": prepare, "run": run}[args.cmd](args)


if __name__ == "__main__":
    main()
