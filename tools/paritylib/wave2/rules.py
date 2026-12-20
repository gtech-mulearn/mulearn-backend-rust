"""Wave 2 rules: the notification fixes (W2-NTF-1, 2, 5, 9, 21) and the two date-filter fixes.

Each rule checks the data behind the difference: it asks the database, or asks Django the question
whose answer Rust gives, instead of trusting the status codes.
"""

from __future__ import annotations

import collections
import re
import urllib.parse

from ..core import call, canon, compare, norm, only_paths, sql
from ..wave1.oracle import is_error
from ..wave1.rules_writes import server_error
from .requests import N

NOT_FOUND = "Notification not found"
NO_CHANGE = {"added": [], "removed": []}
BAD_IDS = "'ids' must be a non-empty list"


def query(req: dict) -> list[tuple[str, str]]:
    return urllib.parse.parse_qsl(urllib.parse.urlsplit(req["path"]).query, keep_blank_values=True)


def last(q: list[tuple[str, str]], *names: str) -> str | None:
    for name in names:
        values = [v for k, v in q if k == name]
        if values:
            return values[-1]
    return None


def feed_get(req: dict) -> bool:
    return req["method"] == "GET" and urllib.parse.urlsplit(req["path"]).path == N + "/"


def page(res: dict) -> list[dict]:
    return res["json"]["response"]["results"]


def rows(diffs: list[dict], check: str) -> tuple[dict, dict]:
    for d in diffs:
        if d["path"] == f"<rows:{check}>":
            return d["dj"], d["rs"]
    return NO_CHANGE, NO_CHANGE


def stored(ctx: dict, req: dict, item: dict) -> bool:
    """The item is a row of this user (or a broadcast) created in that second, in Django's copy."""
    db, hexid = ctx["args"].dj_db, item["id"].replace("-", "")
    second = item["created_at"].replace("T", " ").rstrip("Z")[:19]
    if item["source"] == "personal":
        n = sql(db, """SELECT COUNT(*) FROM notification WHERE id IN (%s, %s) AND user_id = %s
                       AND created_at = %s""", hexid, item["id"], req["meta"]["user"], second)
    else:
        n = sql(db, "SELECT COUNT(*) FROM broadcast_notification WHERE id = %s AND created_at = %s", hexid, second)
    return n[0][0] == "1"


def r_order(req, dj, rs, diffs, ctx):
    """W2-NTF-5: Rust orders rows of one second by source, then id; Django leaves them in any order."""
    if not feed_get(req) or dj["status"] != 200 or rs["status"] != 200:
        return None
    if not only_paths(diffs, ".response.results"):
        return None
    a, b = page(dj), page(rs)
    if [r["created_at"] for r in a] != [r["created_at"] for r in b]:
        return None
    desc = last(query(req), "sortBy", "sort_by") != "created_at"
    if b != sorted(b, key=lambda r: (r["created_at"], r["source"], r["id"]), reverse=desc):
        return None
    flat = lambda r: canon(norm({k: (v is None if k == "read_at" else v) for k, v in r.items()}))  # noqa: E731
    seconds = list(dict.fromkeys(r["created_at"] for r in a))
    for n, second in enumerate(seconds):
        ga = [r for r in a if r["created_at"] == second]
        gb = [r for r in b if r["created_at"] == second]
        if collections.Counter(map(flat, ga)) == collections.Counter(map(flat, gb)):
            continue
        # A group cut by the page edge may hold other rows of the same second.
        if n not in (0, len(seconds) - 1) or not all(stored(ctx, req, r) for r in ga):
            return None
    return "rows of one second ordered by source, then id"


def r_badge(req, dj, rs, diffs, ctx):
    """W2-NTF-2: Django counts unarchived unread personal rows; Rust counts what the feed shows unread."""
    if req["path"] != N + "/unread-count/" or dj["status"] != 200 or rs["status"] != 200:
        return None
    if not only_paths(diffs, ".response.unread_count"):
        return None
    mine = sql(ctx["args"].dj_db, "SELECT COUNT(*) FROM notification WHERE user_id = %s AND is_read = 0 "
               "AND is_archived = 0", req["meta"]["user"])[0][0]
    shown = call(ctx["args"].django, {"method": "GET", "path": N + "/?isRead=false&page_size=1",
                                      "token": req["token"]})["json"]["response"]["count"]
    if dj["json"]["response"]["unread_count"] == int(mine) and rs["json"]["response"]["unread_count"] == shown:
        return f"badge = Django's own feed's unread count ({shown}, Django's badge {mine})"
    return None


def asked_django(req: dict, rs: dict, ctx: dict, path: str) -> bool:
    """Rust's answer equals Django's answer to `path` (rows of one second in any order)."""
    other = {**req, "path": path}
    dj2 = call(ctx["args"].django, other)
    d2 = compare(dj2, rs, req.get("mask", ()))
    return not d2 or bool(r_order(other, dj2, rs, d2, ctx))


