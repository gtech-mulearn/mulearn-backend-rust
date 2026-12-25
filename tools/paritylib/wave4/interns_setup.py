"""Wave 4c intern rows shared by `in` (the intern's own workspace) and `im` (manage-interns): row builders for
teams, memberships with their Intern and Intern Lead links, tasks, timesheets, leave, monthly reviews, guild
minutes and Quest Log rows, in both copies with fixed ids; the rows an intern write checks; and the cleanup.

The parity copy's own memberships belong to accounts it does not hold, so every intern a write phase uses is a
learner this module makes one. Team codes are `W4C<seed><area letter><key>` (at most 10 characters, as the API
allows), team names `W4C<seed> <area> <key>`; titles, reasons and notes start with the MARK.
"""

from __future__ import annotations

import datetime as dt
import itertools

from ..core import sql
from .c_common import WHEN, both, day, fixed, forget, insert, mark, quoted, role

INTERN, LEAD = "Intern", "Intern Lead"
_TICK = itertools.count(1)


def stamp() -> str:
    """`WHEN` plus one more second for every row built, so a list ordered by `created_at` has no ties (Django breaks
    them in index order, Rust by id)."""
    return (dt.datetime.fromisoformat(WHEN) + dt.timedelta(seconds=next(_TICK))).strftime("%Y-%m-%d %H:%M:%S")


def code_of(seed: int, area: str) -> str:
    """The start of every team code of the area's seed (`in` -> `W4C<seed>N`, `im` -> `W4C<seed>M`, `rg` -> `W4C<seed>G`)."""
    return f"{mark(seed)}{area[1].upper()}"


def titled(seed: int, area: str) -> str:
    """The start of every task and minutes title of the area's seed."""
    return f"{mark(seed)} {area}"


def team(args, seed: int, area: str, key: str, by: str, active: int = 1, name: str | None = None) -> dict:
    """A team; `name` overrides the marked name (a team named like a legacy guild), the description stays marked."""
    tid, code = fixed(seed, area, f"team-{key}"), f"{code_of(seed, area)}{key.upper()}"[:10]
    insert(args, "intern_teams", {"id": tid, "name": name or f"{mark(seed)} {area} {key}", "code": code,
                                  "description": f"{mark(seed)} parity team {key}", "is_active": active,
                                  "deactivated_at": None if active else WHEN, "deactivated_by": None if active else by,
                                  "created_by": by, "created_at": WHEN, "updated_by": by, "updated_at": WHEN})
    return {"id": tid, "code": code, "name": name or f"{mark(seed)} {area} {key}"}


def member(args, seed: int, area: str, key: str, user_id: str, team_id: str, by: str, status: str = "ACTIVE",
           lead: bool = False, current: int = 1, join: int = -60, end: int = 60, roles: bool = True) -> str:
    """A membership row (join and end days from today, UTC) and, unless `roles` is False, the verified Intern link
    (and Intern Lead for a lead). A row that is not current gets no links."""
    lid = fixed(seed, area, f"uitl-{key}")
    insert(args, "user_intern_team_link", {
        "id": lid, "user_id": user_id, "team_id": team_id, "intern_status": status, "previous_intern_status":
        "ACTIVE" if status == "ON_LEAVE" else None, "status_reason": f"{mark(seed)} {status.lower()}"
        if status == "AT_RISK" else None, "exit_reason": None if current else f"{mark(seed)} moved on",
        "is_current": current, "join_date": day(join), "end_date": day(end), "created_by": by, "created_at": stamp(),
        "updated_by": by, "updated_at": WHEN})
    if roles and current:
        role(args, seed, area, f"intern-{key}", user_id, INTERN)
        if lead:
            role(args, seed, area, f"lead-{key}", user_id, LEAD)
    return lid


def hashtag(code: str, name: str) -> str:
    return f"#intern-{code.lower()}-{name}"


