"""INTENDED rules for wave 5a's admin areas: `dm:` (dynamic management, `b_grants`), `tr:` (task reports,
`b_reports`) and `dd:` (the Discord moderator pages, `b_discord`). Each rule explains the WHOLE request and checks the
data behind it: the grants, reports or karma rows a copy holds, or the rows and audit rows a write changed. The code
is the bug number.

- `W5-DYN-1` no grant names a role every learner holds: Rust's 400 names the Student role the body sent, Rust
  changed no row, and Django's change is that one grant naming Student (a new grant, or the re-pointed one).
- `W5-DYN-2` the dropdowns need `capability.manage`: a learner with no grant and no staff role gets Rust's 403 and
  Django's list.
- `W5-DYN-4` a re-point of an unknown grant: Django fails, Rust says "Invalid Dynamic Role" (or User), no row
  changed, and neither copy holds that id.
- `W5-DYN-7` grants are listed by role title, then id: the same types, each with the same role titles, in Rust's
  list in title order.
- `W5-DYN-8` re-point and revoke write audit rows: both changed the same grant rows; Rust's one audit row is
  `CAPABILITY_UPDATE` (a PATCH) or `CAPABILITY_REVOKE` (a DELETE) for the path's grant, with the grant before and
  after.
- `W5-DYN-9` a create answers the role or user id (and, `W5-DYN-8`, writes an audit row): Django's
  `Role object (<id>)` or `User object (<id>)` and Rust's `<id>` name the same row, the one the body names, and
  Rust's one `CAPABILITY_GRANT` row holds the new grant.
- `W5-TRP-2` the list: Django fails; Rust lists each report the copy holds (status filter applied) with the
  reporter's and offender's full names and DRF datetimes.
- `W5-TRP-4` a status is one of three values and each change writes an audit row: both changed the same report
  row and Rust's one `TASK_REPORT_STATUS` row holds the status before and after; a fourth value is Rust's 400 while
  Django stored it.
- `W5-DMO-1` `?date=` counts that UTC day: each server's counts are the copy's pending rows of the whole day (Rust)
  and of its first instant alone (Django); a date Rust cannot read is its 400 and Django's failure.
- `W5-DMO-3` the leaderboard ignores `search`: Django lists no one (no approver's name holds the search); Rust's
  count is every approver account.
- `W5-DMO-4` the leaderboard groups by approver account: Rust's rows summed per name are Django's rows, Rust's
  count is the copy's approver accounts and Django's its approver names.
"""

from __future__ import annotations

import collections
import datetime as dt
import re
from urllib.parse import parse_qs, urlsplit

from ..core import sql
from ..wave4.rules_answers import django_failed, envelope_only, ok, only, says
from .b_rules_common import NO_ROLE, changes, only_audits, scalar, split

LEARNER_ROLE = "'Student' is held by every learner and cannot hold a capability."
BAD_DATE = "Date has wrong format. Use one of these formats instead: YYYY-MM-DD."
NOT_A_CHOICE = '"{}" is not a valid choice.'
STATUSES = ("PENDING", "RESOLVED", "REJECTED")


def query(req: dict) -> dict:
    """The request's query string, last value of each name."""
    return {k: v[-1] for k, v in parse_qs(urlsplit(req["path"]).query).items()}


def last_id(req: dict) -> str:
    return urlsplit(req["path"]).path.rstrip("/").rsplit("/", 1)[-1].lower()


def no_rows(diffs: list[dict]) -> bool:
    return not any(d["path"].startswith("<rows:") for d in diffs)


def rest_of(change: dict) -> dict:
    """A row change without its audit rows."""
    return split(change)[1]


# ---- dm: dynamic management -------------------------------------------------------------------------------------

def r_learner_role(req, dj, rs, diffs, ctx):
    m = re.fullmatch(r"dm:w role (create|patch) learner role", req["name"])
    if not m:
        return None
    field = "role" if m.group(1) == "create" else "new_role"
    fx = req["meta"]["fx"]
    dj_rows, rs_rows = changes(diffs, "dm")
    added = rest_of(dj_rows)["added"]
    removed = rest_of(dj_rows)["removed"]
    fine = (req["body"].get(field) == fx["student"] and dj["status"] == 200 and rs["status"] == 400
            and rs["json"].get("message", {}).get(field) == [LEARNER_ROLE]
            and not rs_rows["added"] and not rs_rows["removed"]
            and len(added) == 1 and added[0][2] == "Student"
            and [r[3] for r in removed] == ([] if field == "role" else [added[0][3]])
            and only(diffs, ".status", ".hasError", ".statusCode", ".message", ".response"))
    return "no grant may name the role every learner holds" if fine else None


