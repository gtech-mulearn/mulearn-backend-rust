"""The intended differences: one rule per logged number. A rule explains one diff item when the item
is exactly what that difference predicts; it decides from Django's copy (`mu_jobs_dj`) after the job,
never from the Rust copy, so a Rust bug cannot explain itself.

Four logged differences leave nothing in the data on a successful run and so never explain an item:
W5-CEL-12 (locks), W5-CEL-19 (one transaction), W5-CEL-3 (only for a range over 31 days; the harness
uses 7) and the media cleanup's keyset paging (step 2 removes nothing with both workers dead).
"""

from __future__ import annotations

import functools
from datetime import datetime, timedelta

from . import db
from .diff import UNCHANGED, stamp

SYSTEM = "00000000-0000-4000-8000-000000000001"
HELD = ("SELECT DISTINCT l.user_id FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.verified = 1 "
        "AND l.is_active = 1 AND l.revoked_at IS NULL AND r.title IN ({})")
CIRCLES = """SELECT c.id, COALESCE(k.total, 0),
       ROW_NUMBER() OVER (ORDER BY COALESCE(k.total, 0) DESC, c.created_at, c.id)
FROM learning_circle c LEFT JOIN (
    SELECT ucl.circle_id, SUM(kal.karma) AS total FROM user_circle_link ucl
    JOIN learning_circle lc ON lc.id = ucl.circle_id
    JOIN karma_activity_log kal ON kal.user_id = ucl.user_id AND kal.appraiser_approved = 1
    JOIN task_list t ON t.id = kal.task_id AND t.ig_id = lc.ig_id
    WHERE ucl.accepted = 1 GROUP BY ucl.circle_id) k ON k.circle_id = c.id"""
BACKLOG = timedelta(hours=48)


class Ctx:
    """What the rules read: Django's copy after the job, and when Django ran it."""

    def __init__(self, job: str, dbname: str, now: datetime, today, kwargs: dict):
        self.job, self.db, self.now, self.today, self.kwargs = job, dbname, now, today, kwargs

    @functools.cache
    def held(self, *titles: str) -> frozenset:
        return frozenset(r[0] for r in db.rows(self.db, HELD.format(", ".join(f"'{t}'" for t in titles))))

    @functools.cache
    def wfh_today(self) -> frozenset:
        return frozenset(r[0] for r in db.rows(self.db, "SELECT user_id FROM intern_leave_request WHERE status = "
                                                        f"'APPROVED' AND leave_type = 'WFH' AND start_date <= "
                                                        f"'{self.today}' AND end_date >= '{self.today}'"))

    @functools.cache
    def circles(self) -> dict[str, tuple[str, str]]:
        return {r[0]: (r[1], r[2]) for r in db.rows(self.db, CIRCLES)}

    @functools.cache
    def expired_grants(self) -> tuple[frozenset, frozenset, tuple]:
        found = db.rows(self.db, "SELECT g.application_id, a.user_id, g.scope_type, g.expires_at FROM "
                                 "mentor_scope_grant g JOIN mentor_application a ON a.id = g.application_id WHERE "
                                 f"g.expires_at < '{self.now:%Y-%m-%d %H:%M:%S}'")
        return frozenset(r[0] for r in found), frozenset(r[1] for r in found), tuple(map(tuple, found))

    @functools.cache
    def query(self, sql: str) -> tuple:
        return tuple(map(tuple, db.rows(self.db, sql)))

    def old(self, deadline: datetime | None) -> bool:
        """Whether a deadline passed more than 48 hours before the run (W5-CEL-5)."""
        return deadline is not None and deadline <= self.now - BACKLOG


def new_note(item) -> bool:
    return item["kind"] == "only" and item["op"] == "add" and item["side"] == "dj" and item["table"] == "notification"


def int5(item, ctx: Ctx) -> bool:
    """A tenure end's history row: Django has no actor, Rust the system user."""
    return (ctx.job == "tenure_end" and item["kind"] == "col" and item["table"] == "intern_history"
            and item["col"] == "action_by" and item["dj"] == "NULL" and item["rs"] == SYSTEM)


def int7(item, ctx: Ctx) -> bool:
    """The intern jobs take only verified, active, unrevoked role links; Django took any."""
    if ctx.job not in ("daily_status", "tenure_end"):
        return False
    members = ctx.held("Intern", "Intern Lead")
    row = item.get("row") or {}
    if item["kind"] == "only" and item["side"] == "dj" and item["table"] in ("user_intern_team_link", "intern_history"):
        return row.get("user_id") not in members
    if ctx.job == "tenure_end" and new_note(item):
        link = ctx.query(f"SELECT user_id FROM user_intern_team_link WHERE id = '{row.get('entity_id')}'")
        told = ctx.held("Admins") | ctx.held("Intern Lead")
        return row.get("user_id") not in told or (bool(link) and link[0][0] not in members)
    return False


def int20(item, ctx: Ctx) -> bool:
    """A work-from-home day is not leave."""
    return (ctx.job == "daily_status" and item["kind"] == "only" and item["table"] == "user_intern_team_link"
            and (item.get("row") or {}).get("user_id") in ctx.wfh_today())


def int27(item, ctx: Ctx) -> bool:
    """A task waiting for review does not become OVERDUE."""
    status = (item.get("cols") or {}).get("status")
    return (ctx.job == "task_deadlines" and item["kind"] == "only" and item["side"] == "dj"
            and item["table"] == "intern_task" and status == ("WAITING_FOR_REVIEW", "OVERDUE"))


