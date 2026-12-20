"""Wave 2 rules for requests for new groups and a group's status: the roles approving or activating
creates (W2-IGA-10), the one state machine (W2-IGA-11, Q5) and the request list's emails (W2-IGA-49).

Each rule reads the group from Rust's copy (which a refused move leaves as it was) and checks the rows
each side changed.
"""

from __future__ import annotations

import re

from ..core import general, sql
from .groups import GROUP_CHECKS, IG
from .rules import NO_CHANGE, rows
from .rules_groups import manages, same, stripped, titles
from .rules_tasks import items, path_of, write_times

SWITCH = re.compile(re.escape(IG) + r"/([^/]+)/(activate|deactivate)/")
REQUEST = re.compile(re.escape(IG) + r"/request/([^/]+)/")
NEEDED = {"activate": ("active", "inactive", "activated"), "deactivate": ("inactive", "active", "deactivated")}


def target(req: dict) -> tuple[str, str] | None:
    """(group id, move) of a status write: activate, deactivate, review or cancel."""
    path = path_of(req)
    if (m := SWITCH.fullmatch(path)) and req["method"] == "POST":
        return m.group(1), m.group(2)
    if (m := REQUEST.fullmatch(path)) and req["method"] in ("PATCH", "DELETE"):
        return m.group(1), "review" if req["method"] == "PATCH" else "cancel"
    return None


def asked(req: dict) -> str:
    body = req.get("body")
    return str(body.get("status") or "") if isinstance(body, dict) else ""


def refusal(move: str, status: str, to: str) -> str | None:
    """Rust's text for a move the state machine refuses (`switch_refusal`, `review_refusal`, `cancel`)."""
    if move in NEEDED:
        goal, needed, verb = NEEDED[move]
        if status == goal:
            return f"Interest Group is already {goal}"
        return None if status == needed else \
            f"Interest Group is '{status}': only an {needed} Interest Group can be {verb}"
    if move == "review":
        if status != "requested":
            return f"Interest Group is '{status}': only a requested Interest Group can be reviewed"
        return "Interest Group is already requested" if to == "requested" else None
    if status != "requested":
        return f"Cannot cancel a request that is already '{status}'. Only 'requested' status can be cancelled."
    return None


def made(name: str, code: str, actor: str) -> list[list[str]]:
    """The three roles a group's first activation creates (`roles::of`), as the `ig_roles` check reads them."""
    return [[name, f"{name} Interest Group Member", "0", actor],
            [f"{code} CampusIGLead", f"{name} Interest Group Campus Lead", "1", actor],
            [f"{code} IGLead", f"{name} Interest Group Lead", "0", actor]]


def r_roles_made(req, dj, rs, diffs, ctx):
    """W2-IGA-10: approving a request or activating a group creates its member, campus lead and lead roles
    and tells Discord, as creating a group did; Django did neither, so the group had no roles to grant."""
    t = target(req)
    activates = t and (t[1] == "activate" or (t[1] == "review" and asked(req) == "active"))
    if not activates or dj["status"] != 200 or rs["status"] != 200:
        return None
    # The answer may differ only in the time each server saved the group at.
    if not write_times([d for d in diffs if not d["path"].startswith("<")]) or \
            any(d["path"].startswith("<") and d["path"] not in ("<rows:ig_roles>", "<discord>") for d in diffs):
        return None
    name, code = sql(ctx["args"].rs_db, "SELECT name, code FROM interest_group WHERE id = %s", t[0])[0]
    dj_roles, rs_roles = rows(diffs, "ig_roles")
    want = made(name, code, req["meta"]["user"])
    if dj_roles != NO_CHANGE or rs_roles["removed"] or sorted(rs_roles["added"]) != sorted(want):
        return None
    hooks = next((d for d in diffs if d["path"] == "<discord>"), None)
    if not hooks or hooks["dj"] or hooks["rs"] != [f"ig<|=|>create<|=|>{name}<|=|>{code}"]:
        return None
    return "3 roles created, Discord told"


def r_state_machine(req, dj, rs, diffs, ctx):
    """W2-IGA-11 (Q5): a group moves only from requested to active, rejected or cancelled (an Admin's
    review, or its requester cancelling) and between active and inactive. Django let an Admin set any
    status, cancel at any status, and activate or deactivate a group in any status."""
    t = target(req)
    if not t or dj["status"] != 200 or rs["status"] != 400 or len(general(rs)) != 1:
        return None
    status = sql(ctx["args"].rs_db, "SELECT status FROM interest_group WHERE id = %s", t[0])
    if not status or general(rs)[0] != refusal(t[1], status[0][0], asked(req)):
        return None
    if any(rows(diffs, c)[1] != NO_CHANGE for c in GROUP_CHECKS) or rows(diffs, "ig_state")[0] == NO_CHANGE:
        return None
    return f"'{status[0][0]}' cannot {t[1]}: 400, nothing changed"


def r_request_emails(req, dj, rs, diffs, ctx):
    """W2-IGA-49: the request list shows a group's people's emails to its managers only; Django showed
    them to every requester."""
    if req["method"] != "GET" or path_of(req) != f"{IG}/request/" or dj["status"] != 200 or rs["status"] != 200:
        return None
    roles = titles(ctx, req["meta"]["user"])
    expected = [c if manages(roles, str(c.get("code"))) else stripped(c) for c in items(dj)]
    if same(expected, items(rs)) and \
            dj["json"]["response"].get("pagination") == rs["json"]["response"].get("pagination"):
        return f"emails left out for a non-manager in {len(expected)} group(s)"
    return None


RULES = [("W2-IGA-10", r_roles_made), ("W2-IGA-11", r_state_machine), ("W2-IGA-49", r_request_emails)]
