"""The intended differences of the queue-served jobs: each rule names the numbered fix (or the row of
"Differences from Django" in docs/modules/worker/README.md) and says what Rust does. A rule explains
an item only when Django's copy, the seed's named rows or the other items show the case it covers.
"""

from __future__ import annotations

import functools
from datetime import datetime, timedelta

from . import db
from .diff import UNCHANGED

LINK_COLS = ("discord_id", "exist_in_guild")


class Ctx:
    """What the rules read: the job, the seed's named rows, Django's copy and all the job's items."""

    def __init__(self, job: str, dbname: str, named: dict, items: list[dict]):
        self.job, self.db, self.named, self.items = job, dbname, named, items

    @functools.cache
    def query(self, sql: str) -> tuple:
        return tuple(map(tuple, db.rows(self.db, sql)))


def unlinked_on_rs(item) -> bool:
    """A `user` link column Django changed and Rust left as it was."""
    if item["kind"] == "only" and item["op"] == "update" and item["side"] == "dj" and item["table"] == "user":
        return set(item["cols"]) <= set(LINK_COLS)
    return item["kind"] == "col" and item["table"] == "user" and item["col"] in LINK_COLS and item["rs"] == UNCHANGED


def cel1(item, ctx: Ctx) -> bool:
    """W5-CEL-1 (jobs): onboard_user joins the guild first and links the accounts only after the join
    succeeded; here the fake refused the join on both sides."""
    same_calls = not any(i["kind"] == "http" for i in ctx.items)
    return ctx.job == "onboard_deny" and unlinked_on_rs(item) and same_calls


def cel2(item, ctx: Ctx) -> bool:
    """W5-CEL-2 (jobs): send_email renders only an allow-listed template; onboard_user links only a
    Discord id that is a snowflake. The refused message changes nothing and sends nothing."""
    if ctx.job == "mail_off_list":
        return item["kind"] == "mail" and item["side"] == "dj"
    if ctx.job == "onboard_badid":
        put = item["kind"] == "http" and item["side"] == "dj" and item["rec"]["method"] == "PUT"
        return put or unlinked_on_rs(item)
    return False


def eta(text: str) -> datetime | None:
    try:
        return datetime.fromisoformat(text)
    except ValueError:
        return None


def cel7(item, ctx: Ctx) -> bool:
    """W5-CEL-7 (push): a quiet-hours deferral is queued for the hour after the quiet end (rounded up);
    Django queued it for the hour before (rounded down)."""
    if item["kind"] != "queue" or not item["rec"]["task"].endswith(".send_activity_push"):
        return False
    other = "rs" if item["side"] == "dj" else "dj"
    for twin in ctx.items:
        if twin["kind"] == "queue" and twin["side"] == other and twin["rec"]["args"] == item["rec"]["args"]:
            dj, rs = (item, twin) if item["side"] == "dj" else (twin, item)
            down, up = eta(dj["rec"]["eta"]), eta(rs["rec"]["eta"])
            if down and up and down.minute == 0 and up.minute == 0 and timedelta(0) < up - down <= timedelta(hours=1):
                return True
    return False


def stalled(ctx: Ctx) -> str | None:
    """The seeded campaign left `sending` with no heartbeat, if Django's copy still shows it so."""
    cid = ctx.named["campaign_stalled"]
    row = ctx.query(f"SELECT status, updated_at < NOW() - INTERVAL 10 MINUTE FROM push_campaign WHERE id = '{cid}'")
    return cid if row and row[0] == ("sending", "1") else None


def cel9(item, ctx: Ctx) -> bool:
    """W5-CEL-9: the dispatcher resumes a campaign left `sending` without a heartbeat for 10 minutes,
    from the last person it sent to, and finishes it."""
    if ctx.job != "campaigns" or not (cid := stalled(ctx)):
        return False
    if item["kind"] in ("col", "only") and item["table"] == "push_campaign":
        return tuple(item["key"]) == (cid,)
    if item["kind"] == "only" and item["table"] == "push_delivery_log":
        return item["side"] == "rs" and item["row"].get("campaign_id") == cid
    if item["kind"] == "http":
        return item["side"] == "rs" and ((item["rec"].get("body") or {}).get("data") or {}).get("dedupe_key") == \
            f"CAMPAIGN:{cid}"
    return False


def dedupe_key(item) -> str:
    if item["kind"] == "only" and item["table"] == "push_delivery_log":
        return item["row"].get("dedupe_key", "")
    if item["kind"] == "col" and item["table"] == "push_delivery_log":
        return item["row"].get("dedupe_key", "")
    if item["kind"] == "http":
        return ((item["rec"].get("body") or {}).get("data") or {}).get("dedupe_key", "")
    return ""


def engagement(item, ctx: Ctx) -> bool:
    """engagement (README): EVENT_SOON skips deleted, cancelled and rejected events; MEETING_SOON
    picks the circle's earliest meeting in the window."""
    if ctx.job != "engagement":
        return False
    rule, _, ident = dedupe_key(item).split("~", 1)[0].partition(":")
    if rule == "EVENT_SOON" and item.get("side") == "dj":
        row = ctx.query(f"SELECT status, deleted_at IS NOT NULL FROM events WHERE id = '{ident}'")
        return bool(row) and (row[0][0] in ("cancelled", "rejected") or row[0][1] == "1")
    if rule == "MEETING_SOON" and item.get("side") in ("dj", "rs"):
        first = ctx.query("SELECT m.id FROM circle_meeting_log m JOIN circle_meeting_log o ON "
                          f"o.circle_id = m.circle_id WHERE o.id = '{ident}' AND m.meet_time >= NOW() + INTERVAL "
                          "60 MINUTE AND m.meet_time < NOW() + INTERVAL 120 MINUTE ORDER BY m.meet_time, m.id LIMIT 1")
        earliest = bool(first) and first[0][0] == ident
        return earliest if item["side"] == "rs" else not earliest
    return False


RULES = [("W5-CEL-1", cel1), ("W5-CEL-2", cel2), ("W5-CEL-7", cel7), ("W5-CEL-9", cel9), ("engagement", engagement)]


def explain(item, ctx: Ctx) -> str | None:
    """The first rule that explains `item`, or None."""
    for code, rule in RULES:
        if rule(item, ctx):
            return code
    return None