def task(args, seed: int, area: str, key: str, user_id: str, t: dict | None, by: str, status: str = "NOT_STARTED",
         verified: int = 0, karma: int = 0, deadline: int = 7, complexity: str = "LOW") -> str:
    """A task of `t` (a `team` dict, or None for a task from before teams)."""
    tid, when = fixed(seed, area, f"task-{key}"), day(deadline)
    insert(args, "intern_task", {
        "id": tid, "title": f"{titled(seed, area)} task {key}", "description": f"{mark(seed)} build the {key} screen",
        "assigned_to": user_id, "team_id": t["id"] if t else None, "category": "Frontend",
        "hashtag": hashtag(t["code"], f"{key}-screen") if t else None, "status": status, "complexity": complexity,
        "deadline": when, "iso_week": str(dt.date.fromisoformat(when).isocalendar()[1]),
        "is_archived": 0, "created_by": by, "created_at": stamp(), "updated_by": by, "updated_at": WHEN,
        "karma_awarded": karma, "output_link": "https://github.com/w4c/parity" if status != "NOT_STARTED" else None,
        "is_verified": verified, "verified_by_id": by if verified else None, "remark": None})
    return tid


def timesheet(args, seed: int, area: str, key: str, user_id: str, team_id: str, entry: str, by: str | None = None,
              tasks: str = "[]") -> str:
    tid = fixed(seed, area, f"ts-{key}")
    insert(args, "intern_daily_timesheet", {
        "id": tid, "user_id": user_id, "team_id": team_id, "entry_date": entry,
        "description": f"{mark(seed)} worked on the login screen and fixed the form checks today", "hours": "6.50",
        "task": tasks, "blockers": None, "end_of_day_note": f"{mark(seed)} done", "edit_reason": None,
        "reviewed_by": by, "reviewed_at": WHEN if by else None, "review_note": f"{mark(seed)} fine" if by else None,
        "created_by": user_id, "created_at": stamp(), "updated_by": user_id, "updated_at": WHEN})
    return tid


def leave(args, seed: int, area: str, key: str, user_id: str, team_id: str, kind: str, start: int, end: int,
          status: str = "PENDING", by: str | None = None) -> str:
    lid = fixed(seed, area, f"leave-{key}")
    insert(args, "intern_leave_request", {
        "id": lid, "user_id": user_id, "team_id": team_id, "leave_type": kind, "start_date": day(start),
        "end_date": day(end), "duration_days": end - start + 1, "reason": f"{mark(seed)} {kind.lower()} leave",
        "status": status, "reviewed_by": by if status in ("APPROVED", "REJECTED") else None,
        "reviewed_at": WHEN if status in ("APPROVED", "REJECTED") else None, "review_note": None,
        "created_at": stamp(), "updated_at": WHEN, "created_by": user_id, "updated_by": user_id})
    return lid


def review(args, seed: int, area: str, key: str, user_id: str, team_id: str, year: int, month: int,
           status: str = "PENDING", by: str | None = None) -> str:
    rid = fixed(seed, area, f"mr-{key}")
    last = {2: 28, 4: 30, 6: 30, 9: 30, 11: 30}.get(month, 31)
    insert(args, "intern_monthly_review", {
        "id": rid, "user_id": user_id, "team_id": team_id, "year": year, "month": month,
        "period_start": f"{year}-{month:02d}-01", "period_end": f"{year}-{month:02d}-{last}", "tasks_completed": "[]",
        "monthly_review": f"{mark(seed)} a month of forms and tests", "task_remarks": "[]",
        "blockers": None, "suggestions": None, "status": status, "reviewed_by": by if status != "PENDING" else None,
        "reviewed_at": WHEN if status != "PENDING" else None,
        "review_note": f"{mark(seed)} redo it" if status == "REJECTED" else None,
        "created_by": user_id, "created_at": stamp(), "updated_by": user_id, "updated_at": WHEN})
    return rid


def minute(args, seed: int, area: str, key: str, guild: str, date: str, by: str) -> str:
    mid = fixed(seed, area, f"min-{key}")
    insert(args, "intern_guild_minute", {
        "id": mid, "guild": guild, "date": date, "title": f"{titled(seed, area)} sync {key}",
        "minutes": f"{mark(seed)} we planned the sprint", "created_by": by, "created_at": stamp(),
        "updated_by": by, "updated_at": WHEN})
    return mid


def quest(args, seed: int, area: str, key: str, user_id: str, karma: int, source: str, tag: str, team_id: str,
          by: str, task_id: str | None = None) -> None:
    insert(args, "intern_karma_activity_log", {
        "id": fixed(seed, area, f"kl-{key}"), "user_id": user_id, "karma": karma, "task_id": task_id,
        "hashtag": tag, "source": source, "team_id": team_id, "awarded_by": by if karma else None,
        "created_by": by, "created_at": stamp(), "updated_by": by, "updated_at": WHEN})


