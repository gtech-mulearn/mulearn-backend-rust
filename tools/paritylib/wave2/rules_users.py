"""Wave 2 rules for the user cases (`users`): the interest-group order (W2-USR-32), the queues that leave
out suspended accounts (W2-USR-28), the routes Django could not answer (W2-USR-1, -2), the audit rows
Rust writes (W2-USR-20, -24, -31) and the writes Rust refuses or makes otherwise, which run last in
each seed. A refusal is intended only when Rust's copy kept its rows.
"""

from __future__ import annotations

import re

from ..core import canon, general, norm, sql
from ..wave1.oracle import response
from .rules import NO_CHANGE, rows

CHECKS = ("u_columns", "u_roles", "u_orgs", "u_igs", "u_audit", "u_tokens", "u_proof")
STEP = re.compile(r"\.(\w+)|\[(\d+)\]")
NO_GET = 'Method "GET" not allowed.'
OWN = "You can't change your own roles. Ask another admin."
MENTOR_FLOW = "Mentor roles are approved through mentor applications, not here."
ADMIN_ONLY = "Only an Admin can remove a verification."
LONG_YEAR = {"graduation_year": ["Ensure this field has no more than 10 characters."]}


def case(req: dict) -> str:
    return req["name"].removeprefix("u:")


def at(v, path: str):
    """The value at a diff path such as `.response.data[0].interest_groups`."""
    for key, index in STEP.findall(path):
        if key:
            v = v.get(key) if isinstance(v, dict) else None
        else:
            v = v[int(index)] if isinstance(v, list) and int(index) < len(v) else None
    return v


def left(dj: dict, rs: dict, diffs: list[dict], keys=("interest_groups",)) -> tuple[list[dict], int]:
    """The differences that are not a list under one of `keys` holding the same items in another order,
    and how many such lists there were (W2-USR-32 for interest groups)."""
    pattern = re.compile(rf"^(.*\.(?:{'|'.join(keys)}))\[\d+\](\.\w+)?$")
    lists: dict[str, list[dict]] = {}
    for d in diffs:
        m = pattern.match(d["path"])
        if m:
            lists.setdefault(m.group(1), []).append(d)
    out, n = list(diffs), 0
    a, b = norm(dj["json"]), norm(rs["json"])
    for path, found in lists.items():
        x, y = at(a, path), at(b, path)
        if isinstance(x, list) and isinstance(y, list) and sorted(map(canon, x)) == sorted(map(canon, y)):
            out = [d for d in out if d not in found]
            n += 1
    return out, n


def kept(diffs: list[dict]) -> bool:
    """Rust's copy changed none of the checked rows and sent no hook."""
    return all(rows(diffs, c)[1] == NO_CHANGE for c in CHECKS) and hooks(diffs)[1] in (None, [])


def hooks(diffs: list[dict]) -> tuple[list | None, list | None]:
    for d in diffs:
        if d["path"] == "<discord>":
            return d["dj"], d["rs"]
    return None, None


def paths(diffs: list[dict]) -> set[str]:
    return {d["path"] for d in diffs}


def rows_only(diffs: list[dict]) -> bool:
    """Every difference is in the rows or hooks, none in the answer."""
    return all(d["path"].startswith("<") for d in diffs)


def says(res: dict, status: int, text) -> bool:
    return res["status"] == status and general(res) == [text]


def audited(diffs: list[dict], action: str, entity: str) -> bool:
    """Rust's copy, and only Rust's, gained one audit row of `action` on `entity`."""
    a, b = rows(diffs, "u_audit")
    return a == NO_CHANGE and not b["removed"] and [(r[0], r[3]) for r in b["added"]] == [(action, entity)]


def last_id(req: dict) -> str:
    return req["path"].rstrip("/").rsplit("/", 1)[-1]


def r_ig_order(req, dj, rs, diffs, ctx):
    """W2-USR-32: interest groups come by link id. The parity copies carry alter 1.99's unique key, so
    Django's lists read them by group id; a group a write links gets a random link id in each copy."""
    rest, n = left(dj, rs, diffs)
    return f"the same groups in {n} list(s), by link id" if n and not rest else None


def r_not_routed(req, dj, rs, diffs, ctx):
    """W2-USR-1: an item path Django routed to a list view that failed answers 405."""
    if case(req) in ("verification-item", "org-links-item") and dj["status"] == 500 and says(rs, 405, NO_GET):
        return "Django failed on a GET it routed; Rust has no such route"
    return None


