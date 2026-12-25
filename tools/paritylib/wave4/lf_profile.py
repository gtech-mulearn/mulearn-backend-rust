"""Wave 4d `lf:` profile leftovers (ADR 0013 and the wave 2 profile rows): `share-user-profile/` with and without a
uuid (GET, PUT), `rank/`, `permute/`, `qrcode-get/`, `userterm-approved/` (GET, POST) and `user-preferences/`
(GET, and PATCH, which Rust answers 405: W2-REG-1).

Reads: callers are `caller` picks (public with approved terms, private, no settings row, terms not approved, with
domains, end goals and organisations); targets are any users: public ones with an unverified role link (B10),
an inactive or non-learner group link (B10), two College links (B10, `permute/`) or no wallet (B10, `rank/`), a
plain public one, a private one, one with no settings row, a suspended one and an unknown id.

Never sent: GET `share-user-profile/<uuid>/` for a public profile. Django then fetches `{FR_DOMAIN_NAME}/favicon.ico/`
over the network (the parity servers keep the `.env` value) and writes the image into its media folder, so only
private, missing, suspended and unknown profiles are asked for (B9 shows on the caller's own private profile).

Writes (on the `lf` write users): the owner's PUT by uuid (Django 500, Rust the toggle; the next request's
`after` puts `is_public` back in both copies) and the terms (W2-REG-11: GET before, POST twice, GET after).
"""

from __future__ import annotations

import urllib.parse

from ..core import sql
from .d_common import ACTIVE, SETTINGS, both, caller, fixed, mark, target

P = "dashboard/profile/"
PUB, PRIV = SETTINGS.format("s.is_public = 1"), SETTINGS.format("s.is_public = 0")
NOSET = "NOT EXISTS (SELECT 1 FROM user_settings s WHERE s.user_id = u.id)"
WALLET = "EXISTS (SELECT 1 FROM wallet w WHERE w.user_id = u.id)"
SUSPENDED = "COALESCE(u.suspended_at, u.suspended_by) IS NOT NULL"
ROLE = "EXISTS (SELECT 1 FROM user_role_link rl WHERE rl.user_id = u.id AND rl.verified = {})"
COLLEGES = """(SELECT COUNT(*) FROM user_organization_link l JOIN organization o ON o.id = l.org_id
               WHERE l.user_id = u.id AND o.org_type = 'College')"""
TARGETS = {
    "t_pub": f"""{ACTIVE} AND {PUB} AND {WALLET} AND {ROLE.format(1)} AND EXISTS (SELECT 1 FROM user_ig_link g
                 WHERE g.user_id = u.id AND g.is_active = 1 AND g.assignment_type = 'LEARNER')""",
    "t_role": f"{ACTIVE} AND {PUB} AND {WALLET} AND {ROLE.format(0)}",
    "t_ig": f"""{ACTIVE} AND {PUB} AND {WALLET} AND EXISTS (SELECT 1 FROM user_ig_link g WHERE g.user_id = u.id
                AND (g.is_active = 0 OR g.assignment_type <> 'LEARNER'))""",
    "t_cols": f"{ACTIVE} AND {PUB} AND {WALLET} AND {COLLEGES} >= 2",
    "t_nowallet": f"{ACTIVE} AND {PUB} AND NOT {WALLET}",
    "t_priv": f"{ACTIVE} AND {PRIV}",
    "t_noset": f"{ACTIVE} AND {NOSET}",
    "t_susp": f"{SUSPENDED} AND {PUB}",
}
CALLERS = {
    "c_pub": SETTINGS.format("s.is_public = 1 AND s.is_userterms_approved = 1"),
    "c_priv": PRIV,
    "c_noset": NOSET,
    "c_terms": SETTINGS.format("s.is_userterms_approved = 0"),
    "c_prefs": """EXISTS (SELECT 1 FROM user_domains d WHERE d.user_id = u.id)
                  AND EXISTS (SELECT 1 FROM user_endgoals e WHERE e.user_id = u.id)
                  AND EXISTS (SELECT 1 FROM user_organization_link l WHERE l.user_id = u.id)""",
}


def at(muid: str) -> str:
    return urllib.parse.quote(muid, safe="@")


def profile_fixtures(db: str, seed: int) -> dict:
    out = {k: target(db, seed, w) for k, w in TARGETS.items()}
    out.update({k: caller(db, seed, w) for k, w in CALLERS.items()})
    out["nobody"] = fixed(seed, "nobody")
    out["nomuid"] = f"w4d{seed}-nobody@mulearn"
    return out


