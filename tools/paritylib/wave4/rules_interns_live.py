"""INTENDED rules for wave 4c's `in:` requests answered from the copy's own membership rows, not from the setup's
(`rules_interns` covers the setup members). On the dev clone the Admin holds a real intern membership, so the
overview of `in:admin` reads real rows, which the run leaves untouched; both answers are recomputed from the copies.

- `W4-INT-18` the overview of a caller outside the setup members: Rust counts the caller's team (current members
  holding a held Intern or Intern Lead role), shows the current membership's own `join_date` and counts the
  verified tasks of the current team (F-Q8); Django counted every current member of every team whose person
  holds the role, showed the first membership's creation day and counted every COMPLETED task of the caller's.
"""

from __future__ import annotations

from ..core import sql
from .rules_answers import ok

HELD = "l.verified = 1 AND l.is_active = 1 AND l.revoked_at IS NULL"
FIELDS = {".response.join_date", ".response.completed_tasks", ".response.total_interns"}


def rust_overview(db: str, uid: str) -> dict | None:
    """`overview::status`'s numbers: the current membership's team and join date, the team's current members
    holding a held member role (exact titles), the caller's verified tasks in that team."""
    link = sql(db, """SELECT team_id, join_date FROM user_intern_team_link WHERE user_id = %s AND is_current = 1
                      ORDER BY id LIMIT 1""", uid)
    if not link:
        return None
    team, joined = link[0]
    (total, done), = sql(db, f"""SELECT
        (SELECT COUNT(*) FROM user_intern_team_link m WHERE m.team_id = %s AND m.is_current = 1 AND EXISTS (
            SELECT 1 FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = m.user_id AND {HELD}
              AND r.title COLLATE utf8mb4_bin IN ('Intern', 'Intern Lead'))),
        (SELECT COUNT(*) FROM intern_task WHERE assigned_to = %s AND team_id = %s AND is_verified = 1)""",
                         team, uid, team)
    return {"team": team, "join_date": joined, "total_interns": int(total), "completed_tasks": int(done)}


def django_overview(db: str, uid: str) -> dict:
    """`InternOverviewStatusAPI`'s numbers: every current row whose person holds Intern or Intern Lead (any link),
    the day of the caller's first membership row, the caller's COMPLETED tasks of any team."""
    (total, first, done), = sql(db, """SELECT
        (SELECT COUNT(*) FROM user_intern_team_link m WHERE m.is_current = 1 AND EXISTS (
            SELECT 1 FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = m.user_id
              AND r.title IN ('Intern', 'Intern Lead'))),
        (SELECT IFNULL(DATE(MIN(created_at)), 'NULL') FROM user_intern_team_link WHERE user_id = %s),
        (SELECT COUNT(*) FROM intern_task WHERE assigned_to = %s AND status = 'COMPLETED')""", uid, uid)
    return {"join_date": None if first == "NULL" else first, "total_interns": int(total), "completed_tasks": int(done)}


def r_overview_live(req, dj, rs, diffs, ctx):
    """W4-INT-18 for a caller with a real membership (not one of the setup's members)."""
    if req["method"] != "GET" or not req["path"].endswith("/intern/overview/status/"):
        return None
    a, b, uid = ok(dj), ok(rs), req["meta"]["user"]
    if not a or not b or uid is None or not diffs or not {d["path"] for d in diffs} <= FIELDS:
        return None
    mine = rust_overview(ctx["args"].rs_db, uid)
    if mine is None or (b.get("team") or {}).get("id") != mine["team"]:
        return None
    theirs = django_overview(ctx["args"].dj_db, uid)
    keys = ("join_date", "total_interns", "completed_tasks")
    if any(b.get(k) != mine[k] for k in keys) or any(a.get(k) != theirs[k] for k in keys):
        return None
    return (f"the caller's team: {mine['total_interns']} member(s), joined {mine['join_date']} (Django: every "
            f"team's {theirs['total_interns']}, first joined {theirs['join_date']})")


RULES = (("W4-INT-18", r_overview_live),)