def r_dropdown(req, dj, rs, diffs, ctx):
    if req["name"] not in ("dm:r types learner", "dm:r roles learner"):
        return None
    uid = req["meta"]["user"]
    db = ctx["args"].rs_db
    grants = sql(db, "SELECT COUNT(*) FROM dynamic_user WHERE user_id = %s", uid)[0][0]
    staff = sql(db, """SELECT COUNT(*) FROM user_role_link l JOIN role r ON r.id = l.role_id
                       WHERE l.user_id = %s AND r.title NOT IN ('Student', 'Mulearner')""", uid)[0][0]
    listed = ok(dj)
    fine = (isinstance(listed, list) and listed and says(rs, 403, NO_ROLE) and envelope_only(diffs)
            and grants == "0" and staff == "0")
    return "the dropdowns need capability.manage" if fine else None


def r_unknown(req, dj, rs, diffs, ctx):
    m = re.fullmatch(r"dm:w (role|user) patch unknown", req["name"])
    if not m:
        return None
    gid = last_id(req)
    held = sql(ctx["args"].rs_db, f"SELECT COUNT(*) FROM dynamic_{m.group(1)} WHERE id = %s", gid)[0][0]
    held_dj = sql(ctx["args"].dj_db, f"SELECT COUNT(*) FROM dynamic_{m.group(1)} WHERE id = %s", gid)[0][0]
    fine = (django_failed(dj) and says(rs, 400, f"Invalid Dynamic {m.group(1).title()}") and envelope_only(diffs)
            and no_rows(diffs) and held == "0" and held_dj == "0")
    return "a re-point of an unknown grant is a 400" if fine else None


ROLE_TITLE = re.compile(r"\.response\.data\[\d+\]\.roles\[\d+\]\.role")