def profile_reads(add, fx: dict, seed: int) -> None:
    sh, me, nope = f"{P}share-user-profile/", fx["c_pub"], fx["nobody"]
    # GET without a uuid: Django has no answer for it (500); Rust the caller's {is_public, profile_url}
    for who in ("c_pub", "c_priv", "c_noset"):
        add(f"r share mine {who}", "GET", sh, who)
    add("r share mine anon", "GET", sh)
    # GET by uuid, never for a public profile (see the module note); B9 on the caller's own private one
    add("r share qr own private", "GET", f"{sh}{fx['c_priv'][0]}/", "c_priv")
    add("r share qr own no settings", "GET", f"{sh}{fx['c_noset'][0]}/", "c_noset")
    for key in ("t_priv", "t_noset", "t_susp"):
        add(f"r share qr {key}", "GET", f"{sh}{fx[key][0]}/", "c_pub")
    add("r share qr unknown", "GET", f"{sh}{nope}/", "c_pub")
    add("r share qr anon", "GET", f"{sh}{fx['t_priv'][0]}/")
    # PUT on someone else's uuid: Django 500 (the view takes no uuid), Rust 403; neither writes
    add("r share put other", "PUT", f"{sh}{fx['t_priv'][0]}/", "c_pub", {"is_public": True})
    add("r share put anon", "PUT", f"{sh}{fx['t_priv'][0]}/", None, {"is_public": True})
    # rank/ and permute/ (B10), anonymous and signed in
    for route in ("rank", "permute"):
        for key in TARGETS:
            add(f"r {route} {key}", "GET", f"{P}{route}/{at(fx[key][1])}/")
        add(f"r {route} unknown", "GET", f"{P}{route}/{at(fx['nomuid'])}/")
        add(f"r {route} signed in", "GET", f"{P}{route}/{at(fx['t_pub'][1])}/", "c_pub")
        add(f"r {route} own private", "GET", f"{P}{route}/{at(fx['c_priv'][1])}/", "c_priv")
    # qrcode-get/: {profile_pic} of a public profile
    q = f"{P}qrcode-get/"
    for key in ("t_pub", "t_priv", "t_noset", "t_susp"):
        add(f"r qrcode {key}", "GET", f"{q}{fx[key][0]}/")
    add("r qrcode unknown", "GET", f"{q}{nope}/")
    add("r qrcode signed in", "GET", f"{q}{fx['t_pub'][0]}/", "c_pub")
    add("r qrcode own private", "GET", f"{q}{fx['c_priv'][0]}/", "c_priv")
    # userterm-approved/: self only (403 otherwise); W2-REG-11 on the GET of terms not approved
    t = f"{P}userterm-approved/"
    for who in ("c_pub", "c_terms", "c_noset"):
        add(f"r terms {who}", "GET", f"{t}{at(fx[who][1])}/", who)
    add("r terms other", "GET", f"{t}{at(fx['t_pub'][1])}/", "c_pub")
    add("r terms anon", "GET", f"{t}{at(me[1])}/")
    add("r terms approve other", "POST", f"{t}{at(fx['t_pub'][1])}/", "c_pub", {})
    add("r terms approve no settings", "POST", f"{t}{at(fx['c_noset'][1])}/", "c_noset", {})
    add("r terms approve anon", "POST", f"{t}{at(me[1])}/", None, {})
    # user-preferences/: GET; PATCH is 405 in Rust (W2-REG-1: Django crashed, or 400 without settings)
    up = f"{P}user-preferences/"
    for who in ("c_prefs", "c_noset", None):
        add(f"r prefs {who or 'anon'}", "GET", up, who)
    for who in ("c_prefs", "c_noset", None):
        add(f"r prefs patch {who or 'anon'}", "PATCH", up, who, {"theme": f"{mark(seed)} dark"})


def settings_of(db: str, ids: list[str]) -> list[list[str]]:
    """[user_id, is_public, is_userterms_approved, updated_by, updated_at] of each settings row of `ids`."""
    marks = ", ".join(["%s"] * len(ids))
    return sql(db, f"""SELECT user_id, is_public, is_userterms_approved, updated_by, updated_at FROM user_settings
                       WHERE user_id IN ({marks}) ORDER BY user_id""", *ids)


def restore(args, rows: list[list[str]]) -> None:
    """Puts the noted settings back in both copies."""
    for uid, public, terms, by, when in rows:
        both(args, """UPDATE user_settings SET is_public = %s, is_userterms_approved = %s, updated_by = %s,
                      updated_at = %s WHERE user_id = %s""", public, terms, by, when, uid)


def profile_writes(add, fx: dict, seed: int) -> None:
    sh, t = f"{P}share-user-profile/", f"{P}userterm-approved/"
    me, termer = fx["sharer"], fx["termer"]
    own = [r for r in fx["settings"] if r[0] == me[0]]
    add("w share put own public", "PUT", f"{sh}{me[0]}/", "sharer", {"is_public": True},
        after=lambda args: restore(args, own))
    add("w share put own bad", "PUT", f"{sh}{me[0]}/", "sharer", {"is_public": "maybe"},
        after=lambda args: restore(args, own))
    add("w terms before", "GET", f"{t}{at(termer[1])}/", "termer")  # W2-REG-11: Django 400, Rust 200
    add("w terms approve", "POST", f"{t}{at(termer[1])}/", "termer", {})
    add("w terms approve again", "POST", f"{t}{at(termer[1])}/", "termer", {})
    add("w terms after", "GET", f"{t}{at(termer[1])}/", "termer")
