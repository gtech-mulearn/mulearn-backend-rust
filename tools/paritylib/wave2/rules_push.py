"""Wave 2 push rules: the push routes' intended differences (W2-NTF-10, 11, 12, 22, 42).

Each rule checks the rows behind the difference (the push checks, or the copies) as well as the answers.
"""

from __future__ import annotations

import re
import urllib.parse

from ..core import sql
from ..wave1.oracle import is_error
from ..wave1.rules_writes import server_error
from .push import P
from .rules import NO_CHANGE, last, query, rows

REGISTERED = {"registered": True}
TOKEN_SHAPE = re.compile(r"[A-Za-z0-9_:-]{32,255}")


def body(req: dict) -> dict:
    return req["body"] if isinstance(req.get("body"), dict) else {}


def route(req: dict) -> str:
    return urllib.parse.urlsplit(req["path"]).path


def rust_unchanged(diffs: list[dict], req: dict) -> bool:
    return all(rows(diffs, c)[1] == NO_CHANGE for c in req.get("check", ()))


def django_changed(diffs: list[dict], req: dict) -> bool:
    return any(rows(diffs, c)[0] != NO_CHANGE for c in req.get("check", ()))


def answered(res: dict, response) -> bool:
    return res["status"] == 200 and res["json"].get("response") == response


def r_token_shape(req, dj, rs, diffs, ctx):
    """W2-NTF-22: only FCM-shaped tokens register; Django stored any text."""
    token = body(req).get("token")
    if req["method"] != "POST" or route(req) != f"{P}/devices/" or not isinstance(token, str):
        return None
    token = token.strip()
    if not token or len(token) > 255 or TOKEN_SHAPE.fullmatch(token) or not answered(dj, REGISTERED):
        return None
    stored = sql(ctx["args"].rs_db, "SELECT COUNT(*) FROM user_push_device WHERE token = %s", token)[0][0]
    if is_error(rs, 400, "This is not a device token.") and rust_unchanged(diffs, req) and stored == "0":
        return f"{token!r} is not an FCM token"
    return None


# Route -> (where the value is, its name, Rust's message): Django called a text method on it (500).
TYPED = {
    ("POST", f"{P}/devices/"): ("body", "token", "A device token is required."),
    ("POST", f"{P}/opened/"): ("body", "dedupe_key", "dedupe_key is required."),
    ("PATCH", f"{P}/preferences/"): ("body", "timezone", "timezone must be an IANA name like Asia/Kolkata."),
    ("GET", f"{P}/admin/stats/"): ("query", "days", "days must be a whole number."),
}


def r_typed(req, dj, rs, diffs, ctx):
    """W2-NTF-10: a value of the wrong type is a 400 with the field's message, not a 500."""
    spec = TYPED.get((req["method"], route(req)))
    if not spec or not server_error(dj):
        return None
    where, name, message = spec
    if where == "body":
        value = body(req).get(name)
        wrong = value is not None and not isinstance(value, str) and bool(value)
    else:
        value = last(query(req), name)
        wrong = value is not None and value.strip() != "" and not re.fullmatch(r"\s*[+-]?\d+\s*", value)
    if wrong and is_error(rs, 400, message) and rust_unchanged(diffs, req):
        return f"{name}={value!r}: 400"
    return None


# Route -> (field path, Rust's message, the value Django kept): Python truthiness taken as data.
STRICT = {
    ("PATCH", f"{P}/preferences/"): (("quiet_start",), "quiet_start must be an hour from 0 to 23."),
    ("PATCH", f"{P}/admin/config/"): (("global", "daily_cap"), "daily_cap must be a whole number from 0 to 50."),
    ("POST", f"{P}/admin/campaigns/"): (("respect_quiet_hours",), "respect_quiet_hours must be true or false."),
}


def r_strict(req, dj, rs, diffs, ctx):
    """W2-NTF-11: only JSON booleans are booleans and only numbers are hours; Django saved `true` as
    hour 1 or cap 1, and the text "false" as true."""
    spec = STRICT.get((req["method"], route(req)))
    if not spec or dj["status"] != 200:
        return None
    path, message = spec
    value = body(req)
    for key in path:
        value = value.get(key) if isinstance(value, dict) else None
    loose = isinstance(value, bool) if path[-1] != "respect_quiet_hours" else isinstance(value, str)
    if loose and is_error(rs, 400, message) and rust_unchanged(diffs, req) and django_changed(diffs, req):
        return f"{'.'.join(path)}={value!r} refused"
    return None


