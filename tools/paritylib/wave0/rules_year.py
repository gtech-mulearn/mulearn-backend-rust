"""Django PR #3494 (open, not on dev): the profile edit form shows the newest College link's graduation year.

Rust ports the PR, so its GET and PATCH answers on dashboard/profile/ carry `graduation_year`; the Django
baseline (dev) has no such key. `with_year` checks Rust's year against the database, sets it aside, and judges
what is left with the wave's other rules, so a request that differs only by the year, or by the year and an
intended difference, is INTENDED and nothing else is.
"""

from __future__ import annotations

from ..core import sql

PATH = "/api/v1/dashboard/profile/"
KEY = "graduation_year"
YEAR = "graduation year of the newest College link (Django PR #3494, not on dev)"


def newest_year(db: str, uid: str) -> str | None:
    """The user's newest College link's year, empty as none (`graduation_year or None`), as the PR reads it."""
    rows = sql(db, """SELECT IFNULL(l.graduation_year, '') FROM user_organization_link l
                      JOIN organization o ON o.id = l.org_id
                      WHERE l.user_id = %s AND o.org_type = 'College'
                      ORDER BY l.created_at DESC, l.id DESC LIMIT 1""", uid)
    return (rows[0][0] or None) if rows else None


def year_aside(req, dj, rs, diffs, ctx):
    """`(dj, rs, diffs)` without a correct PR #3494 year in Rust's answer, or None when there is no such year."""
    if req["path"] != PATH or req["method"] not in ("GET", "PATCH") or rs["status"] != 200:
        return None
    body = rs["json"].get("response") if isinstance(rs["json"], dict) else None
    mine = [d for d in diffs if d["path"] == f".response.{KEY}"]
    if not isinstance(body, dict) or len(mine) != 1 or mine[0]["dj"] != "<missing>":
        return None
    if body.get(KEY) != newest_year(ctx["args"].rs_db, req["meta"]["user"]):
        return None
    rest = {k: v for k, v in body.items() if k != KEY}
    return dj, {**rs, "json": {**rs["json"], "response": rest}}, [d for d in diffs if d is not mine[0]]


def with_year(rules) -> list:
    """The wave's rules, then PR-3494: the year set aside once, and the rest judged by the same rules."""
    rules = list(rules)

    def judged(req, dj, rs, diffs, ctx):
        aside = year_aside(req, dj, rs, diffs, ctx)
        if aside is None:
            return None
        if not aside[2]:
            return YEAR
        for code, rule in rules:
            why = rule(req, *aside, ctx)
            if why:
                return f"{YEAR}; and {code}: {why}"
        return None

    return rules + [("PR-3494", judged)]