# queue case -> its link table
QUEUES = {"org-links": "user_organization_link", "verification": "user_role_link", "verification-sort": "user_role_link"}


def r_suspended(req, dj, rs, diffs, ctx):
    """W2-USR-28: the verification queues leave out links of suspended accounts (and W2-USR-32 for the
    groups on the page)."""
    table = QUEUES.get(case(req))
    rest, _ = left(dj, rs, diffs)
    if table is None or not rest or not all(d["path"].startswith(".response.pagination.") for d in rest):
        return None
    hidden = sql(ctx["args"].rs_db, f"""SELECT COUNT(*) FROM {table} l JOIN `user` u ON u.id = l.user_id
                                         WHERE l.verified = 0
                                           AND (u.suspended_at IS NOT NULL OR u.suspended_by IS NOT NULL)""")
    count = at(response(dj), ".pagination.count"), at(response(rs), ".pagination.count")
    n = int(hidden[0][0])
    return f"{n} links of suspended accounts left out" if n and count[0] - count[1] == n else None


def groups_sorted(v):
    """`v` with every `interest_groups` list in one order."""
    if isinstance(v, dict):
        return {k: sorted(x, key=canon) if k == "interest_groups" and isinstance(x, list) else groups_sorted(x)
                for k, x in v.items()}
    return [groups_sorted(x) for x in v] if isinstance(v, list) else v


def r_search(req, dj, rs, diffs, ctx):
    """W2-USR-17: search rows of equal karma come by user id; Django gave them no order, so the users of
    a tie cut by the page edge may differ. W2-USR-32 for each row's groups."""
    if not case(req).startswith("search") or dj["status"] != 200 or rs["status"] != 200 \
            or dj["json"].get("message") != rs["json"].get("message"):
        return None
    a, b = groups_sorted(norm(response(dj))), groups_sorted(norm(response(rs)))
    x, y = a.get("data"), b.get("data")
    if a.get("pagination") != b.get("pagination") or not isinstance(x, list) or not isinstance(y, list) \
            or [r.get("karma") for r in x] != [r.get("karma") for r in y]:
        return None
    ties = 0
    for start in range(len(y)):
        if start and y[start - 1]["karma"] == y[start]["karma"]:
            continue
        end = start
        while end + 1 < len(y) and y[end + 1]["karma"] == y[start]["karma"]:
            end += 1
        mine, theirs = y[start:end + 1], x[start:end + 1]
        if [r["id"] for r in mine] != sorted(r["id"] for r in mine):
            return None
        at_edge = end == len(y) - 1
        if not at_edge and sorted(map(canon, mine)) != sorted(map(canon, theirs)):
            return None
        ties += mine != theirs
    regrouped = a != norm(response(dj)) or b != norm(response(rs))  # either side's groups came in another order
    return f"{ties} tie(s) by user id" if ties or regrouped else None


MISSING = {"edit-missing": "User Not Available", "verify-missing": "Role link not found."}


def r_missing(req, dj, rs, diffs, ctx):
    """W2-USR-2: an unknown user or link answers 400; Django failed on it."""
    text = MISSING.get(case(req))
    if text and dj["status"] == 500 and says(rs, 400, text) and kept(diffs):
        return "an unknown id answers 400"
    return None


def r_role_audit(req, dj, rs, diffs, ctx):
    """W2-USR-31: verifying, un-verifying and removing a role link write an audit row; removing one also
    tells the Discord bot (W2-USR-9)."""
    name = case(req)
    action = {"verify": "ROLE_LINK_VERIFY", "unverify": "ROLE_LINK_VERIFY", "remove": "ROLE_LINK_DELETE"}.get(name)
    if action is None or not rows_only(diffs):
        return None
    rest = paths(diffs) - {"<rows:u_audit>"}
    if name == "remove":
        old, new = hooks(diffs)
        if old != [] or not new or not all(h.startswith("user-role<|=|>update<|=|>") for h in new):
            return None
        rest -= {"<discord>"}
    if rest or not audited(diffs, action, last_id(req)):
        return None
    return f"{action} recorded" + (" and the bot told" if name == "remove" else "")


def r_org_verify(req, dj, rs, diffs, ctx):
    """W2-USR-20: organisation verification is audited, and a Campus Lead cannot take one away."""
    name = case(req)
    if name == "org-verify" and paths(diffs) == {"<rows:u_audit>"} \
            and audited(diffs, "ORG_LINK_VERIFY", last_id(req)):
        return "ORG_LINK_VERIFY recorded"
    if name == "org-unverify-lead" and dj["status"] == 200 and says(rs, 403, ADMIN_ONLY) and kept(diffs):
        return "the Campus Lead's un-verify refused"
    return None


