"""Wave 1 rules for events and calendars (W1-B8, B9, B11, B33, B39)."""

from __future__ import annotations

import datetime as dt
import re

from ..core import call, canon, diff, norm, only_paths, placeholders, sql
from .oracle import column, db, ids, is_error, ok, query_of, response, same_rows, viewer_of, visible

BUCKETS = ("upcoming", "ongoing", "completed")
SHOWN = {"SCHEDULED", "COMPLETED", "CANCELLED", "REJECTED"}
INVALID_MONTH = "Invalid month provided."
# A cached answer may be up to 60 s old: a session starting that close to now may sit in either bucket.
SLACK_S = 120


def lists(res: dict, part: str | None = None) -> dict[str, list]:
    r = response(res) or {}
    r = r.get(part, {}) if part else r
    return {b: r.get(b, []) for b in BUCKETS} if isinstance(r, dict) else {}


def everything(buckets: dict[str, list]) -> dict[str, dict]:
    return {row["id"]: row for b in BUCKETS for row in buckets.get(b, [])}


def r_b8_sessions(req, dj, rs, diffs, ctx):
    """Public session calendars: the dashboard's statuses and buckets, ordered by start then id."""
    if not req["name"].startswith("cal-sessions:") or not ok(dj, rs):
        return None
    a, b = lists(dj), lists(rs)
    all_a, all_b = everything(a), everything(b)
    union = sorted(set(all_a) | set(all_b))
    if not union:
        return None
    facts = {r[0]: (r[1], r[2], int(r[3])) for r in sql(db(ctx), f"""
        SELECT id, status, CAST(starts_at AS CHAR),
               TIMESTAMPDIFF(SECOND, UTC_TIMESTAMP(), starts_at)
        FROM mentorship_session WHERE id IN ({placeholders(len(union))})""", *union)}
    if set(all_b) != {i for i in all_a if facts[i][0] in SHOWN}:
        return None
    if any(canon(norm(all_a[i])) != canon(norm(row)) for i, row in all_b.items()):
        return None
    for bucket, rows in b.items():
        for row in rows:
            status, _, ahead = facts[row["id"]]
            want = "completed" if status != "SCHEDULED" else ("upcoming" if ahead > 0 else "ongoing")
            if want != bucket and not (status == "SCHEDULED" and abs(ahead) <= SLACK_S):
                return None
        if ids(rows) != sorted(ids(rows), key=lambda i: (facts[i][1], i)):
            return None
    hidden = len(all_a) - len(all_b)
    return f"{hidden} request/pending session(s) left out; buckets by the dashboard rule; start, id order"


def bad_month(text: str) -> bool:
    m = re.fullmatch(r"(\d{4})-(\d{1,2})", text)
    return not m or not 1 <= int(m.group(2)) <= 12 or m.group(1) == "0000"


def r_b9_month(req, dj, rs, diffs, ctx):
    """A malformed month is a 400; Django ignored it."""
    month = query_of(req).get("month")
    if not req["name"].startswith("cal-") or not month or not bad_month(month):
        return None
    if dj["status"] == 200 and is_error(rs, 400, INVALID_MONTH):
        return f"month={month!r}: Django ignored it, Rust 400"
    return None


def sessions_reordered(dj: dict, rs: dict) -> bool:
    """The dashboard calendar's sessions: Django's rows in each bucket, ordered by start then id (W1-B9; Django's
    ties fell in the order the index gave)."""
    a, b = lists(dj, "sessions"), lists(rs, "sessions")
    return all(same_rows(a[x], b[x]) and b[x] == sorted(b[x], key=lambda r: (r["starts_at"], r["id"])) for x in BUCKETS)