def r_type_key(req, dj, rs, diffs, ctx):
    """W2-NTF-12: `types` names only types that can push; Django stored any key for ever."""
    if req["method"] != "PATCH" or route(req) != f"{P}/admin/config/" or dj["status"] != 200:
        return None
    types = body(req).get("types")
    pushable = (dj["json"].get("response") or {}).get("types") or {}
    unknown = [k for k in (types or {}) if k not in pushable]
    if not isinstance(types, dict) or not unknown or not pushable:
        return None
    text = f"{unknown[0]} is not a notification type that can push."
    if is_error(rs, 400, text) and rust_unchanged(diffs, req) and django_changed(diffs, req):
        return f"{unknown[0]} refused"
    return None


def r_device_cap(req, dj, rs, diffs, ctx):
    """W2-NTF-22: an account keeps 10 active devices; a new one stops the longest unseen."""
    if req["method"] != "POST" or route(req) != f"{P}/devices/":
        return None
    if not answered(dj, REGISTERED) or not answered(rs, REGISTERED):
        return None
    a, b = rows(diffs, "push_devices")
    extra_added = [r for r in b["added"] if r not in a["added"]]
    extra_removed = [r for r in b["removed"] if r not in a["removed"]]
    stopped = sorted(r[0] for r in extra_added if r[5] == "0")
    was = sorted(r[0] for r in extra_removed if r[5] == "1")
    if not stopped or stopped != was or len(extra_added) != len(stopped) or a["removed"]:
        return None
    user = req["meta"]["user"]
    count = "SELECT COUNT(*) FROM user_push_device WHERE user_id = %s AND is_active = 1"
    on_rs, on_dj = (int(sql(db, count, user)[0][0]) for db in (ctx["args"].rs_db, ctx["args"].dj_db))
    if on_rs == 10 and on_dj > 10:
        return f"{len(stopped)} device(s) stopped; Rust 10 active, Django {on_dj}"
    return None


# Django PR #3538 (fix/push-outreach-audit, open when ported): the key each route answers in mulearn-api
# that dev's Django does not have yet (api/push/views.py:153 and :246 on that branch).
PR_3538_KEYS = {f"{P}/preferences/": "quiet_hours_enabled", f"{P}/admin/config/": "limits"}


def _whole(x) -> bool:
    return isinstance(x, int) and not isinstance(x, bool)


def pr_3538_value(key: str, response: dict) -> bool:
    """The PR's key holds what the branch computes: whether the hours differ, or a `[lowest, highest]`
    range of whole numbers per numeric setting."""
    value = response.get(key)
    if key == "quiet_hours_enabled":
        return isinstance(value, bool) and value == (response.get("quiet_start") != response.get("quiet_end"))
    return isinstance(value, dict) and bool(value) and all(
        isinstance(r, list) and len(r) == 2 and _whole(r[0]) and _whole(r[1]) and r[0] <= r[1] for r in value.values())


def r_pr_3538(req, dj, rs, diffs, ctx):
    """W2-NTF-42: mulearn-api follows Django PR #3538, not merged on dev, so push/preferences answers
    quiet_hours_enabled and push/admin/config answers limits. That key is the only difference: no other
    field and no row may differ."""
    key = PR_3538_KEYS.get(route(req))
    if key is None or dj["status"] != 200 or rs["status"] != 200:
        return None
    if [d["path"] for d in diffs] != [f".response.{key}"] or diffs[0]["dj"] != "<missing>":
        return None
    if not pr_3538_value(key, rs["json"].get("response") or {}):
        return None
    return f"{key}, from PR #3538"


RULES = [("W2-NTF-22", r_token_shape), ("W2-NTF-10", r_typed), ("W2-NTF-11", r_strict),
         ("W2-NTF-12", r_type_key), ("W2-NTF-22", r_device_cap), ("W2-NTF-42", r_pr_3538)]
