"""Wave 2 team rules: the announcement tools' intended differences (W2-NTF-1, 3, 19, 24, 25, 31).

Each rule checks the rows behind the difference (the `team` and `team_log` checks, or the copies).
"""

from __future__ import annotations

import re
import unicodedata
import urllib.parse

from ..core import general, sql
from ..wave1.oracle import is_error
from ..wave1.rules_writes import server_error
from .requests import N
from .rules import NO_CHANGE, asked_django, last, query, rows

TEAM_CHECKS = ("team", "team_log")
TEAM_SQL = "(b.notif_type = 'ADMIN_BROADCAST' OR (b.notif_type IS NULL AND b.target_type = 'global'))"
NOT_FOUND = "Broadcast notification not found"
NOT_TEAM = "Only team announcements can be edited or deleted"
REPEAT = "This announcement was sent a moment ago"
LINK = "Enter an https:// link or an app path starting with /."
UUID = re.compile(r"(?i)(urn:uuid:)?\{?[0-9a-f]{8}-?([0-9a-f]{4}-?){3}[0-9a-f]{12}\}?")
BY_ID = re.compile(re.escape(N) + r"/broadcast/(?:update|delete)/id/([^/]+)/")


def rust_unchanged(diffs: list[dict]) -> bool:
    return all(rows(diffs, c)[1] == NO_CHANGE for c in TEAM_CHECKS)


def unchanged(diffs: list[dict]) -> bool:
    return all(rows(diffs, c) == (NO_CHANGE, NO_CHANGE) for c in TEAM_CHECKS)


def team_row(row: list[str]) -> bool:
    """A `team` check row (title, description, url, target_type, notif_type, ...) is a team announcement."""
    return row[4] == "ADMIN_BROADCAST" or (row[4] == "-" and row[3] == "global")


def link_ok(link: str) -> bool:
    """notify::links::link_ok."""
    if any(c.isspace() or unicodedata.category(c) == "Cc" for c in link):
        return False
    if link.startswith("/"):
        return link[1:2] not in ("/", "\\")
    return link[:8].lower() == "https://" and re.split(r"[/?#\\]", link[8:])[0] != ""


def r_team_bad_id(req, dj, rs, diffs, ctx):
    """W2-NTF-1: an announcement id that is not a uuid is "not found" (400), not a 500."""
    m = BY_ID.fullmatch(req["path"])
    if not m or not server_error(dj):
        return None
    pid = urllib.parse.unquote(m.group(1))
    if not UUID.fullmatch(pid) and is_error(rs, 400, NOT_FOUND) and unchanged(diffs):
        return f"{pid!r} is not a uuid: 400"
    return None


def r_log_to_max(req, dj, rs, diffs, ctx):
    """W2-NTF-31: `to=9999-12-31` is no upper bound; Django overflowed and answered 500."""
    if not req["path"].startswith(N + "/activity-log/") or not server_error(dj) or rs["status"] != 200:
        return None
    q = query(req)
    if last(q, "to") != "9999-12-31":
        return None
    kept = [(k, v) for k, v in q if k != "to"]
    if asked_django(req, rs, ctx, f"{N}/activity-log/?{urllib.parse.urlencode(kept)}"):
        return "answered as with no `to`"
    return None


def r_url_len(req, dj, rs, diffs, ctx):
    """W2-NTF-3: a `redirect_url` of 101 to 255 characters fits no column: Django 500, Rust a field error."""
    body = req.get("body") if isinstance(req.get("body"), dict) else {}
    url = body.get("redirect_url")
    if req["path"] != N + "/admin/broadcast/" or not isinstance(url, str) or not 100 < len(url) <= 255:
        return None
    errors = {"redirect_url": ["Ensure this field has no more than 100 characters."]}
    if server_error(dj) and rs["status"] == 400 and general(rs) == [errors] and unchanged(diffs):
        return f"{len(url)} characters: 400"
    return None