def r_b33_calendars(req, dj, rs, diffs, ctx):
    """Event calendars list what the viewer may see (ADR 0030), ordered by start then id (W1-B9)."""
    dashboard = req["name"].startswith("dash-calendar")
    if not (dashboard or req["name"].startswith("cal-events:")) or not ok(dj, rs):
        return None
    if dashboard and not only_paths(diffs, ".response.events", ".response.sessions"):
        return None
    if dashboard and not sessions_reordered(dj, rs):
        return None
    part = "events" if dashboard else None
    a, b = lists(dj, part), lists(rs, part)
    viewer = viewer_of(req)
    seen = visible(ctx, sorted(set(everything(a)) | set(everything(b))), viewer)
    for bucket in BUCKETS:
        want = [row for row in a[bucket] if row["id"] in seen]
        if not same_rows(want, b[bucket]):
            return None
        if b[bucket] != sorted(b[bucket], key=lambda r: (r["start"], r["id"])):
            return None
    hidden = sum(len(a[x]) - len(b[x]) for x in BUCKETS)
    who = "a logged-in viewer" if viewer else "an anonymous viewer"
    return f"{hidden} event(s) {who} may not see left out; start, id order"


def r_b11_token(req, dj, rs, diffs, ctx):
    if req["name"] != "dash-calendar:bad-token" or dj["status"] != 401:
        return None
    j = rs["json"]
    if rs["status"] == 403 and isinstance(j, dict) and j.get("statusCode") == 1000:
        return "a refused token: Django 401, Rust 403/1000 like every route"
    return None


DEFAULT_PAGE_SIZE = 10  # platform::pagination, and Django's paginator
ACTIVE = "deleted_at IS NULL AND status IN ('published', 'ongoing') AND end_datetime >= UTC_TIMESTAMP()"


def r_b33_list(req, dj, rs, diffs, ctx):
    """The public list with a login also shows the viewer's own scoped events."""
    viewer = viewer_of(req)
    if req["name"] not in ("events:viewer", "events-featured:viewer") or not viewer or not ok(dj, rs):
        return None
    if not only_paths(diffs, ".response.pagination", ".response.data"):
        return None
    featured = " AND is_featured = 1" if "featured" in req["name"] else ""
    order = [r[0] for r in sql(db(ctx), f"SELECT id FROM events WHERE {ACTIVE}{featured} "
                                        "ORDER BY start_datetime DESC, id")]
    seen = visible(ctx, order, viewer)
    mine = [i for i in order if i in seen]
    a, b = response(dj), response(rs)
    if b["pagination"]["count"] != len(mine) or a["pagination"]["count"] != len(visible(ctx, order, None)):
        return None
    per_page = int(query_of(req).get("perPage") or DEFAULT_PAGE_SIZE)
    if ids(b["data"]) != mine[:len(b["data"])] or len(b["data"]) != min(len(mine), per_page):
        return None
    extra = len(mine) - a["pagination"]["count"]
    return f"{extra} scoped event(s) of the viewer's own groups added"


def r_b33_detail(req, dj, rs, diffs, ctx):
    """Django's public detail shows global events only, to everyone; Rust also shows a logged-in
    viewer the active events of their own groups (ADR 0030)."""
    viewer, event = viewer_of(req), req["meta"].get("event")
    if req["name"] != "event:viewer" or not viewer or rs["status"] != 200 or not is_error(dj, 400, "Event not found."):
        return None
    scoped = column(f"SELECT id FROM events WHERE id = %s AND scope <> 'global' AND {ACTIVE}", ctx, event)
    if not scoped or event not in visible(ctx, scoped, viewer) or (response(rs) or {}).get("id") != event:
        return None
    return "an event of the viewer's own group: Django's public detail shows global events only"


def real(day: str) -> bool:
    try:
        dt.date.fromisoformat(day)
        return True
    except ValueError:
        return False


def r_b39_date(req, dj, rs, diffs, ctx):
    q = query_of(req)
    day = q.get("start_date") or q.get("end_date") or ""
    if dj["status"] != 500 or rs["status"] != 200 or not re.fullmatch(r"\d{4}-\d{2}-\d{2}", day) or real(day):
        return None
    plain = dict(req, path=req["path"].split("?")[0])
    if diff(norm(call(ctx["args"].rust, plain)["json"]), norm(rs["json"])):
        return None
    return f"impossible date {day}: Django 500, Rust ignores it (same answer as without it)"


RULES = [("W1-B8", r_b8_sessions), ("W1-B9", r_b9_month), ("W1-B33", r_b33_calendars), ("W1-B11", r_b11_token),
         ("W1-B33", r_b33_list), ("W1-B33", r_b33_detail), ("W1-B39", r_b39_date)]
