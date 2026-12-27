"""Wave 4a rules: learning circles (`lc:`), written from the 2026-12-25 run (bde206e, seeds 1 and 2).

Read phase, checked against the Rust copy:
- `W4-LC-1` the 11 method/path pairs Django routes and cannot serve: Django's 500, Rust's 405 envelope; and
  `GET invite/status/<link_id>/` (a 500 on Django): the caller's own pending invitation, read from the copy, else
  400 "Invitation not found" for a link that is not the caller's;
- `W4-LC-2` an unknown circle: 400 "Learning Circle not found" where Django answered 500, the id in no circle;
- `order` (the port's choice: every list ends its order with an id; README "Choices of the port") where Django
  leaves ties to MySQL: the catalogue's member previews (leads first, then the earliest accepted, four per circle:
  Rust's are recomputed, Django's must have the same lead and acceptance keys), the roster (by `ig_karma`, then the
  earliest acceptance and the id), `user-circles/` (latest acceptance first, then the link id) and `invite/sent/`
  (unordered on Django; oldest first, then the link id): the same rows, in Rust's order.
Write phase: `rules_circles_writes` (its docstring names those rules).
"""

from __future__ import annotations

import re

from ..core import placeholders, sql
from ..wave3.rules_regions import page, path_query
from .rules_answers import NOT_ALLOWED, body, django_failed, envelope_only, ok, only, same_multiset, says
from .rules_circles_writes import RULES as WRITE_RULES
from .rules_real_data import CIRCLE_RULES as REAL_DATA_RULES

ACTIVE = "COALESCE(u.suspended_at, u.suspended_by) IS NULL"
# W4-LC-1: (method, path shape) of the 11 pairs.
BROKEN = {("PUT", "create/"), ("DELETE", "create/"), ("PUT", "list/"), ("DELETE", "list/"), ("POST", "info/<c>/"),
          ("POST", "edit/<c>/"), ("POST", "delete/<c>/"), ("PUT", "meeting/create/<c>/"),
          ("DELETE", "meeting/create/<c>/"), ("POST", "meeting/edit/<m>/"), ("POST", "meeting/delete/<m>/")}
UUID = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")


def tail(req: dict) -> str:
    return path_query(req)[0].split("/learningcircle/", 1)[1]


