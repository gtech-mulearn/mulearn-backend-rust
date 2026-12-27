"""INTENDED rules for wave 4c's `in:` requests (the intern's own workspace), and the 405 rules `im:` shares.

Each rule explains the WHOLE request and checks the data behind the answer (docs/adr/0009); the code is the bug
number. The write phase's rows are gone after the run (`interns_setup.forget_world`), so the rules recompute
Rust's answer from the setup's own tables (`interns_self.MEMBERS`, `TASKS`, `LEAVES`), the request bodies and the
`in` row deltas. Setup days are offsets from the run's UTC day: today, or yesterday for a replay the day after.
- `W4-INT-11` a method/path pair Django always fails on with a 500 answers 405; nothing changes (`in` and `im`).
- `W4-INT-12` a pair Django always refuses with a 400 answers 405; nothing changes (`in` and `im`).
- `W4-INT-16` a bad minutes `?date=` is Rust's 400 (Django: 500).
- `W4-INT-4` a minutes list holds only the minutes in the caller's scope (their working team's name; every minute
  for an Admin), and a minute outside it answers "Guild minute not found.".
- `W4-INT-28` a minutes write is checked against the active team names in the caller's write scope (the Lead's
  team; every active team for an Admin): a Lead writes under their team's name (Django: legacy guild names only),
  not under another team's or a legacy name, and updates or deletes only minutes in scope.
- `W4-INT-3` a task's `output_link` must be an absolute http or https URL of at most 500 characters; nothing changes.
- `W4-INT-6` the new leave's `duration_days` is `end - start + 1`, whatever the body sent; every other row matches.
- `W4-INT-13` a timesheet task entry takes only the statuses an intern may set; nothing changes.
- `W4-INT-15` a task status change stamps `updated_by` with the caller; every other column and row matches Django's.
- `W4-INT-29` `task: null` on a timesheet edit clears the entry's tasks and sets them back to NOT_STARTED, with the
  edit's audit row (Django: 500).
- `W4-INT-18` the overview counts the caller's team (current members holding a member role), shows the
  membership's join date and counts the verified tasks of the current team.
- `W4-INT-20` the monthly prefill's `leave_days` counts approved leave in the period and leaves WFH out.
The other `im:` rules are in `rules_interns_manage`; the rules for callers with real memberships (the dev clone's
Admin) in `rules_interns_live`.
"""

from __future__ import annotations

import datetime as dt
import json
import re
from urllib.parse import parse_qs, urlparse

from ..core import sql
from .c_common import mark, utc_today
from .interns_self import GUILDS, LEAVES, MEMBERS, NAMES, TASKS
from .rules_answers import NOT_ALLOWED, body, delta, django_failed, envelope_only, general, ok, says, unchanged
from .rules_interns_live import RULES as LIVE_RULES

NOT_FOUND = "Guild minute not found."
BAD_DATE = "date must be a date in YYYY-MM-DD format."
BAD_LINK = "output_link must be an absolute http or https URL of at most 500 characters."
INTERN_EDITABLE = ("IN_PROGRESS", "COMPLETED", "ON_HOLD", "WAITING_FOR_REVIEW")  # interns::model
CHOICE = '"{}" is not a valid choice.'
UUID = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")
# Titles (after "<mark> in ") of the `in` minutes writes Django made and Rust refused, and of the one Rust made
# and Django refused (W4-INT-28): they move the lists that follow.
RUST_REFUSED, RUST_ONLY = ("sync other", "sync moved", "sync legacy"), ("sync team",)
# The `405 <METHOD> <shape>` pairs (c_common.broken) Django always fails on (500) or refuses (400).
FAILS = {"in": {("PATCH", "timesheets/"), ("POST", "timesheets/{id}/"), ("POST", "leave/{id}/"),
                ("POST", "leave/{id}/cancel/"), ("PUT", "minutes/"), ("DELETE", "minutes/"), ("POST", "minutes/{id}/")},
         "im": {("POST", "tasks/{id}/"), ("PATCH", "tasks/"), ("DELETE", "tasks/")}}
REFUSES = {"in": {("PATCH", "monthly-reviews/"), ("POST", "monthly-reviews/{id}/"), ("PATCH", "leave/")},
           "im": {("POST", "interns/{id}/"), ("PATCH", "interns/"), ("DELETE", "interns/"), ("POST", "teams/{id}/"),
                  ("PATCH", "teams/"), ("DELETE", "teams/")}}


