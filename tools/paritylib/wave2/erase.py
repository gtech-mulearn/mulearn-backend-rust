"""Wave 2 erasure cases (`DELETE dashboard/profile/`, `crates/accounts/src/delete.rs`).

Django deletes the caller's row; Rust erases it softly (ADR 0012, W2-REG-19) and only with the password,
or a mailed code for an account without one (W2-REG-23). Every case that reaches Django's delete has an
account of its own, made by `setup_erase` with the same id in both copies (`w2d{seed}-{case}@parity.example`)
and a public profile, a Discord id and a push device; the rows checks show what each copy did with it. The
code route is new. After the last case the seed's accounts are removed from both copies.
"""

from __future__ import annotations

import base64
import hashlib
import uuid

from ..core import mint, sql

P = "/api/v1/dashboard/profile/"
DOMAIN = "parity.example"
PASSWORD = "parity erase password"
SPACE = uuid.UUID("6f1d2c3a-5b4e-4d7f-9a8b-0c1d2e3f4a5b")
# Each case's account, and whether it has a password.
ACCOUNTS = {"no-proof": True, "wrong": True, "right": True, "no-code": False, "code": False}
ERASE_CHECKS = {
    "d_user": """SELECT email, IF(suspended_by <=> id, 'self', '-'), IF(deleted_by <=> id, 'self', '-'),
                        IFNULL(discord_id, '-') FROM user WHERE email LIKE %s""",
    "d_side": """SELECT u.email, s.is_public, (SELECT COUNT(*) FROM user_push_device d WHERE d.user_id = u.id)
                 FROM user u JOIN user_settings s ON s.user_id = u.id WHERE u.email LIKE %s""",
}


def addr(seed: int, case: str) -> str:
    return f"w2d{seed}-{case}@{DOMAIN}"


def account(seed: int, case: str) -> tuple[str, str]:
    """The id and muid of `case`'s account."""
    uid = str(uuid.uuid5(SPACE, addr(seed, case)))
    return uid, f"w2d{seed}-{case}@mulearn"


def django_hash(password: str) -> str:
    """Django's PBKDF2 hash of `password`, with one round: both servers read the rounds from the hash."""
    digest = hashlib.pbkdf2_hmac("sha256", password.encode(), b"parityerase", 1)
    return f"pbkdf2_sha256$1$parityerase${base64.b64encode(digest).decode()}"


def setup_erase(args, seed: int) -> None:
    for db in (args.dj_db, args.rs_db):
        for case, has_password in ACCOUNTS.items():
            uid, muid = account(seed, case)
            hashed = ("%s", django_hash(PASSWORD)) if has_password else ("NULL",)
            sql(db, f"""INSERT INTO user (id, full_name, muid, email, password, admin, exist_in_guild, created_at,
                                          discord_id, interested_in_work, interested_in_gig_work)
                        VALUES (%s, 'Parity Erase', %s, %s, {hashed[0]}, 0, 0, '2026-12-01 00:00:00', %s, 0, 0)""",
                uid, muid, addr(seed, case), *hashed[1:], f"w2d{seed}-{case}")
            sql(db, """INSERT INTO user_settings (id, user_id, is_public, is_userterms_approved, active_persona,
                                                  created_by, updated_by, created_at, updated_at)
                       VALUES (%s, %s, 1, 0, 'learner', %s, %s, '2026-12-01 00:00:00', '2026-12-01 00:00:00')""",
                str(uuid.uuid5(SPACE, f"settings {uid}")), uid, uid, uid)
            sql(db, """INSERT INTO user_push_device (id, user_id, token, platform, last_seen_at)
                       VALUES (%s, %s, %s, 'android', '2026-12-01 00:00:00')""",
                str(uuid.uuid5(SPACE, f"device {uid}")), uid, f"parity-erase-{seed}-{case}")


def forget_erased(args, seed: int) -> None:
    """Removes the seed's accounts from both copies (their rows go by the schema's cascades)."""
    for db in (args.dj_db, args.rs_db):
        sql(db, "DELETE FROM system_action_log WHERE entity_name = 'user' AND entity_id IN "
                "(SELECT id FROM user WHERE email LIKE %s)", f"w2d{seed}-%@{DOMAIN}")
        sql(db, "DELETE FROM user WHERE email LIKE %s", f"w2d{seed}-%@{DOMAIN}")


def erase_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    return sql(db, ERASE_CHECKS[check] + " ORDER BY 1", meta["like"])


def erase_writes(seed: int) -> list[dict]:
    reqs: list[dict] = []

    def add(name: str, method: str, path: str, who: str | None, body=None) -> None:
        sent = {} if body is None else {"body": body}
        reqs.append({"name": f"de:{name}", "method": method, "path": path,
                     "token": mint(*account(seed, who)) if who else None,
                     "meta": {"seed": seed, "like": f"w2d{seed}-%"}, "check": tuple(ERASE_CHECKS), **sent})

    add("no-token", "DELETE", P, None, {"password": PASSWORD})
    # Each of these leaves an intended difference.
    add("no-proof", "DELETE", P, "no-proof", {})
    add("wrong", "DELETE", P, "wrong", {"password": "not the password"})
    add("right", "DELETE", P, "right", {"password": PASSWORD})
    add("right-again", "DELETE", P, "right", {"password": PASSWORD})
    add("no-code", "DELETE", P, "no-code", {})
    add("code", "POST", f"{P}delete-code/", "code")
    reqs[-1]["after"] = lambda args: forget_erased(args, seed)
    return reqs
