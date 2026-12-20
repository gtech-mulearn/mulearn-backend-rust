"""Wave 2 task rules: the task pages' intended differences (W2-TSK-2, 10, 19, 20; Q10) and the times
each server takes for itself.

Each rule checks the data behind the difference: it asks the database, or asks Django the question
whose answer Rust gives.
"""

from __future__ import annotations

import collections
import datetime as dt
import re
import urllib.parse

from ..core import call, canon, mint, norm, rust_fold, sql
from ..wave1.oracle import is_error
from .rules import NO_CHANGE, last, query, rows
from .rules_carried import lonely
from .tasks import T, TASK_CHECKS

REFS = ("channel", "ig", "organization", "level", "task-types")
OPEN = {f"{T}/{r}/" for r in REFS} | {f"{T}/list-task-type/"}
REVIEW_PAGE = "/dashboard/management/tasks/task-verification"
STATUSES = ("approved", "changes_requested", "pending", "rejected")
ROLE_REFUSAL = "You do not have the required role to access this page."
TIME = re.compile(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?(Z|\+00:00)")


def path_of(req: dict) -> str:
    return urllib.parse.urlsplit(req["path"]).path


def items(res: dict) -> list:
    r = res["json"].get("response") if isinstance(res["json"], dict) else None
    return r.get("data", []) if isinstance(r, dict) else (r if isinstance(r, list) else [])


def same_rows(a: list, b: list) -> bool:
    return collections.Counter(canon(norm(x)) for x in a) == collections.Counter(canon(norm(x)) for x in b)


def r_open_lists(req, dj, rs, diffs, ctx):
    """Q10: the task-type list and the reference lists are open to any logged-in user; Django allowed
    staff, Company, Mentor and IG or cluster leads. Rust answers what Django answers the Admin."""
    if req["method"] != "GET" or path_of(req) not in OPEN or not is_error(dj, 403, ROLE_REFUSAL) or rs["status"] != 200:
        return None
    admin = req["meta"]["fx"]["admin"]
    dj_admin = call(ctx["args"].django, {**req, "token": mint(admin[0], admin[1])})
    if dj_admin["status"] != 200:
        return None
    a, b = items(dj_admin), items(rs)
    if same_rows(a, b):
        return "answered as Django answers the Admin"
    # Rows a server made with an id of its own in an earlier seed (a group a create made) are in one copy.
    ids = lambda rows: {str(x.get("id")) for x in rows if isinstance(x, dict)}  # noqa: E731
    args = ctx["args"]
    drop = lonely(args.rs_db, args.dj_db, ids(b) - ids(a)) | lonely(args.dj_db, args.rs_db, ids(a) - ids(b))
    kept = lambda rows: [x for x in rows if not (isinstance(x, dict) and str(x.get("id")) in drop)]  # noqa: E731
    if drop and same_rows(kept(a), kept(b)):
        return f"answered as Django answers the Admin, but for {len(drop)} row(s) only one copy holds"
    return None


def folded(row: dict) -> tuple:
    return rust_fold(str(row.get("title", row.get("name", "")))), str(row.get("id"))


def r_ref_order(req, dj, rs, diffs, ctx):
    """W2-TSK-20: the reference lists come in a fixed order (name or title, then id); Django's had none."""
    if req["method"] != "GET" or path_of(req) not in OPEN - {f"{T}/list-task-type/"}:
        return None
    if dj["status"] != 200 or rs["status"] != 200 or not all(d["path"].startswith(".response[") for d in diffs):
        return None
    a, b = items(dj), items(rs)
    if same_rows(a, b) and b == sorted(b, key=folded):
        return "same rows, ordered by name then id"
    return None


def r_bad_status(req, dj, rs, diffs, ctx):
    """W2-TSK-19: an unknown `approval_status` is a 400; Django filtered on it and listed nothing."""
    if path_of(req) != f"{T}/pending/" or dj["status"] != 200:
        return None
    status = last(query(req), "approval_status")
    if status in (None, "") or status in STATUSES:
        return None
    text = "Invalid approval_status. Allowed: " + ", ".join(STATUSES) + "."
    if dj["json"]["response"]["tasks"] == [] and is_error(rs, 400, text):
        return f"{status!r} refused"
    return None


def last_action(ctx: dict, task_id: str) -> str | None:
    got = sql(ctx["args"].rs_db, """SELECT CAST(action_type AS CHAR) FROM system_action_log
                                    WHERE entity_name = 'task_list' AND entity_id = %s
                                    ORDER BY created_at DESC, action_type LIMIT 1""", task_id)
    return got[0][0] if got else None


def note_pair(ctx: dict, a: list, b: list) -> bool:
    """One reviewer note: same user and button, Rust's link to the review page; the title says
    "Resubmitted" in Rust only after a rejection or a change request (its log says TASK_RESUBMIT)."""
    if a[0] != b[0] or a[4] != b[4] or not a[3].startswith("/dashboard/tasks/pending/") or b[3] != REVIEW_PAGE:
        return False
    if a[1:3] == b[1:3]:
        return True
    task = a[3].rstrip("/").rsplit("/", 1)[-1]
    swapped = (a[1] == "IG Task Resubmitted" and b[1] == "New IG Task Pending"
               and b[2] == a[2].replace(" resubmitted '", " submitted '", 1))
    return swapped and last_action(ctx, task) == "TASK_UPDATE"


def r_review_notes(req, dj, rs, diffs, ctx):
    """W2-TSK-10: reviewer notes link to the verification page, and say "Resubmitted" only for a
    task that came back from a rejection or a change request."""
    notes = [d for d in diffs if d["path"] == "<rows:task_notes>"]
    if not notes or any(d["path"].startswith("<rows:") and d["path"] != "<rows:task_notes>" for d in diffs):
        return None
    rest = [d for d in diffs if not d["path"].startswith("<rows:")]
    if rest and not write_times(rest):
        return None
    a, b = notes[0]["dj"], notes[0]["rs"]
    if a["removed"] or b["removed"] or len(a["added"]) != len(b["added"]):
        return None
    if all(note_pair(ctx, x, y) for x, y in zip(sorted(a["added"]), sorted(b["added"]))):
        return "the note links to the review page"
    return None


def parse_time(text: str) -> dt.datetime:
    return dt.datetime.fromisoformat(text.replace("Z", "+00:00"))


def write_times(diffs: list[dict]) -> bool:
    """Every difference is a time of the write, in the same shape on both servers (fraction and
    zone), at most 3 s apart: each server reads its own clock."""
    for d in diffs:
        a, b = d["dj"], d["rs"]
        ma = TIME.fullmatch(a) if isinstance(a, str) else None
        mb = TIME.fullmatch(b) if isinstance(b, str) else None
        if not ma or not mb or (ma.group(1) is None) != (mb.group(1) is None) or ma.group(2) != mb.group(2):
            return False
        if abs((parse_time(a) - parse_time(b)).total_seconds()) > 3:
            return False
    return True


def r_write_time(req, dj, rs, diffs, ctx):
    """Not a change: the time each server took for the write."""
    if req["method"] == "GET" or dj["status"] != rs["status"] or any(d["path"].startswith("<") for d in diffs):
        return None
    return "the write's own time" if write_times(diffs) else None


def r_type_in_use(req, dj, rs, diffs, ctx):
    """W2-TSK-2: a task type in use is kept (400); Django deleted it with every task of that type."""
    m = re.fullmatch(re.escape(T) + r"/task-type/([^/]+)/", req["path"])
    if req["method"] != "DELETE" or not m or dj["status"] != 200:
        return None
    n = sql(ctx["args"].rs_db, "SELECT COUNT(*) FROM task_list WHERE type_id = %s", m.group(1))[0][0]
    text = f"This task type is in use (tasks: {n}) and cannot be deleted."
    if n != "0" and is_error(rs, 400, text) and all(rows(diffs, c)[1] == NO_CHANGE for c in TASK_CHECKS):
        return f"kept: {n} task(s) use it"
    return None


RULES = [("Q10", r_open_lists), ("W2-TSK-20", r_ref_order), ("W2-TSK-19", r_bad_status),
         ("W2-TSK-10", r_review_notes), ("W2-TSK-2", r_type_in_use), ("write-time", r_write_time)]