def men25(item, ctx: Ctx) -> bool:
    """A grant expiry revokes the whole application, as the revoke route does."""
    if ctx.job != "grants" or item["kind"] not in ("only", "col"):
        return False
    if item["kind"] == "only" and item["side"] != "rs":
        return False
    apps, users, _ = ctx.expired_grants()
    row = item.get("row") or {}
    return {
        "mentor_application": item["key"][0] in apps,
        "mentor_scope_grant": row.get("application_id") in apps,
        "user_role_link": row.get("user_id") in users,
        "user_ig_link": row.get("user_id") in users,
        "user_settings": row.get("user_id") in users,
        "system_action_log": row.get("subject_user_id") in users,
    }.get(item["table"], False)


def deadline(item, ctx: Ctx) -> datetime | None:
    """The passed deadline a notification is about, read from Django's copy."""
    row = item["row"]
    user, text = row.get("user_id", ""), row.get("description", "")
    if ctx.job == "applications":
        found = ctx.query(f"SELECT mentor_tier, nomination_expires_at FROM mentor_application WHERE user_id = '{user}' "
                          f"AND nomination_expires_at < '{ctx.now:%Y-%m-%d %H:%M:%S}'")
        hits = [stamp(at) for tier, at in found if f"Your {tier} mentor" in text]
    elif ctx.job == "grants":
        hits = [stamp(at) for _, u, scope, at in ctx.expired_grants()[2] if u == user and f"Your {scope} " in text]
    elif ctx.job == "stale_jobs":
        found = ctx.query(f"SELECT title, expires_at FROM company_jobs WHERE created_by = '{user}' "
                          f"AND expires_at < '{ctx.now:%Y-%m-%d %H:%M:%S}'")
        hits = [stamp(at) for title, at in found if f'"{title}"' in text]
    elif ctx.job == "tenure_end":
        found = ctx.query(f"SELECT end_date FROM user_intern_team_link WHERE id = '{row.get('entity_id')}'")
        hits = [datetime.fromisoformat(found[0][0]) + timedelta(hours=18, minutes=30)] if found else []
    else:
        return None
    hits = [h for h in hits if h is not None]
    return max(hits) if len(set(hits)) == 1 else None


def cel5(item, ctx: Ctx) -> bool:
    """The first run notifies only rows whose deadline passed in the last 48 hours."""
    return new_note(item) and ctx.old(deadline(item, ctx))


def circle_rank(item, ctx: Ctx, tie_order: bool) -> bool:
    """A rank Rust got right: the place by approved totals, ties by created_at, id. It is a tie-order
    difference (W5-CEL-14) when Django's own totals put the circle in the same place under that
    order, and a totals difference (W5-CEL-13) when they do not."""
    if (ctx.job != "circle_aggregates" or item["kind"] != "col" or item["table"] != "learning_circle"
            or item["col"] != "cached_rank"):
        return False
    want = ctx.circles().get(item["key"][0])
    by_django_totals = ctx.query("SELECT id, ROW_NUMBER() OVER (ORDER BY cached_total_karma DESC, created_at, id) "
                                 "FROM learning_circle")
    place = dict(by_django_totals).get(item["key"][0])
    if want is None or item["rs_row"].get("cached_rank") != want[1]:
        return False
    return (place == want[1]) == tie_order


def cel13(item, ctx: Ctx) -> bool:
    """Circle totals count approved karma only (and ranks follow those totals)."""
    if ctx.job == "circle_aggregates" and item["kind"] == "col" and item["col"] == "cached_total_karma":
        want = ctx.circles().get(item["key"][0])
        return want is not None and item["rs_row"].get("cached_total_karma") == want[0]
    return circle_rank(item, ctx, tie_order=False)


def cel14(item, ctx: Ctx) -> bool:
    """Equal totals rank by created_at, id; Django's order was whatever MySQL returned."""
    return circle_rank(item, ctx, tie_order=True)


def cel3(item, ctx: Ctx) -> bool:
    """The bulk check takes at most 31 days a run (one run at a time leaves no data of its own)."""
    if ctx.job != "bulk_achievements":
        return False
    span = (datetime.fromisoformat(ctx.kwargs["date_to_str"]) - datetime.fromisoformat(ctx.kwargs["date_from_str"]))
    return span.days + 1 > 31 and item["kind"] == "only" and item["side"] == "dj"


def events_one_run(item, ctx: Ctx) -> bool:
    """README 'events': a published event that already ended completes in one Rust run."""
    return (ctx.job == "events" and item["kind"] == "col" and item["col"] == "status" and item["rs"] == "completed"
            and item["dj"] in (UNCHANGED, "ongoing") and item["old"] == "published")


def keyset(item, ctx: Ctx) -> bool:
    """Media cleanup pages DELETING assets by (updated_at, id): the same rows, so never an item."""
    return False


def never(item, ctx: Ctx) -> bool:
    return False


RULES = [
    ("W4-INT-5", int5), ("W4-INT-20", int20), ("W4-INT-27", int27), ("W4-INT-7", int7), ("W4-MEN-25", men25),
    ("W5-CEL-13", cel13), ("W5-CEL-14", cel14), ("W5-CEL-5", cel5), ("W5-CEL-3", cel3), ("W5-CEL-12", never),
    ("W5-CEL-19", never), ("events", events_one_run), ("keyset", keyset),
]


def explain(item, ctx: Ctx) -> str | None:
    """The first rule that explains `item`, or None."""
    for code, rule in RULES:
        if rule(item, ctx):
            return code
    return None