def r_mentor(req, dj, rs, diffs, ctx):
    """W2-USR-10: Mentor links are verified through mentor applications."""
    if case(req) == "verify-mentor" and dj["status"] == 200 and says(rs, 400, MENTOR_FLOW) and kept(diffs):
        return "refused; Django verified the Mentor link"
    return None


def r_identity(req, dj, rs, diffs, ctx):
    """W2-USR-24: an identity edit is audited."""
    if case(req) != "edit-email" or dj["status"] != 200 or rs["status"] != 200:
        return None
    rest, _ = left(dj, rs, diffs)
    if paths(rest) == {"<rows:u_audit>"} and audited(rest, "USER_UPDATE", last_id(req)):
        return "USER_UPDATE recorded"
    return None


def r_campus_only(req, dj, rs, diffs, ctx):
    """W2-USR-7: department and graduation year go on college and school links only. The edit's new
    links get random ids in each copy, so its answer may list them in either order."""
    if case(req) != "edit-orgs":
        return None
    rest, _ = left(dj, rs, diffs, ("interest_groups", "organizations"))
    a, b = rows(rest, "u_orgs")
    if paths(rest) != {"<rows:u_orgs>"} or a["removed"] or b["removed"] or len(a["added"]) != len(b["added"]):
        return None
    types = dict(sql(ctx["args"].rs_db, "SELECT id, org_type FROM organization WHERE id IN (%s, %s)",
                     *[r[1] for r in b["added"]]) if len(b["added"]) == 2 else [])
    bare = [r for r in b["added"] if r[2:4] == ["-", "-"]]
    if bare and all(types.get(r[1]) not in ("College", "School") for r in bare) \
            and [r[:2] for r in sorted(a["added"])] == [r[:2] for r in sorted(b["added"])]:
        return f"{len(bare)} non-campus link(s) without department and year"
    return None


def r_null_dept(req, dj, rs, diffs, ctx):
    """W2-USR-29: an edit takes a null department."""
    if case(req) != "edit-dept-null" or rs["status"] != 200 or dj["status"] != 400:
        return None
    old, new = hooks(diffs)
    if general(dj) == [{"department": ["This field may not be null."]}] and old == [] and new \
            and all(rows(diffs, c) == (NO_CHANGE, NO_CHANGE) for c in CHECKS):
        return "edited; Django refused the null"
    return None


# case -> Django's status
LONG = {"edit-long-year": 200, "org-post-long-year": 500}


def r_checked(req, dj, rs, diffs, ctx):
    """W2-USR-5: edit lists must name existing rows and a graduation year has at most 10 characters."""
    name = case(req)
    if not kept(diffs) or rs["status"] != 400:
        return None
    if name in LONG and dj["status"] == LONG[name]:
        body = response(rs) if name == "org-post-long-year" else general(rs)[0] if general(rs) else None
        return "a graduation year over 10 characters refused" if body == LONG_YEAR else None
    if name == "edit-bad-role" and dj["status"] == 500 and general(rs) == [
            {"roles": ['Invalid pk "no-such-role" - object does not exist.']}]:
        return "an unknown role refused; Django failed"
    return None


def r_diff_roles(req, dj, rs, diffs, ctx):
    """W2-USR-6: an edit adds and removes only the roles that changed, so a pending link stays pending;
    Django re-created every link as verified. The edit is audited (W2-USR-24). A link Rust removed that
    Django's copy never held (in neither of Django's removed nor added rows: Django drops every link the
    edit does not name) was left by an earlier intended write, such as W2-IGA-6's lead role."""
    if case(req) != "edit-roles" or paths(diffs) != {"<rows:u_roles>", "<rows:u_audit>"}:
        return None
    a, b = rows(diffs, "u_roles")
    titles = lambda rs_: {r[1] for r in rs_}  # noqa: E731
    gone = titles(a["removed"]) - titles(a["added"])
    carried = titles(b["removed"]) - titles(a["removed"]) - titles(a["added"])
    if b["added"] or titles(b["removed"]) - carried != gone or not audited(diffs, "USER_UPDATE", last_id(req)):
        return None
    kept_pending = [r for r in a["removed"] if r[2] == "0" and r[1] in titles(a["added"])]
    extra = f"; {len(carried)} link(s) only Rust's copy held also removed" if carried else ""
    return f"only {', '.join(sorted(gone))} removed; {len(kept_pending)} pending link(s) left pending{extra}"


