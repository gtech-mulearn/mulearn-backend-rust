"""INTENDED rules for wave 4b's `cx:` write phase (companies part 2, `companies_more_writes`), written from the
2026-12-25 4b run 2 (b6179f8, seeds 1 and 2). Each rule explains the WHOLE request and checks the data behind the
answer: the `cx` row change of each server, the seed copy (`ctx["args"].dj_db`) or Rust's copy (`rs_db`, for the
role links Rust read). The area's last request removes the rows `setup_cx` made, so a replay reads only the seed.

- `W4-COM-19, -11, -23` a field Rust checks (`FIELDS`): Rust's 400 names the field and changes nothing; Django's 500,
  or its 200 that took the string `"false"` as true (W4-COM-11) or stored karma -5 (W4-COM-23).
- `W4-COM-24` (confidential notes): `w shortlist idle mentor`, `w task idle mentor`, `w task patch idle` (the setup's
  inactive company mentor); Rust's refusal changes nothing.
- `W4-COM-16` `w collab unknown target` (the org is not in the copy), `w respond rival` (the rival's newest College
  link is a seed one, so the setup campus is not theirs), `w incoming rival` (Rust lists nothing; Django every
  post to the campus), `w collab campus` (Rust tells the lead, not the rival), `w collab ig` (Rust tells the
  `<code> IGLead` holders of its copy, Django nobody).
- `W4-COM-17` `w sponsor own approved` (the group is alpha's, approved: Rust refuses, Django resets it to pending)
  and `w review string false` (so Rust has no pending request; Django approved its own).
- `W2-TSK-4` `w task deleted hashtag`: Rust names the deleted task that holds the hashtag.
- `W4-COM-35` `w review reject`: Rust also tells the owner. `W4-COM-34` `w task delete`: also inactive.
  `W4-COM-23` `w task usage count`: `usage_count` stays 1. `W4-COM-24` `w task mentor`: a draft.
- `W4-COM-24, W4-COM-25` the shortlist lists: Django's rows but the inactive mentor's, each the seed learner with no
  email. `W4-COM-22, W4-COM-25` `w directory co-admin` (the read phase's directory rule).
- `W4-COM-11, W4-COM-16` `w collab list after`: Django's rows but `co2` (the string-false claim) and `cr` (the
  rival's answer), which keep their setup state in Rust; every answer time is a whole second, as Django's
  `get_current_utc_time` writes it, a few seconds from Django's.
- `W4-COM-22, -23, -24` the task lists: Django's rows without the two refused tasks, the mentor's a draft and the
  usage count 1, newest first then by id (`sortBy=hashtag`: hashtag then id).
- `W4-COM-14` `w metrics`: completions of the last 30 days recomputed, approved logs for Rust and every log for Django.
"""

from __future__ import annotations

import datetime as dt
import re

from ..core import sql
from .b_common import mark, slug
from .companies_more import EARLY, LATER
from .rules_answers import (delta, django_failed, ok, rows_of, rs_unchanged_dj_changed, same_multiset, says,
                            unchanged, unmasked, without)
from .rules_companies_more import IDLE, directory, learners, lit, pages, short