def who(req: dict) -> str | None:
    """The caller's key in the `in` fixtures (`admin` for the Admin)."""
    uid, f = req["meta"]["user"], req["meta"]["fx"]
    return next((k for k in (*NAMES, "admin") if isinstance(f.get(k), list) and f[k][0] == uid), None)


def run_days() -> list[dt.date]:
    """The run's UTC day: today, or yesterday for a replay the day after."""
    return [utc_today(), utc_today() - dt.timedelta(days=1)]


def opts(o: dict) -> dict:
    """`interns_setup.member` options with their defaults."""
    return {"status": "ACTIVE", "lead": False, "current": 1, "join": -60, "end": 60, "roles": True, **o}


def current(name: str) -> tuple[str, dict] | None:
    """The team and options of `name`'s current membership in `MEMBERS`."""
    return next(((t, opts(o)) for _, u, t, o in MEMBERS if u == name and opts(o)["current"]), None)


def working_team(name: str, lead: bool = False) -> str | None:
    """`member::working_team` (`lead_team` when `lead`): current, inside its tenure, not INACTIVE, holding the
    member role (the Lead role for `lead`)."""
    got = current(name)
    if not got:
        return None
    team, o = got
    return team if (o["join"] <= 0 <= o["end"] and o["status"] != "INACTIVE" and o["roles"]
                    and (o["lead"] or not lead)) else None


def scope(req: dict, ctx: dict, writes: bool = False) -> set[str] | None:
    """Rust's minutes scope (`minutes::scope`) as team names; None when an Admin reads (every minute)."""
    name = who(req)
    if name == "admin":
        return {r[0] for r in sql(ctx["args"].rs_db, "SELECT name FROM intern_teams WHERE is_active = 1")} \
            if writes else None
    team = working_team(name or "", lead=writes)
    return {req["meta"]["fx"]["names"][team]} if team else set()


def side_diffs(diffs: list[dict], *allowed: str) -> bool:
    """Some row or Discord difference other than `allowed` (`<rows:in>`, ...)."""
    return any(d["path"].startswith("<") and d["path"] not in allowed for d in diffs)


def parts(row: list) -> list[str]:
    return row[2].split("|")


def blank(change: dict, kind: str, col: int) -> dict:
    """A row change with column `col` of the `kind` rows left out."""
    def cut(r):
        p = parts(r)
        return [*r[:2], "|".join(p[:col] + p[col + 1:])] if r[0] == kind else r
    return {k: sorted(map(cut, change[k])) for k in ("added", "removed")}


def path_of(req: dict) -> str:
    return urlparse(req["path"]).path


# ---------------------------------------------------------------------------------------------------- 405s

def r_405(req, dj, rs, diffs, pairs: dict, refused: bool) -> str | None:
    name = req["name"][3:]
    if not name.startswith("405 ") or side_diffs(diffs):
        return None
    method, shape = name[4:].split(" ", 1)
    if (method, shape) not in pairs.get(req["name"][:2], set()) or method != req["method"]:
        return None
    django = dj["status"] == 400 and bool(general(dj)) and body(dj) == {} if refused else django_failed(dj)
    if django and says(rs, 405, NOT_ALLOWED.format(method)) and body(rs) == {} and envelope_only(diffs):
        return f"Django always {'refuses' if refused else 'fails on'} {method} {shape}; Rust answers 405"
    return None


def r_405_failed(req, dj, rs, diffs, ctx):
    return r_405(req, dj, rs, diffs, FAILS, False)


def r_405_refused(req, dj, rs, diffs, ctx):
    return r_405(req, dj, rs, diffs, REFUSES, True)


# ---------------------------------------------------------------------------------------------------- minutes

def r_bad_date(req, dj, rs, diffs, ctx):
    q = parse_qs(urlparse(req["path"]).query).get("date")
    if req["method"] != "GET" or not path_of(req).endswith("/intern/minutes/") or not q or side_diffs(diffs):
        return None
    try:
        dt.date.fromisoformat(q[-1])
        return None
    except ValueError:
        pass
    if django_failed(dj) and says(rs, 400, BAD_DATE) and body(rs) == {} and envelope_only(diffs):
        return f"?date={q[-1]} is no date: Rust's 400"
    return None