def r_broken_pairs(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("lc:405 "):
        return None
    shape = re.sub(r"^(meeting/(?:edit|delete)/)" + UUID.pattern, r"\1<m>", tail(req))
    shape = UUID.sub("<c>", shape)
    fine = ((req["method"], shape) in BROKEN and django_failed(dj) and says(rs, 405, NOT_ALLOWED.format(req["method"]))
            and envelope_only(diffs))
    return "W4-LC-1: a pair Django cannot serve answers 405" if fine else None


def r_unknown_circle(req, dj, rs, diffs, ctx):
    if req["name"] != "lc:info unknown":
        return None
    cid = tail(req).split("/")[1]
    gone = not sql(ctx["args"].rs_db, "SELECT 1 FROM learning_circle WHERE id = %s", cid)
    fine = gone and django_failed(dj) and says(rs, 400, "Learning Circle not found") and envelope_only(diffs)
    return "W4-LC-2: an unknown circle is 400" if fine else None


def invitation(db: str, user: str, link: str) -> dict | None:
    """The caller's pending invitation `link` as Rust shows it, or None."""
    rows = sql(db, """SELECT l.id, l.circle_id, lc.title, ig.name, IFNULL(l.lead, 'NULL'), IFNULL(inv.id, 'NULL'),
                             inv.full_name, l.created_at
                      FROM user_circle_link l JOIN learning_circle lc ON lc.id = l.circle_id
                      JOIN interest_group ig ON ig.id = lc.ig_id LEFT JOIN user inv ON inv.id = l.invited_by
                      WHERE l.user_id = %s AND l.is_invited = 1 AND l.accepted IS NULL AND l.id = %s""", user, link)
    if not rows:
        return None
    lid, cid, title, ig, lead, inv, name, at = rows[0]
    return {"link_id": lid, "circle_id": cid, "circle_title": title, "ig": ig,
            "is_lead_invite": None if lead == "NULL" else lead == "1",
            "invited_by": None if inv == "NULL" else {"user_id": inv, "full_name": name, "profile_pic": None},
            "created_at": at.replace(" ", "T") + "Z"}


def r_invite_link(req, dj, rs, diffs, ctx):
    """GET invite/status/<link_id>/."""
    if not req["name"].startswith("lc:invite-status link"):
        return None
    if not django_failed(dj):
        return None
    db, link = ctx["args"].rs_db, tail(req).split("/")[2]
    mine = invitation(db, req["meta"]["user"], link)
    if mine is None:
        fine = says(rs, 400, "Invitation not found") and envelope_only(diffs) and not sql(
            db, "SELECT 1 FROM user_circle_link WHERE id = %s AND user_id = %s", link, req["meta"]["user"])
        return "W4-LC-1: someone else's invitation is not found" if fine else None
    return "W4-LC-1: the caller's own pending invitation" if says(rs, 200, "Invitation fetched successfully") \
        and ok(rs) == mine else None


def previews(db: str, circles: list[str]) -> dict[str, list[dict]]:
    """Rust's member previews: active accepted members, leads first, then the earliest accepted, then the link."""
    if not circles:
        return {}
    rows = sql(db, f"""SELECT l.circle_id, u.id, u.full_name FROM user_circle_link l JOIN user u ON u.id = l.user_id
                       WHERE l.accepted = 1 AND {ACTIVE} AND l.circle_id IN ({placeholders(len(circles))})
                       ORDER BY l.circle_id, COALESCE(l.lead, 0) DESC, l.accepted_at, l.id""", *circles)
    out: dict[str, list[dict]] = {}
    for cid, uid, name in rows:
        if len(out.setdefault(cid, [])) < 4:
            out[cid].append({"id": uid, "full_name": name, "profile_pic": None})
    return out


def preview_keys(db: str, cid: str, users: list[str]) -> list[tuple]:
    """(lead, accepted_at) of each previewed member's accepted link, in the preview's order."""
    if not users:
        return []
    rows = dict((r[0], (r[1], r[2])) for r in sql(
        db, f"""SELECT user_id, COALESCE(`lead`, 0), IFNULL(accepted_at, '-') FROM user_circle_link
                WHERE circle_id = %s AND accepted = 1 AND user_id IN ({placeholders(len(users))})""", cid, *users))
    return [rows.get(u) for u in users]


def r_catalogue_previews(req, dj, rs, diffs, ctx):
    """The catalogue (`list/`, `create/`): Rust's four previews per card, recomputed; Django's previews hold
    members with the same lead and acceptance keys (a tie MySQL ordered as it liked)."""
    if req["method"] != "GET" or not req["name"].startswith(("lc:list", "lc:create alias list")):
        return None
    if not only(diffs, ".response.data[") or not all(".member_info[" in d["path"] for d in diffs):
        return None
    got, theirs = ok(rs), ok(dj)
    if got is None or theirs is None or [c["id"] for c in got["data"]] != [c["id"] for c in theirs["data"]]:
        return None
    db = ctx["args"].rs_db
    want = previews(db, [c["id"] for c in got["data"]])
    for mine, other in zip(got["data"], theirs["data"]):
        if mine["member_info"] != want.get(mine["id"], []):
            return None
        a = preview_keys(db, mine["id"], [m["id"] for m in mine["member_info"]])
        b = preview_keys(db, mine["id"], [m["id"] for m in other["member_info"]])
        if a != b or None in b:
            return None
    return "order: member previews tied on lead and acceptance time end with the link id"


def roster(db: str, cid: str) -> list[dict]:
    """Rust's roster: active accepted members, by `ig_karma` (every log on the group's tasks, W4-LC-11), then the
    earliest acceptance and the id."""
    rows = sql(db, f"""SELECT u.id, u.full_name, u.muid, MAX(COALESCE(l.lead, 0)),
                              (SELECT IFNULL(SUM(k.karma), 0) FROM karma_activity_log k JOIN task_list t ON t.id = k.task_id
                               WHERE t.ig_id = lc.ig_id AND k.user_id = u.id)
                       FROM user_circle_link l JOIN user u ON u.id = l.user_id JOIN learning_circle lc ON lc.id = l.circle_id
                       WHERE l.circle_id = %s AND l.accepted = 1 AND {ACTIVE}
                       GROUP BY u.id, u.full_name, u.muid, lc.ig_id ORDER BY MIN(l.accepted_at), u.id""", cid)
    members = [{"id": i, "full_name": n, "profile_pic": None, "muid": m, "ig_karma": int(k), "is_leader": lead == "1"}
               for i, n, m, lead, k in rows]
    return sorted(members, key=lambda r: -r["ig_karma"])


def r_roster(req, dj, rs, diffs, ctx):
    if req["method"] != "GET" or not req["name"].startswith("lc:members ") or not only(diffs, ".response.members["):
        return None
    got, theirs = ok(rs), ok(dj)
    if got is None or theirs is None or got["owner"] != theirs["owner"]:
        return None
    want = roster(ctx["args"].rs_db, tail(req).split("/")[1])
    karma = [m["ig_karma"] for m in theirs["members"]]
    fine = got["members"] == want and same_multiset(theirs["members"], want) and karma == sorted(karma, reverse=True)
    return "order: members tied on ig_karma end with the acceptance time and the id" if fine else None


def r_user_circles(req, dj, rs, diffs, ctx):
    if req["method"] != "GET" or not req["name"].startswith("lc:user-circles") or not only(diffs, ".response.data["):
        return None
    got, theirs = ok(rs), ok(dj)
    if got is None or theirs is None or got["pagination"] != theirs["pagination"]:
        return None
    _, q = path_query(req)
    like = f"%{q['search']}%" if q.get("search") else "%"
    rows = sql(ctx["args"].rs_db, """SELECT l.circle_id FROM user_circle_link l JOIN learning_circle lc ON lc.id = l.circle_id
                                     WHERE l.user_id = %s AND l.accepted = 1 AND lc.title LIKE %s
                                     ORDER BY l.accepted_at DESC, l.id DESC""", req["meta"]["user"], like)
    want, _ = page([r[0] for r in rows], q)
    fine = [c["circle_id"] for c in got["data"]] == want and same_multiset(got["data"], theirs["data"])
    return "order: circles joined at the same time end with the link id" if fine else None


def r_sent_invites(req, dj, rs, diffs, ctx):
    if req["method"] != "GET" or not req["name"].startswith("lc:invite-sent") or not only(diffs, ".response["):
        return None
    got, theirs = body(rs), body(dj)
    if rs["status"] != 200 or dj["status"] != 200 or not isinstance(got, list) or not same_multiset(got, theirs or []):
        return None
    ids = [r[0] for r in sql(ctx["args"].rs_db, "SELECT id FROM user_circle_link WHERE circle_id = %s AND is_invited = 1"
                                                 " ORDER BY created_at, id", tail(req).split("/")[2])]
    mine = [r["link_id"] for r in got]
    fine = mine == [i for i in ids if i in set(mine)]
    return "order: Django leaves sent invitations unordered; oldest first, then the link id" if fine else None


RULES = (("W4-LC-1-405", r_broken_pairs), ("W4-LC-2", r_unknown_circle), ("W4-LC-1-34", r_invite_link),
         ("order-previews", r_catalogue_previews), ("order-roster", r_roster), ("order-user-circles", r_user_circles),
         ("order-sent", r_sent_invites)) + WRITE_RULES + REAL_DATA_RULES