def r_one_membership(req, dj, rs, diffs, ctx):
    """W2-USR-13: posting an organisation the user already belongs to adds no second link."""
    if case(req) != "org-post-community-again" or paths(diffs) != {"<rows:u_orgs>"}:
        return None
    a, b = rows(diffs, "u_orgs")
    if b == NO_CHANGE and not a["removed"] and len(a["added"]) == 1 and a["added"][0][1] == req["body"]["organization"]:
        return "no duplicate membership"
    return None


def r_short_password(req, dj, rs, diffs, ctx):
    """W2-USR-14: a reset needs a real password."""
    if case(req) == "reset-short" and dj["status"] == 200 and rs["status"] == 400 and kept(diffs) \
            and response(rs) == {"password": ["Ensure this field has at least 8 characters."]}:
        return "a short password refused; Django set it"
    return None


def r_reset_tokens(req, dj, rs, diffs, ctx):
    """W2-USR-25: a reset ends every reset link of the user. Rust's copy sets the password here, where
    Django's set it in `reset-short` (W2-USR-14), and records an unproven address as proven by the link
    (W2-REG-37)."""
    if case(req) != "reset" or not paths(diffs) <= {"<rows:u_tokens>", "<rows:u_columns>", "<rows:u_proof>"}:
        return None
    a, b = rows(diffs, "u_tokens")
    users = {r[0] for r in b["removed"]}
    ended, rs_ended = {tuple(r) for r in a["removed"]}, {tuple(r) for r in b["removed"]}
    if b["added"] or a["added"] or len(users) != 1 or not ended < rs_ended:
        return None
    ca, cb = rows(diffs, "u_columns")
    if ca != NO_CHANGE or cb != NO_CHANGE and not (
            len(cb["added"]) == len(cb["removed"]) == 1 and cb["added"][0][:-1] == cb["removed"][0][:-1]
            and cb["removed"][0][-1] == "-" and cb["added"][0][-1] != "-"):
        return None
    pa, pb = rows(diffs, "u_proof")
    user = next(iter(users))
    if pa != NO_CHANGE or pb != NO_CHANGE and not (
            pb["removed"] == [[user, "-", "-"]] and pb["added"] == [[user, "password_reset", "set"]]):
        return None
    proved = "; the address marked proven by the link" if pb != NO_CHANGE else ""
    return f"{len(b['removed'])} reset links ended; Django ended {len(a['removed'])}{proved}"


def r_soft_delete(req, dj, rs, diffs, ctx):
    """W2-USR-11 (Q3): an Admin's delete is a soft delete, audited."""
    if case(req) != "delete" or not paths(diffs) <= {f"<rows:{c}>" for c in CHECKS}:
        return None
    a, b = rows(diffs, "u_columns")
    user = last_id(req)
    if a["added"] or [r[0] for r in a["removed"]] != [user] or [r[0] for r in b["added"]] != [user]:
        return None
    links_kept = all(rows(diffs, c)[1] == NO_CHANGE for c in ("u_roles", "u_orgs", "u_igs", "u_tokens", "u_proof"))
    if b["added"][0][10:12] != ["set", "set"] or not links_kept:
        return None
    return "suspended, its links kept" if audited(diffs, "USER_DELETE", user) else None


def r_own_roles(req, dj, rs, diffs, ctx):
    """W2-USR-22: an Admin cannot change their own roles."""
    if case(req) == "edit-own-roles" and dj["status"] == 200 and says(rs, 403, OWN) and kept(diffs):
        return "refused; Django changed them"
    return None


RULES = [("W2-USR-32", r_ig_order), ("W2-USR-1", r_not_routed), ("W2-USR-28", r_suspended), ("W2-USR-17", r_search),
         ("W2-USR-2", r_missing), ("W2-USR-31", r_role_audit), ("W2-USR-20", r_org_verify),
         ("W2-USR-10", r_mentor), ("W2-USR-24", r_identity), ("W2-USR-7", r_campus_only),
         ("W2-USR-29", r_null_dept), ("W2-USR-5", r_checked), ("W2-USR-6", r_diff_roles),
         ("W2-USR-13", r_one_membership), ("W2-USR-14", r_short_password), ("W2-USR-25", r_reset_tokens),
         ("W2-USR-11", r_soft_delete), ("W2-USR-22", r_own_roles)]