def same(a: dict, b: dict) -> bool:
    """One minute in both answers: every field but the id and times each server wrote for itself."""
    drop = ("created_at", "updated_at", "id")
    return {k: v for k, v in a.items() if k not in drop} == {k: v for k, v in b.items() if k not in drop}


def r_minutes_list(req, dj, rs, diffs, ctx):
    """Django lists every minute; Rust lists Django's minus those outside the scope and those Rust refused to
    make, plus the one Rust made and Django refused (when in scope)."""
    if req["method"] != "GET" or not req["path"].endswith("/intern/minutes/") or \
            not all(x["path"].startswith((".response.data", ".response.pagination.count")) for x in diffs):
        return None
    mine, d, r = scope(req, ctx), ok(dj), ok(rs)
    if mine is None or not (d and r) or d["pagination"]["count"] != len(d["data"]) or \
            r["pagination"]["count"] != len(r["data"]):
        return None
    m = mark(req["meta"]["seed"])
    refused, made = {f"{m} in {t}" for t in RUST_REFUSED}, {f"{m} in {t}" for t in RUST_ONLY}
    want = [x for x in d["data"] if x["guild"] in mine and x["title"] not in refused]
    kept = [x for x in r["data"] if x["title"] not in made]
    extra = [x for x in r["data"] if x["title"] in made]
    if len(kept) == len(want) and all(map(same, kept, want)) and all(x["guild"] in mine for x in extra) \
            and d["data"] != r["data"]:
        return f"the minutes of {sorted(mine) or 'no team'}: {len(r['data'])} of Django's {len(d['data'])}"
    return None


def r_minutes_one(req, dj, rs, diffs, ctx):
    if req["method"] != "GET" or "/intern/minutes/" not in req["path"] or req["path"].endswith("/minutes/") \
            or side_diffs(diffs):
        return None
    mine, got = scope(req, ctx), ok(dj)
    if mine is not None and got and got["guild"] not in mine and says(rs, 400, NOT_FOUND) and body(rs) == {} \
            and envelope_only(diffs):
        return f"a minute of {got['guild']!r} is outside the caller's scope {sorted(mine)}"
    return None


def min_row(b: dict, by: str) -> list[str]:
    """The `min` row a minutes write of body `b` by `by` leaves (interns_setup.ROWS)."""
    return ["min", b["title"], f"{b['guild']}|{b['date']}|{b['minutes'][:60]}|{by}|{by}"]


def r_minutes_write(req, dj, rs, diffs, ctx):
    b, by, got = req.get("body") or {}, req["meta"]["user"], delta(diffs, "in")
    if "/intern/minutes/" not in req["path"] or req["method"] not in ("POST", "PUT", "DELETE") or got is None \
            or side_diffs(diffs, "<rows:in>") or not envelope_only(diffs) or not isinstance(b, dict) or \
            (req["method"] == "POST" and not {"guild", "date", "title", "minutes"} <= set(b)):
        return None
    mine, (dch, rch) = scope(req, ctx, writes=True), got
    none = {"added": [], "removed": []}
    refusal = {"guild": [CHOICE.format(b.get("guild"))]}
    if req["method"] == "POST" and b["guild"] in mine and b["guild"] not in GUILDS and dj["status"] == 400 and \
            body(dj) == refusal and says(rs, 200, "Guild minutes uploaded successfully.") and \
            list(body(rs)) == ["id"] and UUID.fullmatch(str(body(rs)["id"])) and dch == none and \
            rch == {"added": [min_row(b, by)], "removed": []}:
        return f"a Lead writes under their team's name {b['guild']!r}; Django took legacy guild names only"
    if not unchanged(diffs, "in") or dj["status"] != 200:
        return None
    if req["method"] == "POST" and b["guild"] not in mine and rs["status"] == 400 and body(rs) == refusal and \
            general(rs) == [] and dch == {"added": [min_row(b, by)], "removed": []}:
        return f"{b['guild']!r} is no active team in the caller's write scope"
    old = [x for x in dch["removed"] if x[0] == "min"]
    if req["method"] in ("PUT", "DELETE") and len(old) == 1 and parts(old[0])[0] not in mine and \
            says(rs, 400, NOT_FOUND) and body(rs) == {}:
        return f"the minute of {parts(old[0])[0]!r} is outside the caller's write scope"
    return None


