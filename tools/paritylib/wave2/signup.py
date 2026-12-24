"""Wave 2 signup cases (`POST register/`, `crates/accounts/src/register`).

Django's baseline has no email verification: Rust needs a signup token before a classic signup (W2-REG-25),
and Django's strict serializers refuse that key, so the classic cases can never match and run once each.
The Google path is compared in full. The fake authserver (`paritylib/upstream.py`) reads a session as the
JSON of its profile, `email_verified` true unless a case says otherwise, so both servers write the account.
Each case has its own address (`w2s{seed}-{case}@parity.example`), its own client address (Rust allows ten
signups an hour per client, W2-REG-28) and a name of letters, digits and spaces (Django's muid keeps any
other character, W2-REG-5).

`setup_signup` gives one seeded user a password (every seeded account has none) and adds one invite code,
the same in both copies. After the last case the seed's signup accounts are removed from both copies.
"""

from __future__ import annotations

import base64
import hashlib
import hmac
import itertools
import json
import time

from ..core import sql
from mint_token import secret_key

A = "/api/v1/register"
ACTIVE = "u.suspended_at IS NULL AND u.suspended_by IS NULL"
DOMAIN = "parity.example"
SIGNED = ("\x1f").join(("mulearn-rs.signed", "email-verification.signup"))
NOT_A_HASH = "pbkdf2_sha256$600000$parity$not-a-real-hash"
SIGNUP_CHECKS = {
    "s_user": """SELECT email, muid, full_name, IFNULL(gender, '-'), IFNULL(dob, '-'), IFNULL(district_id, '-'),
                        IF(password IS NULL, 'none', 'set') FROM user WHERE email LIKE %s""",
    "s_roles": """SELECT u.email, r.title, l.verified, l.is_active, l.is_primary FROM user_role_link l
                  JOIN user u ON u.id = l.user_id JOIN role r ON r.id = l.role_id WHERE u.email LIKE %s""",
    "s_igs": """SELECT u.email, l.ig_id, l.assignment_type, l.is_active FROM user_ig_link l
                JOIN user u ON u.id = l.user_id WHERE u.email LIKE %s""",
    "s_ref": """SELECT u.email, r.muid, l.is_coin FROM user_referral_link l JOIN user u ON u.id = l.user_id
                JOIN user r ON r.id = l.referral_id WHERE u.email LIKE %s""",
    "s_side": """SELECT u.email, w.karma, w.coin, s.is_public, s.is_userterms_approved, s.active_persona,
                        IFNULL(s.preferred_mentor_tier, '-'), lv.level_order, ul.grit,
                        (SELECT COUNT(*) FROM socials so WHERE so.user_id = u.id)
                 FROM user u LEFT JOIN wallet w ON w.user_id = u.id LEFT JOIN user_settings s ON s.user_id = u.id
                   LEFT JOIN user_lvl_link ul ON ul.user_id = u.id LEFT JOIN level lv ON lv.id = ul.level_id
                 WHERE u.email LIKE %s""",
    "s_proof": "SELECT email, IFNULL(email_verified_via, '-') FROM user WHERE email LIKE %s",
}
NEW_ID = (r"\.response\.data\.id",)


def signup_fixtures(db: str, seed: int) -> dict:
    def user_at(offset: int, where: str = ACTIVE) -> list[str]:
        return sql(db, f"SELECT u.id, u.muid, u.email FROM user u WHERE {where} ORDER BY u.id LIMIT 1 OFFSET {offset}")[0]

    return {
        # The middle of the user table: the user cases take its start, the onboarding writers its end.
        "holder": user_at(1500 + seed), "orphan": user_at(1600 + seed), "referrer": user_at(1700 + seed),
        "suspended": user_at(seed, "u.suspended_at IS NOT NULL"),
        "roles": {t: i for i, t in sql(db, "SELECT id, title FROM role WHERE title IN "
                                           "('Student', 'Mentor', 'Admins', 'Enabler')")},
        "igs": [r[0] for r in sql(db, "SELECT id FROM interest_group WHERE status = 'active' ORDER BY id LIMIT 4")],
        "district": sql(db, "SELECT id FROM district ORDER BY id LIMIT 1")[0][0],
    }


def invite(seed: int) -> str:
    return f"W2SINV{seed}"


def setup_signup(args, fx: dict, seed: int) -> None:
    holder, referrer = fx["holder"][0], fx["referrer"][0]
    for db in (args.dj_db, args.rs_db):
        sql(db, "UPDATE user SET password = %s WHERE id = %s", NOT_A_HASH, holder)
        sql(db, """INSERT INTO mucoin_invite_log (id, user_id, email, invite_code, created_by, created_at)
                   VALUES (%s, %s, %s, %s, %s, '2026-12-01 00:00:00')""",
            f"00000000-0000-4000-a000-0000000052{seed:02d}", referrer, f"w2s{seed}-invitee@{DOMAIN}", invite(seed),
            referrer)


def forget_signups(args, seed: int) -> None:
    """Removes the seed's signup accounts from both copies (their rows go by the schema's cascades): several
    cases leave an account in one copy only, and a later seed's group lists count their members."""
    for db in (args.dj_db, args.rs_db):
        sql(db, "DELETE FROM user WHERE email LIKE %s", f"w2s{seed}-%@{DOMAIN}")


