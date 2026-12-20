"""Wave 2 rules for interest-group writes (`ig_writes`): the lead roles a create gives (W2-IGA-6), unknown
groups (W2-IGA-2, -3), the route Django crashed on (W2-IGA-1), one edit path (Q6), a group lead's
governance fields (W2-IGA-43), the status (Q5) and deleting a used group (W2-IGA-44).

Each rule reads Rust's copy, which a refused write leaves as it was, and checks the rows each side
changed.
"""

from __future__ import annotations

import re

from ..core import general, sql
from .ig_writes import IG, IGW_CHECKS, wcode, wid, wname
from ..wave1.oracle import is_error
from .rules import NO_CHANGE, rows

NO_MANAGE = "You do not have permission to update this Interest Group"
STATUS_FIXED = "The status changes only through review, activate or deactivate."
NOT_FOUND = "Interest Group not found"
ONE = re.compile(re.escape(IG) + r"/([^/]+)/")
PATCH = re.compile(re.escape(IG) + r"/get/([^/]+)/")


def case(req: dict) -> str:
    return req["name"].removeprefix("g:")


def unchanged(diffs: list[dict], side: int) -> bool:
    """No write check moved in that side's copy (0 Django, 1 Rust)."""
    return all(rows(diffs, c)[side] == NO_CHANGE for c in IGW_CHECKS)


def hooks(diffs: list[dict]) -> dict | None:
    return next((d for d in diffs if d["path"] == "<discord>"), None)


def only(diffs: list[dict], *paths: str) -> bool:
    """Every difference is a status, a body field or one of these row or hook paths."""
    return all(not d["path"].startswith("<") or d["path"] in paths for d in diffs)


def r_create_leads(req, dj, rs, diffs, ctx):
    """W2-IGA-6: creating a group gives its listed leads the lead role, with a notice; Django linked no one,
    so a lead listed on the group could not edit it."""
    if case(req) != "w:create" or dj["status"] != 200 or rs["status"] != 200:
        return None
    if any(not d["path"].startswith("<") for d in diffs) or not only(diffs, "<rows:igw_leads>", "<rows:igw_notes>"):
        return None
    s, fx = req["meta"]["seed"], req["meta"]["fx"]
    name, code, lead = wname(s, "made"), wcode(s, "M"), fx["lead"][0]
    links, notes = rows(diffs, "igw_leads"), rows(diffs, "igw_notes")
    who = sql(ctx["args"].rs_db, "SELECT full_name FROM user WHERE id = %s", fx["admin"][0])[0][0]
    want_note = [lead, f"IG Lead: {name}", f"{who} has assigned you as a Lead for {name}. "
                 "You can now edit this interest group."]
    if links[0] != NO_CHANGE or links[1] != {"added": [[f"{code} IGLead", lead, "1", "1"]], "removed": []}:
        return None
    if notes[0] != NO_CHANGE or [n[:3] for n in notes[1]["added"]] != [want_note] or notes[1]["removed"]:
        return None
    return "the listed lead holds the lead role, with a notice"


def r_missing(req, dj, rs, diffs, ctx):
    """W2-IGA-2, -3: editing or deleting an unknown group is a 400; Django's PUT crashed (500) and its
    delete answered success ("invalid ig")."""
    if case(req) not in ("w:put-missing", "w:delete-missing") or not is_error(rs, 400, NOT_FOUND):
        return None
    django = dj["status"] == 500 if req["method"] == "PUT" else \
        dj["status"] == 200 and general(dj) == ["invalid ig"]
    if django and unchanged(diffs, 0) and unchanged(diffs, 1) and not hooks(diffs):
        return f"unknown group: 400 (Django {dj['status']})"
    return None


def r_get_one(req, dj, rs, diffs, ctx):
    """W2-IGA-1: `GET ig/{pk}/` is 405; Django routed it to a view that crashed."""
    if req["method"] == "GET" and ONE.fullmatch(req["path"]) and dj["status"] == 500 and rs["status"] == 405:
        return "405 for a route Django crashed on"
    return None


def r_one_path(req, dj, rs, diffs, ctx):
    """Q6: PUT and PATCH are one edit path, so a caller who manages no group gets PATCH's refusal from
    PUT too (403); Django's PUT answered with its role check's text."""
    if case(req) != "w:put-learner" or dj["status"] != 403 or not is_error(rs, 403, NO_MANAGE):
        return None
    return "PATCH's refusal" if unchanged(diffs, 0) and unchanged(diffs, 1) else None


def r_lead_governance(req, dj, rs, diffs, ctx):
    """W2-IGA-43: a group's own lead edits its content, not its code; Django let them change it (and
    renamed no role, so the group lost its lead)."""
    if case(req) != "w:patch-lead-code" or dj["status"] != 200:
        return None
    if not is_error(rs, 403, "Only Admins and IG Lead can change the code of an Interest Group"):
        return None
    s = req["meta"]["seed"]
    code = sql(ctx["args"].rs_db, "SELECT code FROM interest_group WHERE id = %s", wid(s, "edit"))[0][0]
    groups = rows(diffs, "igw_groups")[0]
    if unchanged(diffs, 1) and code == wcode(s, "N") and [g[1] for g in groups["added"]] == [wcode(s, "X")]:
        return "a group lead may not change the code: 403"
    return None


def r_status(req, dj, rs, diffs, ctx):
    """Q5: a write never sets the status, which moves only through review, activate and deactivate;
    Django's PATCH set any status."""
    if case(req) != "w:patch-status" or dj["status"] != 200 or rs["status"] != 400:
        return None
    if rs["json"].get("message") != {"general": [], "status": [STATUS_FIXED]}:
        return None
    groups = rows(diffs, "igw_groups")[0]
    if unchanged(diffs, 1) and [g[3] for g in groups["added"]] == ["rejected"]:
        return "status refused: 400, nothing changed"
    return None


def r_delete_used(req, dj, rs, diffs, ctx):
    """W2-IGA-44 (Q4): a group anything uses is not deleted; Django's delete cascaded through its members'
    links (and their task history and karma)."""
    if case(req) != "w:delete-used" or dj["status"] != 200 or general(dj) != ["ig deleted successfully"]:
        return None
    if not is_error(rs, 400, "This Interest Group is in use (members: 1) and cannot be deleted."):
        return None
    s = req["meta"]["seed"]
    gone = rows(diffs, "igw_groups")[0]["removed"]
    hook = hooks(diffs)
    if unchanged(diffs, 1) and [g[0] for g in gone] == [wname(s, "used")] and hook and not hook["rs"]:
        return "in use: 400, nothing deleted"
    return None


RULES = [("W2-IGA-6", r_create_leads), ("W2-IGA-2/-3", r_missing), ("W2-IGA-1", r_get_one), ("Q6", r_one_path),
         ("W2-IGA-43", r_lead_governance), ("Q5", r_status), ("W2-IGA-44", r_delete_used)]