# ---------------------------------------------------------------------------------------------------- tasks, sheets

def r_output_link(req, dj, rs, diffs, ctx):
    link = (req.get("body") or {}).get("output_link")
    if req["method"] != "PATCH" or "/intern/tasks/" not in req["path"] or not isinstance(link, str) or \
            side_diffs(diffs, "<rows:in>"):
        return None
    u = urlparse(link)
    if u.scheme in ("http", "https") and u.netloc and len(link) <= 500:
        return None
    if says(rs, 400, BAD_LINK) and body(rs) == {} and unchanged(diffs, "in") and envelope_only(diffs) and \
            (dj["status"] == 200 or django_failed(dj)):
        return "Rust's output_link refusal; nothing changes"
    return None


def r_leave_days(req, dj, rs, diffs, ctx):
    got = delta(diffs, "in")
    if req["method"] != "POST" or not req["path"].endswith("/intern/leave/") or got is None or \
            {d["path"] for d in diffs} != {"<rows:in>"}:
        return None
    dch, rch = got
    new = [parts(r) for r in rch["added"] if r[0] == "leave"]
    if blank(dch, "leave", 4) != blank(rch, "leave", 4) or len(new) != 1 or rch["removed"]:
        return None
    start, end, days = dt.date.fromisoformat(new[0][2]), dt.date.fromisoformat(new[0][3]), int(new[0][4])
    sent = req["body"].get("duration_days")
    if days == (end - start).days + 1 != sent and [int(parts(r)[4]) for r in dch["added"] if r[0] == "leave"] == [sent]:
        return f"duration_days {days} from the dates (the body sent {sent})"
    return None


def r_task_stamp(req, dj, rs, diffs, ctx):
    got, me = delta(diffs, "in"), req["meta"]["user"]
    if got is None or {d["path"] for d in diffs} != {"<rows:in>"} or req["method"] not in ("POST", "PATCH"):
        return None
    dch, rch = got
    tasks = [r for r in rch["added"] if r[0] == "task"]
    before = {r[1]: parts(r)[4] for r in rch["removed"] if r[0] == "task"}
    if blank(dch, "task", 15) != blank(rch, "task", 15) or not tasks or len(before) != len(tasks):
        return None
    if all(parts(r)[15] == me and r[1] in before and before[r[1]] != parts(r)[4] for r in tasks):
        return f"{len(tasks)} task status change(s) stamped with the caller"
    return None


def r_task_null(req, dj, rs, diffs, ctx):
    b, got, me = req.get("body") or {}, delta(diffs, "in"), req["meta"]["user"]
    if req["method"] != "PATCH" or "/intern/timesheets/" not in req["path"] or b.get("task", 0) is not None or \
            got is None or side_diffs(diffs, "<rows:in>") or \
            not (django_failed(dj) and says(rs, 200, "Timesheet updated successfully.") and body(rs) == {}
                 and envelope_only(diffs)):
        return None
    dch, rch = got
    old, new = ([parts(r) for r in rch[k] if r[0] == "ts"] for k in ("removed", "added"))
    if dch != {"added": [], "removed": []} or len(old) != 1 or len(new) != 1:
        return None
    o, n = old[0], new[0]
    kept = (0, 1, 2, 3, 5, 6, 8, 9)  # all but the task, the edit reason and updated_by
    if n[4] != "-" or n[7] != b.get("edit_reason") or [o[i] for i in kept] != [n[i] for i in kept] or n[10] != me:
        return None
    entries = json.loads(o[4]) if o[4] not in ("-", "") else []
    was = {r[1]: parts(r) for r in rch["removed"] if r[0] == "task"}
    now = {r[1]: parts(r) for r in rch["added"] if r[0] == "task"}
    if len(was) != len(entries) or set(was) != set(now) or {e["title"] for e in entries if "title" in e} - set(was):
        return None
    reset = all(now[k][4] == "NOT_STARTED" and now[k][15] == me and now[k][:4] + now[k][5:15] == v[:4] + v[5:15]
                for k, v in was.items())
    sal = [r for r in rch["added"] if r[0] == "sal"]
    if reset and sal == [["sal", me, f"INTERN_TIMESHEET_EDIT|{me}|intern_daily_timesheet"]] and \
            len(rch["added"]) == 2 + len(now) and len(rch["removed"]) == 1 + len(was):
        return f"the entry's {len(was)} task(s) back to NOT_STARTED"
    return None