WHEN_ISO = "2026-12-05T09:00:00Z"  # b_common.WHEN, as both servers write it
NOT_EDITOR = "You must be the company owner or an accepted co-admin to edit tasks."
TAKEN, DELETED = "A task with this hashtag already exists.", "This hashtag was used by a deleted task."
NOT_INTEGER = "A valid integer is required."
SECOND = re.compile(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ")


def body(req: dict) -> dict:
    return req.get("body") if isinstance(req.get("body"), dict) else {}


def missing(db: str, table: str, key: str) -> bool:
    return not sql(db, f"SELECT 1 FROM {table} WHERE id = {lit(key)}")


def changed(diffs: list[dict]) -> tuple[dict, dict] | None:
    """Django's and Rust's `cx` row change, when they differ."""
    return delta(diffs, "cx")


def has(rows: list, kind: str, **cols) -> bool:
    """A row of `kind` whose columns (1-based: `c2`, `c3` ...) start with the given values."""
    return any(r[0] == kind and all(str(r[int(k[1:]) - 1]).startswith(v) for k, v in cols.items()) for r in rows)


# name -> (code, field, Rust's text, the value sent is bad, Django's answer and rows)
FIELDS = {
    "w feedback long comment": ("W4-COM-19", "comment", "Ensure this field has no more than 1000 characters.",
                                lambda v, db: len(v) > 1000, "500"),
    "w collab long title": ("W4-COM-19", "title", "Ensure this field has no more than 200 characters.",
                            lambda v, db: len(v) > 200, "500"),
    "w event template bad minutes": ("W4-COM-19", "default_duration_minutes", NOT_INTEGER,
                                     lambda v, db: not str(v).isdigit(), "500"),
    "w event template long title": ("W4-COM-19", "title", "Ensure this field has no more than 200 characters.",
                                    lambda v, db: len(v) > 200, "500"),
    "w task template bad type": ("W4-COM-19", "type_id", 'Invalid pk "{}" - object does not exist.',
                                 lambda v, db: missing(db, "task_type", v), "500"),
    "w task template bad karma": ("W4-COM-19", "karma", NOT_INTEGER, lambda v, db: not str(v).isdigit(), "500"),
    "w publish string false": ("W4-COM-11", "publish", "Must be a valid boolean.", lambda v, db: v == "false",
                               "Impact report published on your public profile."),
    "w respond string false": ("W4-COM-11", "accept", "Must be a valid boolean.", lambda v, db: v == "false",
                               "Collaboration accepted successfully."),
    "w task negative karma": ("W4-COM-23", "karma", "Ensure this value is greater than or equal to 1.",
                              lambda v, db: int(v) < 1, "Task submitted for approval."),
}


def django_wrote(name: str, req: dict, diffs: list[dict]) -> bool:
    """What Django did with the bad value: nothing (the flag was already set), the claim, or the task."""
    m, got = mark(req["meta"]["seed"]), changed(diffs)
    if name == "w publish string false":
        return got is None
    if not rs_unchanged_dj_changed(diffs, "cx"):
        return False
    if name == "w respond string false":
        return has(got[0]["added"], "collab", c3="CAMPUS_PARTNERSHIP/ACCEPTED/CAMPUS/", c4=f"{m} cx co2 post")
    return has(got[0]["added"], "task", c3=f"#{slug(req['meta']['seed'])}cx-negative/-5/")


def r_fields(req, dj, rs, diffs, ctx):
    name = short(req)
    if name not in FIELDS:
        return None
    code, field, text, bad, theirs = FIELDS[name]
    sent = body(req).get(field)
    if sent is None or not bad(sent, ctx["args"].dj_db):
        return None
    mine = rs["status"] == 400 and (rs["json"] or {}).get("message") == {"general": [], field: [text.format(sent)]}
    django = django_failed(dj) and unchanged(diffs, "cx") if theirs == "500" else (
        says(dj, 200, theirs) and django_wrote(name, req, diffs))
    return f"{code}: `{field}` is checked" if mine and unchanged(diffs, "cx") and django else None


def r_idle(req, dj, rs, diffs, ctx):
    name, fx = short(req), req["meta"]["fx"]
    if name not in ("w shortlist idle mentor", "w task idle mentor", "w task patch idle"):
        return None
    if req["meta"]["user"] != fx["idle"][0] or not says(rs, 400, IDLE) or rs["json"].get("statusCode") != 403:
        return None
    got, idle = changed(diffs), fx["idle"][0]
    if name == "w task patch idle":
        fine = says(dj, 400, NOT_EDITOR) and got is None
    elif not rs_unchanged_dj_changed(diffs, "cx"):
        fine = False
    elif name == "w shortlist idle mentor":
        fine = dj["status"] == 200 and has(got[0]["added"], "shortlist", c3=fx["public"][3], c5=idle)
    else:
        fine = dj["status"] == 200 and has(got[0]["added"], "task", c3=f"#{slug(req['meta']['seed'])}cx-idle/",
                                          c5=idle)
    return "W4-COM-24" if fine else None


def rival_elsewhere(db: str, fx: dict) -> bool:
    """The rival's newest verified College link but the setup campus's (made at EARLY) is a later seed link, and
    the lead's are all older than the lead's campus link (LATER): Rust's campus of each is decided by these."""
    newest = lambda who: sql(db, f"""SELECT COALESCE(MAX(l.created_at), 'NULL') FROM user_organization_link l
                                     JOIN organization o ON o.id = l.org_id WHERE l.user_id = {lit(fx[who][0])}
                                     AND o.org_type = 'College' AND l.verified = 1
                                     AND l.org_id <> {lit(fx['campus'])}""")[0][0]  # noqa: E731
    rival, lead = newest("rival"), newest("lead")
    return rival != "NULL" and rival > EARLY and (lead == "NULL" or lead < LATER)


def r_refused(req, dj, rs, diffs, ctx):
    name, fx, db, got = short(req), req["meta"]["fx"], ctx["args"].dj_db, changed(diffs)
    if name == "w task deleted hashtag":
        sent = body(req).get("hashtag")
        fine = (sent == f"#{slug(req['meta']['seed'])}cx-del" and got is None and dj["status"] == rs["status"] == 400
                and dj["json"].get("message") == {"general": [], "hashtag": [TAKEN]}
                and rs["json"].get("message") == {"general": [], "hashtag": [DELETED]})
        return "W2-TSK-4: the hashtag is a deleted task's" if fine else None
    if name not in ("w collab unknown target", "w respond rival", "w sponsor own approved", "w review string false"):
        return None
    if not rs_unchanged_dj_changed(diffs, "cx"):
        return None
    added, removed, alpha, ig = got[0]["added"], got[0]["removed"], fx["companies"]["alpha"], fx["ig"]
    if name == "w collab unknown target":
        target = body(req).get("target_org_id", "")
        fine = (says(rs, 400, "Invalid target_org_id.") and missing(db, "organization", target)
                and has(added, "collab", c3=f"EVENT_COHOST/PENDING/CAMPUS/{target}"))
        return "W4-COM-16: the target must exist" if fine else None
    if name == "w respond rival":
        fine = (says(rs, 400, "You are not authorized to respond on behalf of this campus/IG.")
                and rs["json"].get("statusCode") == 403 and rival_elsewhere(db, fx)
                and has(added, "collab", c3=f"CAMPUS_PARTNERSHIP/ACCEPTED/CAMPUS/{fx['campus']}", c5=fx["rival"][0]))
        return "W4-COM-16: the rival's college is another" if fine else None
    if name == "w sponsor own approved":
        fine = (says(rs, 400, "This Interest Group is already sponsored by your company.")
                and has(removed, "ig", c2=ig, c3=alpha, c4="approved")
                and has(added, "ig", c2=ig, c3=alpha, c4="pending"))
        return "W4-COM-17: the company already sponsors it" if fine else None
    fine = (says(rs, 400, "No pending sponsorship request found for this Interest Group.")
            and rs["json"].get("statusCode") == 404 and has(removed, "ig", c2=ig, c3=alpha, c4="pending")
            and has(added, "ig", c2=ig, c3=alpha, c4="approved"))
    return "W4-COM-17: only Django re-opened the request" if fine else None


def one_task(diffs: list[dict], index: int, theirs: str, mine: str) -> bool:
    """One task row added by each server, the same but at `index` of its '/'-joined third column."""
    got = changed(diffs)
    if got is None or without(got[0], "task") != without(got[1], "task"):
        return False
    (a, ra), (b, rb) = rows_of(got[0], "task"), rows_of(got[1], "task")
    if ra != rb or len(a) != 1 or len(b) != 1 or a[0][:2] + a[0][3:] != b[0][:2] + b[0][3:]:
        return False
    x, y = a[0][2].split("/"), b[0][2].split("/")
    return x[index] == theirs and y[index] == mine and x[:index] + x[index + 1:] == y[:index] + y[index + 1:]


def notified(change: dict) -> list[str]:
    return sorted(r[1] for r in change["added"] if r[0] == "notification")


def r_rows(req, dj, rs, diffs, ctx):
    name, fx, seed = short(req), req["meta"]["fx"], req["meta"]["seed"]
    if name == "w task delete":
        return "W4-COM-34: a deleted task is inactive" if one_task(diffs, 4, "1", "0") else None
    if name == "w task usage count":
        fine = body(req).get("usage_count") == 99 and one_task(diffs, 2, "99", "1")
        return "W4-COM-23: usage_count is not read" if fine else None
    if name == "w task mentor":
        fine = (req["meta"]["user"] == fx["mentor"][0] and says(dj, 200, "Task submitted for approval.")
                and says(rs, 200, "Task saved as a draft.") and one_task(diffs, 3, "pending", "draft"))
        return "W4-COM-24: a mentor's task is a draft" if fine else None
    got = changed(diffs)
    if name not in ("w review reject", "w collab campus", "w collab ig") or got is None or dj["status"] != 200:
        return None
    (dj_c, rs_c), db = got, ctx["args"].dj_db
    if dj_c["removed"] != rs_c["removed"] or rs["status"] != 200:
        return None
    if name == "w review reject":
        title = sql(db, f"SELECT name FROM interest_group WHERE id = {lit(fx['ig'])}")[0][0]
        note = ["notification", fx["owner"][0], "IG Sponsorship Rejected",
                f"Your sponsorship request for '{title}' was rejected."[:80], "-"]
        fine = has(dj_c["added"], "ig", c2=fx["ig"], c3="-", c4="rejected") and same_multiset(
            rs_c["added"], dj_c["added"] + [note])
        return "W4-COM-35: the owner hears of a rejection" if fine else None
    if name == "w collab campus":
        theirs = [r for r in dj_c["added"] if not (r[0] == "notification" and r[1] == fx["rival"][0])]
        fine = (rival_elsewhere(db, fx) and len(theirs) == len(dj_c["added"]) - 1
                and same_multiset(rs_c["added"], theirs) and notified(rs_c) == [fx["lead"][0]])
        return "W4-COM-16: only the campus's own lead is told" if fine else None
    code, title = fx["ig_code"], body(req).get("title", "")
    holders = {r[0] for r in sql(ctx["args"].rs_db, f"""SELECT l.user_id FROM user_role_link l
                  JOIN role r ON r.id = l.role_id WHERE r.title = {lit(code + ' IGLead')} AND l.verified = 1
                  AND l.is_active = 1 AND l.revoked_at IS NULL""")} | {fx["iglead"][0]}
    text = f"{mark(seed)} cx beta has proposed a collaboration: {title}."[:80]
    notes = [r for r in rs_c["added"] if r[0] == "notification"]
    fine = (not notified(dj_c) and same_multiset([r for r in rs_c["added"] if r[0] != "notification"], dj_c["added"])
            and notified(rs_c) == sorted(holders)
            and all(r[2:] == ["New Collaboration Proposal", text, "-"] for r in notes))
    return "W4-COM-16: the group's IG leads are told" if fine else None


def r_shortlist(req, dj, rs, diffs, ctx):
    if short(req) not in ("w shortlist list", "w shortlist list mentor"):
        return None
    got, theirs = ok(rs), ok(dj)
    if got is None or theirs is None:
        return None
    fx, m = req["meta"]["fx"], mark(req["meta"]["seed"])
    a, b, c, d = fx["public"]
    notes = {a: f"{m} strong Rust", b: None, c: f"{m} from a mentor", d: None}
    rows = learners(ctx["args"].dj_db, [a, b, c, d])
    want = {i: {**{k: v for k, v in rows[i].items() if k != "@email"}, "shortlist_note": n} for i, n in notes.items()}
    fine = ([r["id"] for r in got["data"]] == [r["id"] for r in theirs["data"] if r["id"] != d] and d in
            [r["id"] for r in theirs["data"]] and all(r == want[r["id"]] for r in got["data"])
            and all(r == {**want[r["id"]], "email": rows[r["id"]]["@email"]} for r in theirs["data"]))
    return "W4-COM-24, W4-COM-25: no inactive mentor's pick, no email" if fine else None


def r_directory_again(req, dj, rs, diffs, ctx):
    return directory(req, dj, rs, ctx) if short(req) == "w directory co-admin" else None


def same_second(mine: str | None, theirs: str | None) -> bool:
    """Both unanswered, or both answered in whole seconds (Django's `get_current_utc_time`) a few seconds apart."""
    if mine is None or theirs is None:
        return mine is theirs
    whole = [dt.datetime.strptime(v, "%Y-%m-%dT%H:%M:%SZ") if SECOND.fullmatch(v) else None for v in (mine, theirs)]
    return None not in whole and abs((whole[0] - whole[1]).total_seconds()) <= 5


def r_collab_after(req, dj, rs, diffs, ctx):
    if short(req) != "w collab list after":
        return None
    got, theirs = ok(rs), ok(dj)
    if got is None or theirs is None or got.get("pagination") != theirs.get("pagination"):
        return None
    fx, db = req["meta"]["fx"], ctx["args"].dj_db
    names = {k: sql(db, f"SELECT full_name FROM `user` WHERE id = {lit(fx[k][0])}")[0][0] for k in ("lead", "rival")}
    campus = {"target_type": "CAMPUS", "target_org_id": fx["campus"]}
    # Django's answer -> the setup state Rust kept: (who answered in Django, what Django changed)
    kept = {fx["ids"]["co2"]: ("lead", {"status": "OPEN", "target_type": None, "target_org_id": None}),
            fx["ids"]["cr"]: ("rival", {"status": "PENDING"})}
    plain = lambda r: {k: v for k, v in r.items() if k != "responded_at"}  # noqa: E731
    if [r["id"] for r in got["data"]] != [r["id"] for r in theirs["data"]] or not rival_elsewhere(db, fx):
        return None
    for mine, other in zip(got["data"], theirs["data"]):
        if mine["id"] in kept:
            who, setup = kept[mine["id"]]
            if (other["status"], other["responded_by_name"]) != ("ACCEPTED", names[who]) or any(
                    other[k] != v for k, v in campus.items()):
                return None
            other = {**other, **setup, "responded_by_name": None, "responded_at": None}
        if plain(mine) != plain(other) or not same_second(mine["responded_at"], other["responded_at"]):
            return None
    return "W4-COM-11, W4-COM-16: the string-false claim and the rival's answer were refused"


def r_incoming_rival(req, dj, rs, diffs, ctx):
    if short(req) != "w incoming rival":
        return None
    fx, theirs = req["meta"]["fx"], ok(dj)
    fine = (ok(rs) == [] and theirs and rival_elsewhere(ctx["args"].dj_db, fx)
            and all((r["target_type"], r["target_org_id"]) == ("CAMPUS", fx["campus"]) for r in theirs))
    return "W4-COM-16: the campus is not the rival's" if fine else None


def expected_tasks(rows: list[dict], seed: int, pending: bool) -> list[dict]:
    """Django's task rows as Rust holds them: the two refused tasks gone, the mentor's a draft, usage count 1."""
    tag, out = f"#{slug(seed)}cx-", []
    for r in rows:
        if r["hashtag"] in (f"{tag}negative", f"{tag}idle"):
            continue
        r = {**r, **({"approval_status": "draft"} if r["hashtag"] == f"{tag}mentor" else {}),
             **({"usage_count": 1} if r["hashtag"] == f"{tag}usage" else {})}
        if not pending or r["approval_status"] == "pending":
            out.append(r)
    return out


def newest_first(rows: list[dict]) -> list[dict]:
    return sorted(sorted(rows, key=lambda r: r["id"]), key=lambda r: r["created_at"], reverse=True)


def r_tasks(req, dj, rs, diffs, ctx):
    name, seed = short(req), req["meta"]["seed"]
    if name not in ("w tasks", "w tasks pending", "w tasks search", "w tasks after"):
        return None
    got, theirs = ok(rs), ok(dj)
    if got is None or theirs is None:
        return None
    mine, tag = got["data"], f"#{slug(seed)}cx-"
    if name == "w tasks search":  # page 2 (of 2 a page): Rust's oldest new task, then its first setup one by id
        new = {f"{tag}{k}" for k in ("usage", "made", "mentor")}
        first = min(("put", "patch"), key=lambda k: req["meta"]["fx"]["ids"][f"task-{k}"])  # `del` is deleted
        fine = (len(mine) == 2 and got["pagination"] == pages(theirs["pagination"]["count"] - 2, 2, 2)
                and all(mark(seed) in r["title"] for r in mine)
                and mine[0]["hashtag"] in new and mine[0]["created_at"] > WHEN_ISO
                and mine[0] == expected_tasks([mine[0]], seed, False)[0]
                and (mine[1]["hashtag"], mine[1]["created_at"]) == (f"{tag}{first}", WHEN_ISO))
        return "W4-COM-22, W4-COM-23, W4-COM-24: newest first, two tasks refused" if fine else None
    pending = name == "w tasks pending"
    want = expected_tasks(theirs["data"], seed, pending)
    order = sorted(sorted(mine, key=lambda r: r["id"]), key=lambda r: r["hashtag"]) if pending else newest_first(mine)
    fine = (mine == order and same_multiset(unmasked(mine), unmasked(want))
            and got["pagination"] == pages(len(want), 10, 1) and len(theirs["data"]) == theirs["pagination"]["count"])
    return "W4-COM-22, W4-COM-23, W4-COM-24: newest first, two tasks refused, a draft" if fine else None


def r_metrics(req, dj, rs, diffs, ctx):
    if short(req) != "w metrics":
        return None
    key = ".response.activity_level.task_completions_last_30_days"
    if [d["path"] for d in diffs] != [key]:
        return None
    every, approved = sql(ctx["args"].dj_db, f"""SELECT COUNT(*), COALESCE(SUM(k.appraiser_approved = 1), 0)
        FROM karma_activity_log k JOIN task_list t ON t.id = k.task_id WHERE t.ig_id = {lit(req['meta']['fx']['ig'])}
        AND k.created_at >= UTC_TIMESTAMP(6) - INTERVAL 30 DAY""")[0]
    fine = (ok(dj)["activity_level"]["task_completions_last_30_days"] == int(every)
            and ok(rs)["activity_level"]["task_completions_last_30_days"] == int(approved))
    return "W4-COM-14: approved completions only" if fine else None


RULES = (("W4-COM-19", r_fields), ("W4-COM-24", r_idle), ("W4-COM-16", r_refused), ("W4-COM-35", r_rows),
         ("W4-COM-24", r_shortlist), ("W4-COM-22", r_directory_again), ("W4-COM-16", r_collab_after),
         ("W4-COM-16", r_incoming_rival), ("W4-COM-22", r_tasks), ("W4-COM-14", r_metrics))