def r_to_day(req, dj, rs, diffs, ctx):
    """A bare `toDate=YYYY-MM-DD` covers that day; Python 3.10 read it as midnight."""
    if not feed_get(req):
        return None
    q = query(req)
    name = "toDate" if last(q, "toDate") is not None else "to_date"
    day = last(q, name)
    if day is None or not re.fullmatch(r"\d{4}-\d{2}-\d{2}", day):
        return None
    moved = [(k, f"{v}T23:59:59.999999" if k == name else v) for k, v in q]
    if asked_django(req, rs, ctx, f"{N}/?{urllib.parse.urlencode(moved)}"):
        return f"{name}={day} answered as {day}T23:59:59.999999"
    return None


def r_bad_date(req, dj, rs, diffs, ctx):
    """An impossible date in a date filter: Django 500, Rust drops the filter."""
    if not feed_get(req) or not server_error(dj) or rs["status"] != 200:
        return None
    names = ("fromDate", "from_date", "toDate", "to_date")
    kept = [(k, v) for k, v in query(req) if k not in names]
    if asked_django(req, rs, ctx, f"{N}/?{urllib.parse.urlencode(kept)}"):
        return "an impossible date is ignored, as an unreadable one is"
    return None


def path_id(req: dict) -> str | None:
    m = re.fullmatch(re.escape(N) + r"/([^/]+)/(?:read/|archive/)?", req["path"])
    return urllib.parse.unquote(m.group(1)) if m and m.group(1) not in ("read", "read-all", "unread-count") else None


def r_bad_id(req, dj, rs, diffs, ctx):
    """W2-NTF-1: an id that is not a uuid is the route's miss (404) or skipped, not a 500."""
    if not server_error(dj):
        return None
    pid = path_id(req)
    if pid is not None:
        if re.fullmatch(r"(?i)(urn:uuid:)?\{?[0-9a-f]{8}-?([0-9a-f]{4}-?){3}[0-9a-f]{12}\}?", pid):
            return None
        if is_error(rs, 404, NOT_FOUND) and all(rows(diffs, c)[1] == NO_CHANGE for c in ("personal", "receipts")):
            return f"{pid!r} is not a uuid: 404"
        return None
    if req["path"] != N + "/read/":
        return None
    body = req.get("body")
    if not isinstance(body, dict):
        if is_error(rs, 400, BAD_IDS) and all(rows(diffs, c)[1] == NO_CHANGE for c in ("personal", "receipts")):
            return "a JSON list body: 400"
        return None
    # Django rolled back; Rust marked the valid ids only and counted them.
    changed = [r for c in ("personal", "receipts") for r in rows(diffs, c)[1]["added"]]
    valid = {str(i).replace("-", "") for i in body.get("ids", []) if isinstance(i, str)}
    if any(rows(diffs, c)[0] != NO_CHANGE for c in ("personal", "receipts")):
        return None
    if rs["status"] == 200 and rs["json"]["message"]["general"] == [f"{len(changed)} notification(s) marked as read"] \
            and all(r[0] in valid for r in changed):
        return f"invalid ids skipped, {len(changed)} marked"
    return None


def r_cap(req, dj, rs, diffs, ctx):
    """W2-NTF-9: at most 100 ids."""
    body = req.get("body")
    if req["path"] != N + "/read/" or not isinstance(body, dict) or len(body.get("ids", [])) <= 100:
        return None
    if is_error(rs, 400, "'ids' must have at most 100 items") and rows(diffs, "personal")[1] == NO_CHANGE \
            and rows(diffs, "receipts")[1] == NO_CHANGE:
        return f"{len(body['ids'])} ids: 400"
    return None


def r_legacy(req, dj, rs, diffs, ctx):
    """W2-NTF-21: a row stored with a hyphenated id can be marked by id."""
    pid = path_id(req)
    if pid is None or not is_error(dj, 404, NOT_FOUND) or rs["status"] != 200:
        return None
    hexid = pid.replace("-", "").lower()
    hyphen = f"{hexid[:8]}-{hexid[8:12]}-{hexid[12:16]}-{hexid[16:20]}-{hexid[20:]}"
    owned = sql(ctx["args"].dj_db, "SELECT COUNT(*) FROM notification WHERE id = %s AND user_id = %s",
                hyphen, req["meta"]["user"])[0][0]
    a, b = rows(diffs, "personal")
    if owned == "1" and a == NO_CHANGE and all(r[0] == hyphen for r in b["added"] + b["removed"]) \
            and rows(diffs, "receipts") == (NO_CHANGE, NO_CHANGE):
        return f"hyphenated row {hyphen} marked"
    return None


RULES = [("W2-NTF-5", r_order), ("W2-NTF-2", r_badge), ("to-day", r_to_day), ("bad-date", r_bad_date),
         ("W2-NTF-1", r_bad_id), ("W2-NTF-9", r_cap), ("W2-NTF-21", r_legacy)]