def r_entry_status(req, dj, rs, diffs, ctx):
    entries = (req.get("body") or {}).get("task") if req["method"] == "POST" else None
    if not req["path"].endswith("/intern/timesheets/") or not isinstance(entries, list) or \
            side_diffs(diffs, "<rows:in>"):
        return None
    bad = [e.get("status") for e in entries if e.get("status") not in INTERN_EDITABLE]
    want = [{"status": [CHOICE.format(e.get("status"))]} if e.get("status") not in INTERN_EDITABLE else {}
            for e in entries]
    got = delta(diffs, "in")
    if bad and rs["status"] == 400 and general(rs) == [] and body(rs) == {"task": want} and unchanged(diffs, "in") \
            and envelope_only(diffs) and dj["status"] == 200 and got is not None and got[0]["added"]:
        return f"an intern may not set {', '.join(bad)}"
    return None


# ---------------------------------------------------------------------------------------------------- overview

def r_overview(req, dj, rs, diffs, ctx):
    name = who(req)
    if not req["path"].endswith("/intern/overview/status/") or not (ok(dj) and ok(rs)) or not current(name or "") \
            or not {d["path"] for d in diffs} <= {".response.join_date", ".response.completed_tasks",
                                                   ".response.total_interns"}:
        return None
    team, o = current(name)
    r, f = ok(rs), req["meta"]["fx"]
    total = sum(1 for _, _, t, x in MEMBERS if t == team and opts(x)["current"] and opts(x)["roles"])
    done = sum(1 for _, u, t, _, x in TASKS if u == name and t == team and x.get("verified"))
    joined = {(d + dt.timedelta(days=o["join"])).isoformat() for d in run_days()}
    if r["total_interns"] == total and r["completed_tasks"] == done and r["join_date"] in joined \
            and r["team"]["id"] == f["team"][team]:
        return f"team {team}: {total} members, {done} verified task(s), joined {r['join_date']}"
    return None


def leave_days(name: str, day0: dt.date, start: dt.date, end: dt.date, wfh: bool) -> int:
    """Approved leave days of `name` (`LEAVES`, offsets from `day0`) inside [start, end]; WFH too when `wfh`."""
    n = 0
    for _, u, kind, a, b, status in LEAVES:
        if u == name and status == "APPROVED" and (wfh or kind != "WFH"):
            lo, hi = max(day0 + dt.timedelta(days=a), start), min(day0 + dt.timedelta(days=b), end)
            n += max(0, (hi - lo).days + 1)
    return n


def r_prefill_leave(req, dj, rs, diffs, ctx):
    name, d, r = who(req), ok(dj), ok(rs)
    if not req["path"].endswith("/monthly-reviews/prefill/") or [x["path"] for x in diffs] != [".response.leave_days"] \
            or not (d and r and name):
        return None
    start, end = dt.date.fromisoformat(r["period_start"]), dt.date.fromisoformat(r["period_end"])
    for day0 in run_days():
        ours, with_wfh = leave_days(name, day0, start, end, False), leave_days(name, day0, start, end, True)
        if r["leave_days"] == ours and d["leave_days"] == with_wfh > ours:
            return f"{with_wfh - ours} WFH day(s) are not leave"
    return None


RULES = (("W4-INT-11", r_405_failed), ("W4-INT-12", r_405_refused), ("W4-INT-16", r_bad_date),
         ("W4-INT-4", r_minutes_list), ("W4-INT-4", r_minutes_one), ("W4-INT-28", r_minutes_write),
         ("W4-INT-3", r_output_link), ("W4-INT-6", r_leave_days), ("W4-INT-15", r_task_stamp),
         ("W4-INT-29", r_task_null), ("W4-INT-13", r_entry_status), ("W4-INT-18", r_overview),
         ("W4-INT-20", r_prefill_leave)) + LIVE_RULES
