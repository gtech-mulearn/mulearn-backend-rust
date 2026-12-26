"""Wave 5a `tr:`: task reports (Django `api/dashboard/task_report/`, Rust `admin::task_report`) under
`/api/v1/dashboard/task-report/`: the list (with `?status=`) and a status change.

The parity seed holds no report, so the read phase sends the empty lists, the access refusals and the 3 method/path
pairs Django routes but always fails on. `setup_tr` grants Fellow to one of the seed's people and adds three reports
with fixed ids (`W5B<seed>` reasons and message ids) between two others of them. The write phase lists them (Django
fails on any row, W5-TRP-2), changes their status as the Admin and the Fellow, and sends a status outside the three
and an unknown report; its row check reads the reports' status and editor and the status audit rows. The last
request removes the reports and the grant.
"""

from __future__ import annotations

from ..core import sql
from .b_common import (DASH, WHEN, adder, admin, audits, broken, fixed, forget, insert, keep_rust, mark, people, quoted,
                       role_link, staff_roles)

TR = DASH + "task-report/"
ACTIONS = ("TASK_REPORT_STATUS",)
# key -> (status, proof link, created at)
REPORTS = {"open": ("PENDING", "https://proof.parity.example/1", "2026-12-10 10:00:00"),
           "done": ("RESOLVED", None, "2026-12-11 11:30:00"),
           "late": ("PENDING", "https://proof.parity.example/3", "2026-12-12 12:45:00")}


def tr_read_fixtures(db: str, seed: int) -> dict:
    return {"admin": admin(db), "learner": people(db, "tr", seed, 1)[0]}


def tr_read_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "tr:", TR, fx, seed)
    add("r list", "GET", "", "admin")
    add("r list status", "GET", "?status=PENDING", "admin")
    add("r list learner", "GET", "", "learner")
    add("r list anon", "GET", "")
    add("r put learner", "PUT", f"{fixed(seed, 'tr', 'no-report')}/", "learner", {"status": "RESOLVED"})
    nope = fixed(seed, "tr", "no-report")
    broken(add, [("PUT", "", "list"), ("GET", f"{nope}/", "report"),
                 ("GET", "group-by-reporter/", "group-by-reporter")], "admin")  # W5-TRP-1, W5-TRP-3
    return reqs


def tr_write_fixtures(db: str, seed: int) -> dict:
    p = people(db, "tr", seed, 4)
    return {"admin": admin(db), "learner": p[0], "fellow": p[1], "reporter": p[2], "offender": p[3],
            "ids": {k: fixed(seed, "tr", f"report-{k}") for k in REPORTS}}


def setup_tr(args, fx: dict, seed: int) -> None:
    staff_roles(args, fx["admin"][0])
    role_link(args, seed, "tr", "fellow", fx["fellow"][0], "Fellow")
    rep, off = fx["reporter"][0], fx["offender"][0]
    for n, (key, (status, proof, at)) in enumerate(REPORTS.items()):
        insert(args, "task_report", {"id": fx["ids"][key], "reporter_id": rep, "offender_id": off,
                                     "message_id": f"{mark(seed)}-msg-{n}", "reason": f"{mark(seed)} {key} reason",
                                     "proof_link": proof, "status": status, "created_by": rep, "created_at": at,
                                     "updated_by": rep, "updated_at": at})


def tr_write_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "tr:", TR, fx, seed, check=("tr",))
    ids = fx["ids"]
    add("w list", "GET", "", "admin")  # W5-TRP-2
    add("w list resolved", "GET", "?status=RESOLVED", "fellow")
    add("w list none", "GET", "?status=ESCALATED", "admin")
    add("w put", "PUT", f"{ids['open']}/", "admin", {"status": "RESOLVED"})  # W5-TRP-4
    add("w put fellow", "PUT", f"{ids['late']}/", "fellow", {"status": "REJECTED", "updated_by": "someone"})
    add("w put same", "PUT", f"{ids['done']}/", "admin", {"status": "RESOLVED"})
    add("w put other status", "PUT", f"{ids['done']}/", "admin", {"status": "ESCALATED"})
    add("w put empty", "PUT", f"{ids['late']}/", "admin", {})
    add("w put unknown", "PUT", f"{fixed(seed, 'tr', 'no-report')}/", "admin", {"status": "RESOLVED"})
    add("w put learner", "PUT", f"{ids['open']}/", "learner", {"status": "PENDING"})
    add("w list after", "GET", "", "fellow")
    keep_rust(reqs, "w put other status", "task_report", f"t.id = '{ids['done']}'")  # W5-TRP-4
    reqs[-1]["after"] = lambda args: forget_tr(args, fx, seed)
    return reqs


def tr_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    """The seed's reports (status and editor) and the status audit rows of the Admin and the Fellow."""
    fx = meta["fx"]
    keys = {v: k for k, v in fx["ids"].items()}
    rows = sql(db, f"SELECT id, status, updated_by FROM task_report WHERE id IN ({quoted(fx['ids'].values())})")
    return [["report", keys[i], s, by] for i, s, by in rows] + audits(db, [fx["admin"][0], fx["fellow"][0]], ACTIONS)


def forget_tr(args, fx: dict, seed: int) -> None:
    forget(args, f"DELETE FROM task_report WHERE id IN ({quoted(fx['ids'].values())})",
           f"DELETE FROM user_role_link WHERE id = '{fixed(seed, 'tr', 'role-fellow')}'")


assert WHEN  # the setup's rows carry their own times (REPORTS)