def r_order(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("dm:w role ") or req["method"] != "GET":
        return None
    if not diffs or not no_rows(diffs) or not all(ROLE_TITLE.fullmatch(d["path"]) for d in diffs):
        return None
    a, b = (ok(dj) or {}).get("data"), (ok(rs) or {}).get("data")
    if not isinstance(a, list) or not isinstance(b, list) or len(a) != len(b):
        return None
    for x, y in zip(a, b):
        mine = [r["role"] for r in y["roles"]]
        if x["type"] != y["type"] or sorted(r["role"] for r in x["roles"]) != sorted(mine) \
                or mine != sorted(mine, key=str.casefold):
            return None
    return "Rust lists a type's roles by title"


def person(db: str, uid: str) -> str | None:
    return scalar(db, "SELECT muid FROM user WHERE id = %s", uid)


def r_created(req, dj, rs, diffs, ctx):
    m = re.fullmatch(r"dm:w (role|user) create( path| email)?", req["name"])
    if not m:
        return None
    kind = m.group(1)
    sent, mine, theirs = req["body"], (ok(rs) or {}).get(kind), (ok(dj) or {}).get(kind)
    audits = only_audits(diffs, "dm")
    grant = rest_of(changes(diffs, "dm")[1])["added"]
    if not mine or audits is None or len(audits) != 1 or len(grant) != 1 or not only(diffs, f".response.{kind}"):
        return None
    db = ctx["args"].rs_db
    a, g = audits[0], grant[0]
    if kind == "role":
        title = scalar(db, "SELECT title FROM role WHERE id = %s", mine)
        fine = (title is not None and mine == sent["role"] and theirs == f"Role object ({mine})" and g[1:3] == [sent["type"], title]
                and a["new"] == {"role": mine, "type": sent["type"], "title": title})
    else:
        who = (sql(db, "SELECT muid, email FROM user WHERE id = %s", mine) or [[None, None]])[0]
        fine = (sent["user"] in who and theirs == f"User object ({mine})" and g[1:3] == [sent["type"], who[0]]
                and a["subject"] == mine and a["new"] == {"type": sent["type"], "user_id": mine})
    fine = fine and a["action"] == "CAPABILITY_GRANT" and a["entity"] == f"dynamic_{kind}" and a["old"] is None
    return "a create answers the id and writes an audit row" if fine else None


def r_changed(req, dj, rs, diffs, ctx):
    m = re.fullmatch(r"dm:w (role|user) (patch|delete)( update path| email| taken)?", req["name"])
    if not m or not no_body(diffs):
        return None
    kind, op = m.group(1), m.group(2)
    audits = only_audits(diffs, "dm")
    change = rest_of(changes(diffs, "dm")[1])
    if audits is None or len(audits) != 1 or len(change["removed"]) != 1:
        return None
    a, gone, came = audits[0], change["removed"][0], change["added"]
    db = ctx["args"].rs_db

    def same(row, data):
        if data is None or row is None:
            return data is None and row is None
        named = data.get("title") if kind == "role" else person(db, data.get("user_id", ""))
        return [row[1], row[2]] == [data.get("type"), named]
    fine = (a["action"] == ("CAPABILITY_UPDATE" if op == "patch" else "CAPABILITY_REVOKE")
            and a["entity"] == f"dynamic_{kind}" and a["entity_id"] == last_id(req)
            and same(gone, a["old"]) and same(came[0] if came else None, a["new"])
            and len(came) == (1 if op == "patch" else 0))
    return "re-point and revoke write an audit row" if fine else None


def no_body(diffs: list[dict]) -> bool:
    """Every difference is a row difference (the two answers match)."""
    return all(d["path"].startswith("<rows:") for d in diffs)


# ---- tr: task reports ---------------------------------------------------------------------------------------------

REPORTS = """SELECT t.id, ru.full_name, ou.full_name, t.message_id, t.reason, t.proof_link, t.status, t.created_at,
             t.updated_at FROM task_report t JOIN user ru ON ru.id = t.reporter_id JOIN user ou ON ou.id = t.offender_id"""


def drf(ts: str) -> str:
    """A MySQL datetime as DRF writes it (UTC, `Z`)."""
    return ts.replace(" ", "T") + "Z"


def r_listed(req, dj, rs, diffs, ctx):
    if req["name"] not in ("tr:w list", "tr:w list resolved", "tr:w list after"):
        return None
    status = query(req).get("status")
    rows = sql(ctx["args"].rs_db, REPORTS + (" WHERE t.status = %s" if status else ""), *([status] if status else []))
    want = {r[0]: {"reporter": r[1], "offender": r[2], "message_id": r[3], "reason": r[4],
                   "proof_link": None if r[5] == "NULL" else r[5], "status": r[6], "created_at": drf(r[7]),
                   "updated_at": drf(r[8])} for r in rows}
    got = ok(rs)
    if not django_failed(dj) or not isinstance(got, list) or not no_rows(diffs):
        return None
    mine = {g["id"]: {k: v for k, v in g.items() if k != "id"} for g in got}
    return "Rust lists the reports Django failed on" if mine == want and len(got) == len(rows) else None


def r_status(req, dj, rs, diffs, ctx):
    m = re.fullmatch(r"tr:w put( fellow| same| empty| other status)?", req["name"])
    if not m:
        return None
    rid = last_id(req)
    if m.group(1) == " other status":
        value = req["body"]["status"]
        dj_rows, rs_rows = changes(diffs, "tr")
        came = rest_of(dj_rows)["added"]
        fine = (value not in STATUSES and dj["status"] == 200 and rs["status"] == 400
                and rs["json"].get("message", {}).get("status") == [NOT_A_CHOICE.format(value)]
                and not rs_rows["added"] and not rs_rows["removed"] and len(came) == 1 and came[0][2] == value
                and only(diffs, ".status", ".hasError", ".statusCode", ".message", ".response"))
        return "a status is one of three values" if fine else None
    audits = only_audits(diffs, "tr")
    change = rest_of(changes(diffs, "tr")[1])
    if not no_body(diffs) or audits is None or len(audits) != 1 or len(change["added"]) != 1 \
            or len(change["removed"]) != 1:
        return None
    a = audits[0]
    fine = (a["action"] == "TASK_REPORT_STATUS" and a["entity"] == "task_report" and a["entity_id"] == rid
            and a["old"] == {"status": change["removed"][0][2]} and a["new"] == {"status": change["added"][0][2]})
    return "each status change writes an audit row" if fine else None


# ---- dd: the Discord moderator pages ------------------------------------------------------------------------------

PENDING = """SELECT COUNT(CASE WHEN peer_approved = 0 THEN 1 END), COUNT(CASE WHEN appraiser_approved = 0 THEN 1 END)
             FROM karma_activity_log WHERE """


def r_day(req, dj, rs, diffs, ctx):
    if not req["name"].startswith(("dd:r pendingcounts", "dd:w pendingcounts")):
        return None
    raw = query(req).get("date", "")
    if not re.fullmatch(r"\d{4}-\d{2}-\d{2}", raw):
        fine = (raw != "" and django_failed(dj) and says(rs, 400, BAD_DATE) and envelope_only(diffs))
        return "an unreadable date is a 400" if fine else None
    day = dt.date.fromisoformat(raw)
    args = ctx["args"]
    first = sql(args.dj_db, PENDING + "created_at = %s", f"{day} 00:00:00")[0]
    whole = sql(args.rs_db, PENDING + "created_at >= %s AND created_at < %s", f"{day} 00:00:00",
                f"{day + dt.timedelta(days=1)} 00:00:00")[0]
    a, b = ok(dj) or {}, ok(rs) or {}
    fine = (only(diffs, ".response.peer_pending", ".response.appraise_pending")
            and [str(a.get("peer_pending")), str(a.get("appraise_pending"))] == first
            and [str(b.get("peer_pending")), str(b.get("appraise_pending"))] == whole)
    return "?date= counts the whole UTC day" if fine else None


def approvers(db: str, col: str, what: str) -> int:
    return int(sql(db, f"""SELECT COUNT(DISTINCT {what}) FROM karma_activity_log k JOIN user u ON u.id = k.{col}
                           WHERE k.{col} IS NOT NULL AND k.{col} <> ''""")[0][0])


def column(req: dict) -> str:
    return "appraiser_approved_by" if query(req).get("option") == "appraiser" else "peer_approved_by"


def r_leaders(req, dj, rs, diffs, ctx):
    if not req["name"].startswith(("dd:r leaderboard", "dd:w leaderboard")) or "search" in query(req):
        return None
    a, b = ok(dj), ok(rs)
    if not a or not b or not only(diffs, ".response.data", ".response.pagination") or not no_rows(diffs):
        return None
    summed = collections.Counter()
    for r in b["data"]:
        summed[r["name"]] += r["count"]
    col, args = column(req), ctx["args"]
    fine = (summed == collections.Counter({r["name"]: r["count"] for r in a["data"]})
            and len({r["muid"] for r in b["data"]}) == len(b["data"])
            and b["pagination"]["count"] == approvers(args.rs_db, col, f"k.{col}")
            and a["pagination"]["count"] == approvers(args.dj_db, col, "u.full_name"))
    return "the leaderboard groups by approver account" if fine else None


def r_search(req, dj, rs, diffs, ctx):
    if not req["name"].startswith(("dd:r leaderboard", "dd:w leaderboard")) or "search" not in query(req):
        return None
    term, col, args = query(req)["search"], column(req), ctx["args"]
    a, b = ok(dj), ok(rs)
    if not a or not b or not only(diffs, ".response.data", ".response.pagination") or not no_rows(diffs):
        return None
    matching = sql(args.dj_db, f"""SELECT COUNT(*) FROM karma_activity_log k JOIN user u ON u.id = k.{col}
                                   WHERE u.full_name LIKE %s OR u.muid LIKE %s""", f"%{term}%", f"%{term}%")[0][0]
    fine = (a["data"] == [] and a["pagination"]["count"] == 0 and matching == "0"
            and b["pagination"]["count"] == approvers(args.rs_db, col, f"k.{col}") and b["data"]
            and all(term.lower() not in r["name"].lower() for r in b["data"]))
    return "the leaderboard ignores search" if fine else None


RULES = (("W5-DYN-1", r_learner_role), ("W5-DYN-2", r_dropdown), ("W5-DYN-4", r_unknown), ("W5-DYN-7", r_order),
         ("W5-DYN-9", r_created), ("W5-DYN-8", r_changed), ("W5-TRP-2", r_listed), ("W5-TRP-4", r_status),
         ("W5-DMO-1", r_day), ("W5-DMO-4", r_leaders), ("W5-DMO-3", r_search))