def r_repeat(req, dj, rs, diffs, ctx):
    """W2-NTF-19: the same send again within 60 s is refused; Django sent it twice."""
    if req["path"] != N + "/admin/broadcast/" or dj["status"] != 200 or not is_error(rs, 400, REPEAT):
        return None
    title, user = req["body"]["title"], req["meta"]["user"]
    added = rows(diffs, "team")[0]
    if not rust_unchanged(diffs) or added["removed"] or [r[0] for r in added["added"]] != [title]:
        return None
    earlier = sql(ctx["args"].rs_db, """SELECT COUNT(*) FROM system_action_log WHERE actor_user_id = %s
                   AND action_type = 'NOTIF_BROADCAST_SEND' AND created_at > UTC_TIMESTAMP() - INTERVAL 2 MINUTE
                   AND JSON_UNQUOTE(JSON_EXTRACT(new_data, '$.title')) = %s""", user, title)[0][0]
    return "Rust sent it a moment ago" if earlier == "1" else None


def r_link(req, dj, rs, diffs, ctx):
    """W2-NTF-24: a link that is neither https nor an app path is refused; Django stored it."""
    body = req.get("body") if isinstance(req.get("body"), dict) else {}
    url = body.get("url")
    if not isinstance(url, str) or url == "" or link_ok(url) or dj["status"] != 200:
        return None
    if rs["status"] == 400 and general(rs) == [{"url": [LINK]}] and rust_unchanged(diffs):
        return f"{url!r} refused"
    return None


def r_not_team(req, dj, rs, diffs, ctx):
    """W2-NTF-25: an event, circle or system announcement is read-only for the team tools."""
    m = BY_ID.fullmatch(req["path"])
    if not m or dj["status"] != 200 or not is_error(rs, 400, NOT_TEAM) or not rust_unchanged(diffs):
        return None
    hexid = m.group(1).replace("-", "")
    kind = sql(ctx["args"].rs_db, """SELECT title, description, '', CAST(target_type AS CHAR), IFNULL(notif_type, '-')
                                     FROM broadcast_notification WHERE id = %s""", hexid)
    return f"{kind[0][4]} {kind[0][3]} row is not the team's" if kind and not team_row(kind[0]) else None


def deleted_count(res: dict) -> int | None:
    m = re.fullmatch(r"All (\d+) broadcast notification\(s\) deleted successfully", (general(res) or [""])[0])
    return int(m.group(1)) if m else None


def r_delete_all(req, dj, rs, diffs, ctx):
    """W2-NTF-25: delete-all removes team announcements only; Django removed every announcement."""
    if req["path"] != N + "/broadcast/delete/all/":
        return None
    n_dj, n_rs = deleted_count(dj), deleted_count(rs)
    if n_dj is None or n_rs is None or n_rs > n_dj:
        return None
    args = ctx["args"]
    left_dj = sql(args.dj_db, "SELECT COUNT(*) FROM broadcast_notification")[0][0]
    left_team = sql(args.rs_db, f"SELECT COUNT(*) FROM broadcast_notification b WHERE {TEAM_SQL}")[0][0]
    a, b = rows(diffs, "team")
    if left_dj != "0" or left_team != "0" or a["added"] or b["added"] or not all(team_row(r) for r in b["removed"]):
        return None
    la, lb = rows(diffs, "team_log")
    logged = [r[0] for r in la["added"]] == [r[0] for r in lb["added"]] == ["NOTIF_BROADCAST_DEL_ALL"]
    if logged and not la["removed"] and not lb["removed"] and f'"count": {n_rs}' in lb["added"][0][4]:
        return f"Django deleted {n_dj}, Rust the {n_rs} team announcements"
    return None


RULES = [("W2-NTF-1", r_team_bad_id), ("W2-NTF-31", r_log_to_max), ("W2-NTF-3", r_url_len),
         ("W2-NTF-19", r_repeat), ("W2-NTF-24", r_link), ("W2-NTF-25", r_not_team),
         ("W2-NTF-25", r_delete_all)]
