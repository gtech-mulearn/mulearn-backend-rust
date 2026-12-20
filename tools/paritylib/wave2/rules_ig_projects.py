"""Wave 2 rules for impact projects (`ig_projects`): projects of a group that is not active (W2-IGA-58) and
a team naming one user twice (W2-IGA-59). Refusals with 403 go through `rules_groups.r_refusal` (W2-IGA-4).
"""

from __future__ import annotations

from ..core import sql
from ..wave1.oracle import is_error
from .rules import NO_CHANGE, rows

NO_GROUP = "Interest Group Does Not Exist"


def case(req: dict) -> str:
    return req["name"].removeprefix("g:")


def data(res: dict) -> list:
    r = res["json"].get("response") if isinstance(res["json"], dict) else None
    return r.get("data", []) if isinstance(r, dict) else []


def unchanged(diffs: list[dict]) -> bool:
    """Neither copy's rows moved apart."""
    return all(not d["path"].startswith("<rows:") for d in diffs)


def r_hidden_projects(req, dj, rs, diffs, ctx):
    """W2-IGA-58: projects of a group that is not active are listed only to those who see the group; Django
    listed them to anyone, publicly too."""
    name = case(req)
    if name == "p:list-learner":
        if dj["status"] == 200 and is_error(rs, 400, NO_GROUP) and unchanged(diffs):
            return "a group the caller does not see"
        return None
    if name not in ("p:public", "p:public-group") or dj["status"] != 200 or rs["status"] != 200:
        return None
    hidden = {r[0] for r in sql(ctx["args"].rs_db, "SELECT id FROM interest_group WHERE status <> 'active'")}
    shown = [p for p in data(dj) if p.get("ig_id") not in hidden]
    if len(shown) == len(data(dj)) or data(rs) != shown:
        return None
    count = rs["json"]["response"].get("pagination", {}).get("count")
    if count == len(shown) and unchanged(diffs):
        return f"{len(data(dj)) - len(shown)} project(s) of hidden groups left out"
    return None


def r_dup_team(req, dj, rs, diffs, ctx):
    """W2-IGA-59: a team naming one user twice (two spellings of a μID) counts them once; Django failed
    with 500 on the unique key."""
    if case(req) != "p:patch-dup-team" or dj["status"] != 500 or rs["status"] != 200:
        return None
    team = rs["json"]["response"]["impactProject"]["team"]
    if len(team) == 1 and rows(diffs, "igp_team")[1] == NO_CHANGE:
        return "one member, as listed before"
    return None


RULES = [("W2-IGA-58", r_hidden_projects), ("W2-IGA-59", r_dup_team)]
