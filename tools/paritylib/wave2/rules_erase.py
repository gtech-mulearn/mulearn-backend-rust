"""Wave 2 rules for the erasure cases (`erase.py`): the soft delete (W2-REG-19) and the proof it needs, with
the new route that mails a code for an account without a password (W2-REG-23).
"""

from __future__ import annotations

from .erase import DOMAIN, ERASE_CHECKS
from .rules import NO_CHANGE, rows

DELETED = ["User deleted successfully"]
# Rust's refusal of each case that gives no proof, or a wrong one; Django deleted the row.
REFUSED = {"no-proof": "password_required", "wrong": "invalid_password", "no-code": "code_required"}


def case(req: dict) -> str:
    return req["name"].removeprefix("de:") if req["name"].startswith("de:") else ""


def addr(req: dict) -> str:
    return f"w2d{req['meta']['seed']}-{case(req)}@{DOMAIN}"


def error_code(res: dict) -> str | None:
    j = res["json"]
    m = j.get("message") if isinstance(j, dict) else None
    return m.get("error_code") if isinstance(m, dict) else None


def deleted(res: dict) -> bool:
    j = res["json"]
    return res["status"] == 200 and isinstance(j, dict) and (j.get("message") or {}).get("general") == DELETED


def gone(side: dict, email: str) -> bool:
    """`side` removed the account of `email` and added nothing."""
    return not side["added"] and [r[0] for r in side["removed"]] == [email]


def unchanged(diffs: list[dict], side: int) -> bool:
    return all(rows(diffs, c)[side] == NO_CHANGE for c in ERASE_CHECKS)


def r_needs_proof(req, dj, rs, diffs, ctx):
    """W2-REG-23: without the password, or a code for an account without one, nothing is erased; Django
    deleted the row."""
    want = REFUSED.get(case(req))
    if want is None or rs["status"] != 403 or error_code(rs) != want or not deleted(dj):
        return None
    if unchanged(diffs, 1) and all(gone(rows(diffs, c)[0], addr(req)) for c in ERASE_CHECKS):
        return f"{want}; Django deleted the row"
    return None


def r_soft(req, dj, rs, diffs, ctx):
    """W2-REG-19: the account is suspended and marked deleted by itself, its profile private, its Discord id
    freed and its devices gone; Django deleted the row."""
    email = addr(req)
    if case(req) != "right" or not deleted(dj) or not deleted(rs):
        return None
    if not all(gone(rows(diffs, c)[0], email) for c in ERASE_CHECKS):
        return None
    user, side = rows(diffs, "d_user")[1], rows(diffs, "d_side")[1]
    if user["added"] == [[email, "self", "self", "-"]] and side["added"] == [[email, "0", "0"]]:
        return "erased, not deleted"
    return None


def r_new_code(req, dj, rs, diffs, ctx):
    """W2-REG-23: `dashboard/profile/delete-code/` is new (Django: 404); it mails a code."""
    j = rs["json"]
    if case(req) != "code" or dj["status"] != 404 or rs["status"] != 200 or not isinstance(j, dict):
        return None
    keys = list((j.get("response") or {}).keys())
    if keys == ["expires_in", "resend_after", "sent_to"] and unchanged(diffs, 0) and unchanged(diffs, 1):
        return "the new code route"
    return None


RULES = [("W2-REG-23", r_needs_proof), ("W2-REG-19", r_soft), ("W2-REG-23", r_new_code)]