def signup_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    return sql(db, SIGNUP_CHECKS[check] + " ORDER BY 1, 2", meta["like"])


def signup_token(email: str) -> str:
    """Rust's signup token for `email` (`platform::signed`), valid an hour."""
    expires = int(time.time()) + 3600
    mac = hmac.new(secret_key().encode(), f"{SIGNED}\x1f{email}\x1f{expires}".encode(), hashlib.sha256).digest()
    return f"{expires}." + base64.urlsafe_b64encode(mac).rstrip(b"=").decode()


def signup_writes(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    client = itertools.count(1)
    roles, igs, referrer = fx["roles"], fx["igs"], {"muid": fx["referrer"][1]}

    def addr(case: str) -> str:
        return f"w2s{seed}-{case}@{DOMAIN}"

    def name(case: str) -> str:
        return f"Parity {case.replace('-', ' ')} {seed}"

    def google(case: str, *, email: str | None = None, full: str | None = "", verified: bool = True, **extra) -> str:
        profile = {"email": addr(case) if email is None else email, "email_verified": verified, **extra}
        if full is not None:
            profile["fullName"] = full or name(case)
        return json.dumps(profile)

    def add(case: str, body, *, mask=NEW_ID) -> None:
        reqs.append({"name": f"su:{case}", "method": "POST", "path": f"{A}/", "token": None,
                     "client": f"10.29.{seed}.{next(client)}", "body": body, "mask": mask,
                     "meta": {"seed": seed, "like": f"w2s{seed}-%"}, "check": tuple(SIGNUP_CHECKS)})

    def g(case: str, user: dict | None = None, **top) -> None:
        add(case, {"tempToken": google(case), "user": user or {}, **top})

    g("new", {"role": roles["Student"], "district": fx["district"], "area_of_interest": igs[:2], "dob": "2004-05-06",
              "gender": "Female", "password": "ignored password 1", "email": f"spoof-{seed}@{DOMAIN}"},
      referral=referrer)
    add("new-again", {"tempToken": google("new"), "user": {}})
    add("form-name", {"tempToken": google("form-name", full="Google Given Name"), "user": {"full_name": name("form")}})
    g("mentor", {"role": roles["Mentor"]})
    add("mentor-tier", {"tempToken": google("mentor"), "user": {"preferred_mentor_tier": "COMPANY_MENTOR"}})
    g("tier", {"role": roles["Mentor"], "preferred_mentor_tier": "IG_MENTOR"})
    g("tier-student", {"role": roles["Student"], "preferred_mentor_tier": "IG_MENTOR"})
    g("tier-campus", {"role": roles["Mentor"], "preferred_mentor_tier": "CAMPUS_MENTOR"})
    g("enabler", {"role": roles["Enabler"]})
    for case in ("twin-a", "twin-b"):
        add(case, {"tempToken": google(case, full=f"Parity Twin {seed}"), "user": {}})
    for case, who in (("holder", "holder"), ("orphan", "orphan"), ("suspended", "suspended")):
        add(case, {"tempToken": google(case, email=fx[who][2]), "user": {}})
    g("errors", {"role": roles["Admins"], "district": "nope", "area_of_interest": "x", "dob": "soon", "gender": "Q",
                 "preferred_mentor_tier": "BOSS"})
    g("unknown-top", organization="x")
    g("unknown-user", {"mentor": "x"})
    g("unknown-referral", referral={**referrer, "code": "x"})
    g("referral-empty", referral={"is_coin": True})
    g("referral-bad", referral={"muid": f"w2s-nobody-{seed}@mulearn"})
    g("referral-suspended", referral={"muid": fx["suspended"][1]})
    g("referral-invite", referral={"invite_code": invite(seed)})
    add("no-email", {"tempToken": google("no-email", email=""), "user": {}})
    # Each of these leaves an intended difference.
    g("referral-invite-bad", referral={"invite_code": "W2SNOPE"})
    g("referral-both", referral={**referrer, "invite_code": invite(seed)})
    g("groups-four", {"area_of_interest": igs[:4]})
    g("groups-repeat", {"area_of_interest": [igs[0], igs[0]]})
    add("expired", {"tempToken": "expired", "user": {}})
    add("unverified", {"tempToken": google("unverified", verified=False), "user": {}})
    add("user-text", {"tempToken": google("user-text"), "user": "x"})
    add("no-name", {"tempToken": google("no-name", full=None), "user": {}})
    add("tokens-refused", {"tempToken": google("tokens-refused", refuse_tokens=True), "user": {}})
    add("list-body", [{"user": {}}])
    classic = {"full_name": name("classic"), "password": "parity password 1"}
    add("classic-unproven", {"user": {**classic, "email": addr("classic-unproven")}})
    add("classic-proven", {"user": {**classic, "email": addr("classic-proven")},
                           "email_verification_token": signup_token(addr("classic-proven"))})
    reqs[-1]["after"] = lambda args: forget_signups(args, seed)
    return reqs