def wallets(db: str, ids: list[str]) -> list[list[str]]:
    return sql(db, f"SELECT user_id, karma, IFNULL(karma_last_updated_at, '') FROM wallet WHERE user_id IN ({quoted(ids)})")


def restore_wallets(args, snap: list[list[str]]) -> None:
    for user, karma, when in snap:
        both(args, "UPDATE wallet SET karma = %s, karma_last_updated_at = " + ("%s" if when else "NULL")
             + " WHERE user_id = %s", karma, *([when] if when else []), user)


def teams_of(seed: int, area: str) -> str:
    """Every team of the area's seed, the setup's and those a request made."""
    return f"SELECT id FROM intern_teams WHERE code LIKE '{code_of(seed, area)}%'"


# The rows of the area's users and teams; the area's own parts follow with UNION ALL.
ROWS = """SELECT 'team', t.code, CONCAT_WS('|', t.name, IFNULL(t.description, '-'), t.is_active,
                 IF(t.deactivated_at IS NULL, '-', 'off'), IFNULL(t.deactivated_by, '-'), t.updated_by)
          FROM intern_teams t WHERE t.code LIKE '{m}%'
          UNION ALL SELECT 'uitl', l.user_id, CONCAT_WS('|', t.code, l.intern_status, IFNULL(l.previous_intern_status, '-'),
                 IFNULL(l.status_reason, '-'), IFNULL(l.exit_reason, '-'), l.is_current, l.join_date, l.end_date,
                 l.updated_by) FROM user_intern_team_link l JOIN intern_teams t ON t.id = l.team_id
          WHERE l.user_id IN ({u}) OR t.code LIKE '{m}%'
          UNION ALL SELECT 'role', l.user_id, CONCAT_WS('|', r.title, l.verified, l.is_active) FROM user_role_link l
          JOIN role r ON r.id = l.role_id WHERE l.user_id IN ({u})
          UNION ALL SELECT 'task', k.title, CONCAT_WS('|', k.assigned_to, IFNULL(t.code, '-'), k.category,
                 IFNULL(k.hashtag, '-'), k.status, k.complexity, k.deadline, k.iso_week, k.is_archived,
                 IFNULL(k.karma_awarded, '-'), IFNULL(k.output_link, '-'), IFNULL(k.is_verified, '-'),
                 IFNULL(k.verified_by_id, '-'), IFNULL(k.remark, '-'), LEFT(k.description, 60), k.updated_by)
          FROM intern_task k LEFT JOIN intern_teams t ON t.id = k.team_id
          WHERE k.assigned_to IN ({u}) OR t.code LIKE '{m}%' OR k.title LIKE '{t}%'
          UNION ALL SELECT 'ts', s.user_id, CONCAT_WS('|', IFNULL(t.code, '-'), s.entry_date, LEFT(s.description, 60),
                 s.hours, IFNULL(CAST(s.task AS CHAR), '-'), IFNULL(s.blockers, '-'), IFNULL(s.end_of_day_note, '-'),
                 IFNULL(s.edit_reason, '-'), IFNULL(s.reviewed_by, '-'), IFNULL(s.review_note, '-'), s.updated_by)
          FROM intern_daily_timesheet s LEFT JOIN intern_teams t ON t.id = s.team_id WHERE s.user_id IN ({u})
          UNION ALL SELECT 'leave', v.user_id, CONCAT_WS('|', IFNULL(t.code, '-'), v.leave_type, v.start_date,
                 v.end_date, v.duration_days, LEFT(v.reason, 60), v.status, IFNULL(v.reviewed_by, '-'),
                 IFNULL(v.review_note, '-'), v.updated_by)
          FROM intern_leave_request v LEFT JOIN intern_teams t ON t.id = v.team_id WHERE v.user_id IN ({u})
          UNION ALL SELECT 'mr', r.user_id, CONCAT_WS('|', IFNULL(t.code, '-'), r.year, r.month, r.status,
                 LEFT(r.monthly_review, 60), IFNULL(r.blockers, '-'), IFNULL(r.suggestions, '-'),
                 IFNULL(r.reviewed_by, '-'), IFNULL(r.review_note, '-'), r.period_start, r.period_end)
          FROM intern_monthly_review r LEFT JOIN intern_teams t ON t.id = r.team_id WHERE r.user_id IN ({u})
          UNION ALL SELECT 'min', g.title, CONCAT_WS('|', g.guild, g.date, LEFT(g.minutes, 60), g.created_by,
                 g.updated_by) FROM intern_guild_minute g WHERE g.title LIKE '{t}%' OR g.created_by IN ({u})
          UNION ALL SELECT 'hist', h.user_id, CONCAT_WS('|', h.entity_type, h.action, IFNULL(t.code, '-'),
                 IFNULL(f.code, '-'), IFNULL(h.reason, '-'), IFNULL(h.action_by, '-'), h.action_by_role)
          FROM intern_history h LEFT JOIN intern_teams t ON t.id = h.team_id
          LEFT JOIN intern_teams f ON f.id = h.from_team_id WHERE h.user_id IN ({u})
          UNION ALL SELECT 'kl', q.user_id, CONCAT_WS('|', q.karma, IFNULL(k.title, '-'), q.hashtag, q.source,
                 IFNULL(t.code, '-'), IFNULL(q.awarded_by, '-'))
          FROM intern_karma_activity_log q LEFT JOIN intern_task k ON k.id = q.task_id
          LEFT JOIN intern_teams t ON t.id = q.team_id WHERE q.user_id IN ({u})
          UNION ALL SELECT 'wallet', w.user_id, w.karma FROM wallet w WHERE w.user_id IN ({u})
          UNION ALL SELECT 'sal', x.actor_user_id, CONCAT_WS('|', x.action_type, IFNULL(x.subject_user_id, '-'),
                 x.entity_name) FROM system_action_log x
          WHERE x.actor_user_id IN ({u}) OR x.subject_user_id IN ({u})
          UNION ALL SELECT 'note', n.user_id, CONCAT_WS('|', n.title, LEFT(n.description, 80), IFNULL(n.type, '-'))
          FROM notification n WHERE n.user_id IN ({u})"""


