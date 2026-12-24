"""Wave 2 rules for the signup cases (`signup.py`): the proof Rust records and requires (W2-REG-25), the
authserver's refusal as text (W2-REG-7), and the bodies Django answered with a 500 or took unchecked
(W2-REG-6, -9, -16, -39, -40, -41).

Every account Rust makes carries its proof (`email_verified_via`), which Django's baseline never writes:
`unproof` takes that difference out when it is the only thing the proof check shows, and the rules judge
what is left.
"""

from __future__ import annotations

from ..core import general
from .rules import NO_CHANGE, rows
from .signup import DOMAIN, SIGNUP_CHECKS

REQUIRED = "email_verification_required"
VIA = ("google", "signup")
NOT_OBJECT = ["Invalid data. Expected a dictionary, but got list."]


def case(req: dict) -> str:
    return req["name"].removeprefix("su:") if req["name"].startswith("su:") else ""


def addr(req: dict) -> str:
    return f"w2s{req['meta']['seed']}-{case(req)}@{DOMAIN}"


def unproof(diffs: list[dict]) -> list[dict]:
    """The differences, less a proof check in which both copies added the same accounts and only Rust's
    are marked proven."""
    out = []
    for d in diffs:
        if d["path"] == "<rows:s_proof>":
            a, b = d["dj"], d["rs"]
            if not a["removed"] and not b["removed"] and [r[0] for r in a["added"]] == [r[0] for r in b["added"]] \
                    and all(r[1] == "-" for r in a["added"]) and all(r[1] in VIA for r in b["added"]):
                continue
        out.append(d)
    return out


def message(res: dict) -> dict:
    j = res["json"]
    m = j.get("message") if isinstance(j, dict) else None
    return m if isinstance(m, dict) else {}


def unchanged(diffs: list[dict]) -> bool:
    """Neither copy changed a checked row."""
    return all(rows(diffs, c) == (NO_CHANGE, NO_CHANGE) for c in SIGNUP_CHECKS)


def made_by(diffs: list[dict], side: str, email: str, via: str | None = None) -> bool:
    """Only `side`'s copy changed: it added the account of `email` (proven by `via`, when given) and rows
    of that account alone; the other copy changed nothing."""
    for check in SIGNUP_CHECKS:
        dj, rs = rows(diffs, check)
        mine, other = (rs, dj) if side == "rs" else (dj, rs)
        if other != NO_CHANGE or mine["removed"] or any(r[0] != email for r in mine["added"]):
            return False
    users = rows(diffs, "s_user")[1 if side == "rs" else 0]["added"]
    proof = rows(diffs, "s_proof")[1 if side == "rs" else 0]["added"]
    return len(users) == 1 and (via is None or proof == [[email, via]])


def created(res: dict, email: str) -> bool:
    """A 200 with tokens and the new account of `email`."""
    r = res["json"].get("response") if isinstance(res["json"], dict) else None
    data = r.get("data") if isinstance(r, dict) else None
    return res["status"] == 200 and isinstance(data, dict) and data.get("email") == email and "accessToken" in r


def r_proof(req, dj, rs, diffs, ctx):
    """W2-REG-25: Rust records how a new address was proven (Google's claim or a signup token)."""
    if case(req) and diffs and not unproof(diffs):
        return f"{len(rows(diffs, 's_proof')[1]['added'])} account(s) marked proven"
    return None


def r_text(req, dj, rs, diffs, ctx):
    """W2-REG-7: the authserver's refusal reaches the user as its text; Django showed the repr of its
    message dict."""
    text = {"expired": "Google session expired", "tokens-refused": "Token service down"}.get(case(req))
    if text is None or dj["status"] != 400 or rs["status"] != 400 or not unchanged(diffs):
        return None
    if general(rs) == [text] and general(dj) == [str({"general": [text]})] \
            and all(d["path"] == ".message.general[0]" for d in diffs):
        return "the authserver's text"
    return None


def r_unproven(req, dj, rs, diffs, ctx):
    """W2-REG-25: an unproven address makes no account (Django made one)."""
    if case(req) not in ("unverified", "classic-unproven") or rs["status"] != 400:
        return None
    if message(rs).get("error_code") == REQUIRED and created(dj, addr(req)) and made_by(diffs, "dj", addr(req)):
        return "email_verification_required; Django made the account"
    return None


def r_proven(req, dj, rs, diffs, ctx):
    """W2-REG-25: a classic signup with a signup token makes the account. Django's strict serializer
    refused the token as an unknown field."""
    if case(req) != "classic-proven" or dj["status"] != 400:
        return None
    if message(dj).get("email_verification_token") == ["Unknown field."] and created(rs, addr(req)) \
            and made_by(diffs, "rs", addr(req), "signup"):
        return "the proven account; Django refused the token"
    return None


def r_refused(req, dj, rs, diffs, ctx):
    """A body Django answered with a 500 is DRF's field error, and nothing is written: an unknown invite
    code (W2-REG-6), a `user` that is not an object or a session without a name (W2-REG-41), a body that
    is not an object (W2-REG-16)."""
    m = message(rs)
    want = {"referral-invite-bad": m.get("referral") == {"invite_code": ["Invalid invite code"]},
            "user-text": m.get("user") == {"non_field_errors": ["Invalid data. Expected a dictionary, but got str."]},
            "no-name": m.get("user") == {"full_name": ["This field is required."]},
            "list-body": general(rs) == [{"non_field_errors": NOT_OBJECT}]}.get(case(req))
    if want and dj["status"] == 500 and rs["status"] == 400 and unchanged(diffs):
        return f"400 {case(req)}; Django 500"
    return None


def r_rust_makes(req, dj, rs, diffs, ctx):
    """A signup Django answered with a 500 makes the account: an invite code beside a muid uses the invite
    (W2-REG-39), a repeated interest group is dropped (W2-REG-40)."""
    email = addr(req)
    if case(req) not in ("referral-both", "groups-repeat") or dj["status"] != 500 or not created(rs, email) \
            or not made_by(diffs, "rs", email, "google"):
        return None
    if case(req) == "referral-both":
        coin = [r[2] for r in rows(diffs, "s_ref")[1]["added"]]
        return "the invite, as a coin referral" if coin == ["1"] else None
    return "one group link" if len(rows(diffs, "s_igs")[1]["added"]) == 1 else None


def r_group_cap(req, dj, rs, diffs, ctx):
    """W2-REG-9: a fourth interest group is refused (a new learner may join three); Django joined all four."""
    if case(req) != "groups-four" or rs["status"] != 400:
        return None
    if message(rs).get("user") == {"area_of_interest": ["Cannot select more than 3 interest groups"]} \
            and created(dj, addr(req)) and made_by(diffs, "dj", addr(req)) \
            and len(rows(diffs, "s_igs")[0]["added"]) == 4:
        return "400; Django joined four"
    return None


RULES = [("W2-REG-25", r_proof), ("W2-REG-7", r_text), ("W2-REG-25", r_unproven), ("W2-REG-25", r_proven),
         ("W2-REG-6/16/41", r_refused), ("W2-REG-39/40", r_rust_makes), ("W2-REG-9", r_group_cap)]