def world_rows(db: str, seed: int, area: str, users: list[str], more: str = "") -> list[list[str]]:
    """The rows above for the area's users and teams; `more`: further UNION ALL parts."""
    return sql(db, (ROWS + more + " ORDER BY 1, 2, 3").format(u=quoted(users), m=code_of(seed, area),
                                                          t=titled(seed, area)))


def forget_world(args, seed: int, area: str, users: list[str], snap: list[list[str]], first: tuple = ()) -> None:
    """Remove what the area's intern setup and requests made for `users` and the area's teams, in both copies,
    then put the users' wallets back. `first` runs before (the area's own rows)."""
    u, t, m, c = quoted(users), teams_of(seed, area), titled(seed, area), code_of(seed, area)
    forget(args, *first,
           f"DELETE FROM notification WHERE user_id IN ({u}) OR created_by IN ({u}) OR actor_id IN ({u})",
           f"DELETE FROM system_action_log WHERE actor_user_id IN ({u}) OR subject_user_id IN ({u})",
           f"DELETE FROM intern_karma_activity_log WHERE user_id IN ({u})",
           f"DELETE FROM intern_history WHERE user_id IN ({u}) OR team_id IN ({t}) OR from_team_id IN ({t})",
           f"DELETE FROM intern_daily_timesheet WHERE user_id IN ({u})",
           f"DELETE FROM intern_leave_request WHERE user_id IN ({u})",
           f"DELETE FROM intern_monthly_review WHERE user_id IN ({u})",
           f"DELETE FROM intern_guild_minute WHERE title LIKE '{m}%' OR created_by IN ({u})",
           f"DELETE FROM intern_task WHERE assigned_to IN ({u}) OR team_id IN ({t}) OR title LIKE '{m}%'",
           f"DELETE FROM user_intern_team_link WHERE user_id IN ({u}) OR team_id IN ({t})",
           f"""DELETE l FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id IN ({u})
               AND r.title NOT IN ('Student', 'Mulearner')""",
           f"DELETE FROM intern_teams WHERE code LIKE '{c}%'")
    restore_wallets(args, snap)
