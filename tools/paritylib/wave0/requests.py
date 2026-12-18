"""Wave 0 (auth proxies, profile, leaderboards): fixtures, requests and the rows each write is checked by.

Moved unchanged from tools/parity.py when wave 1 was added; `rows_for` and `hook_view` take the request.
"""

from __future__ import annotations

import re
import random
import urllib.parse
import uuid

from ..core import django_hash, mint, sql


P = "/api/v1/dashboard/profile"


L = "/api/v1/leaderboard"


def fixtures(db: str, seed: int) -> dict:
    rnd = random.Random(seed)
    active = "u.suspended_at IS NULL AND u.suspended_by IS NULL"

    def pick(query: str, n: int) -> list[list[str]]:
        rows = sql(db, query)
        rnd.shuffle(rows)
        return rows[:n]

    public = pick(f"""SELECT u.id, u.muid FROM user u JOIN user_settings s ON s.user_id = u.id
                      JOIN wallet w ON w.user_id = u.id WHERE s.is_public = 1 AND {active} ORDER BY u.id""", 400)
    fx = {
        "public": public[:10],
        "actors": public[10:16],
        # Disjoint across seeds: no user is written by two seeds.
        "writers": sql(db, f"""SELECT u.id, u.muid FROM user u JOIN user_settings s ON s.user_id = u.id
                               JOIN wallet w ON w.user_id = u.id WHERE s.is_public = 1 AND {active}
                               ORDER BY u.id LIMIT 14 OFFSET {1000 + 14 * seed}"""),
        "private": pick(f"""SELECT u.id, u.muid FROM user u JOIN user_settings s ON s.user_id = u.id
                            JOIN wallet w ON w.user_id = u.id WHERE s.is_public = 0 AND {active} ORDER BY u.id""", 3),
        "no_settings": pick(f"""SELECT u.id, u.muid FROM user u LEFT JOIN user_settings s ON s.user_id = u.id
                                WHERE s.user_id IS NULL AND {active} ORDER BY u.id""", 2),
        "no_wallet": pick(f"""SELECT u.id, u.muid FROM user u JOIN user_settings s ON s.user_id = u.id
                              LEFT JOIN wallet w ON w.user_id = u.id
                              WHERE w.user_id IS NULL AND s.is_public = 1 AND {active} ORDER BY u.id""", 2),
        "suspended": pick("""SELECT u.id, u.muid FROM user u
                             WHERE u.suspended_at IS NOT NULL OR u.suspended_by IS NOT NULL ORDER BY u.id""", 2),
        "loggers": pick(f"""SELECT u.id, u.muid FROM karma_activity_log k JOIN user u ON u.id = k.user_id
                            JOIN user_settings s ON s.user_id = u.id WHERE s.is_public = 1 AND {active}
                            GROUP BY u.id ORDER BY u.id""", 4),
        "scopes": pick("""SELECT DISTINCT scope_type, scope_id FROM mentor_scope_grant WHERE is_active = 1
                          ORDER BY scope_type, scope_id""", 6),
        "names": [r[0] for r in pick(f"SELECT u.full_name FROM user u WHERE {active} ORDER BY u.id", 6)],
        "colleges": [r[0] for r in pick("SELECT title FROM organization WHERE org_type = 'College' ORDER BY id", 2)],
        "igs": [r[0] for r in pick("SELECT id FROM interest_group ORDER BY id", 4)],
        "communities": [r[0] for r in pick("SELECT id FROM organization WHERE org_type = 'Community' ORDER BY id", 2)],
        "college_ids": [r[0] for r in pick("SELECT id FROM organization WHERE org_type = 'College' ORDER BY id", 1)],
        "districts": [r[0] for r in pick("SELECT id FROM district ORDER BY id", 1)],
        "rnd": rnd,
    }
    return fx


def q(muid: str) -> str:
    return urllib.parse.quote(muid, safe="@")


def term_from(name: str, rnd: random.Random) -> str:
    word = rnd.choice(name.split() or [name])
    start = rnd.randrange(0, max(1, len(word) - 2))
    return word[start:start + rnd.choice((2, 3, 4))]


def read_requests(fx: dict, seed: int) -> list[dict]:
    rnd = fx["rnd"]
    reqs: list[dict] = []

    def add(name, method, path, token=None, meta=None, **kw):
        reqs.append({"name": name, "method": method, "path": path, "token": token, "meta": meta or {}, **kw})

    # Boards: pages, sizes, searches (taken from real names, plus accented and edge terms).
    terms = [term_from(n, rnd) for n in fx["names"]] + [t[:5] for t in fx["colleges"]]
    terms += ["jose", "JOSÉ", "nino", "müller", "muller", "ß", "  ", "%", "_"]
    for board in ("students", "students-monthly", "college", "college-monthly"):
        for _ in range(4):
            per = rnd.choice((5, 10, 20, 50))
            add(f"{board}:page", "GET", f"{L}/{board}/?pageIndex={rnd.randint(1, 40)}&perPage={per}", meta={"board": board})
        for t in rnd.sample(terms, 5):
            add(f"{board}:search", "GET", f"{L}/{board}/?search={urllib.parse.quote(t)}&perPage=50",
                meta={"board": board, "search": t})
        add(f"{board}:top", "GET", f"{L}/{board}/", meta={"board": board})
    for edge in ("pageIndex=0", "pageIndex=-3", "pageIndex=abc", "perPage=0", "perPage=abc", "pageIndex=99999"):
        add("students:edge", "GET", f"{L}/students/?{edge}", meta={"board": "students", "edge": edge})
    for scope, sid in fx["scopes"]:
        kind = scope.lower().removesuffix("_mentor")
        add(f"{kind}-mentor", "GET", f"{L}/{kind}-mentor/{sid}/", meta={"scope": scope})
    for kind in ("ig", "campus", "company"):
        add(f"{kind}-mentor:missing", "GET", f"{L}/{kind}-mentor/{uuid.UUID(int=seed)}/", meta={"missing": True})

    # Public profile routes, for every kind of user.
    groups = {"public": fx["public"][:6], "private": fx["private"], "no_settings": fx["no_settings"],
              "no_wallet": fx["no_wallet"], "suspended": fx["suspended"], "loggers": fx["loggers"],
              "unknown": [["", f"nobody-{seed}@mulearn"]]}
    for kind, users in groups.items():
        for uid, muid in users:
            for route in ("user-profile", "user-log", "get-user-levels", "socials"):
                add(f"{route}/muid", "GET", f"{P}/{route}/{q(muid)}/", meta={"kind": kind, "user": uid, "muid": muid})
            add("badges/muid", "GET", f"{P}/badges/{q(muid)}", meta={"kind": kind, "user": uid, "muid": muid})

    # Own routes: each actor kind with a good token.
    own = ["", "user-profile/", "user-log/", "get-user-levels/", "socials/", "ig-edit/", "karma-feed/",
           "user-level-feed/", "cover-pic/"]
    actors = {"public": fx["actors"][:3], "private": fx["private"][:1], "no_settings": fx["no_settings"][:1],
              "no_wallet": fx["no_wallet"][:1]}
    for kind, users in actors.items():
        for uid, muid in users:
            tok = mint(uid, muid)
            for route in own:
                add(f"own:{route or 'edit'}", "GET", f"{P}/{route}", tok, meta={"kind": kind, "user": uid, "muid": muid})

    # Token variants on one own route and one public route.
    uid, muid = fx["actors"][3]
    sus_id, sus_muid = fx["suspended"][0] if fx["suspended"] else (str(uuid.uuid4()), "x@mulearn")
    tokens = {
        "none": None, "empty": "", "garbage": "not.a.token", "expired": mint(uid, muid, expired=True),
        "refresh": mint(uid, muid, refresh=True), "bad-signature": mint(uid, muid, bad_signature=True),
        "unknown-user": mint(str(uuid.UUID(int=10_000 + seed)), "ghost@mulearn"),
        "suspended-user": mint(sus_id, sus_muid),
    }
    for label, tok in tokens.items():
        for route in ("user-profile/", "socials/"):
            add(f"auth:{label}", "GET", f"{P}/{route}", tok, meta={"token": label})
        add(f"auth-public:{label}", "GET", f"{L}/students/?perPage=5", tok, meta={"token": label})

    # Identity proxy (against the fake authserver above).
    for who in ("ok@mulearn.test", "bad@mulearn.test", "html@mulearn.test", "list@mulearn.test", "plain@mulearn.test"):
        add("auth:login", "POST", "/api/v1/auth/user-authentication/", body={"emailOrMuid": who, "password": "p"})
    add("auth:login-missing", "POST", "/api/v1/auth/user-authentication/", body={"emailOrMuid": "ok@mulearn.test"})
    add("auth:google", "POST", "/api/v1/auth/google-mobile/", body={"id_token": f"g-{seed}"})
    add("auth:google-missing", "POST", "/api/v1/auth/google-mobile/", body={})
    add("auth:apple", "POST", "/api/v1/auth/apple-mobile/", body={"identity_token": f"a-{seed}"})
    add("auth:refresh", "POST", "/api/v1/auth/refresh-token/", body={"refresh_token": f"r-{seed}"})
    add("auth:refresh-missing", "POST", "/api/v1/auth/refresh-token/", body={})
    add("auth:refresh-badjson", "POST", "/api/v1/auth/refresh-token/", body=b"{not json")
    add("unknown-route", "GET", "/api/v1/dashboard/profile/no-such-route/")

    # Browsers: preflights (login route, public board, a path Rust does not serve) and a request with no Origin.
    add("preflight:login-route", "OPTIONS", f"{P}/user-profile/", preflight=("PATCH", "authorization,content-type"))
    add("preflight:board", "OPTIONS", f"{L}/students/", preflight=("GET", "authorization"))
    add("preflight:unknown", "OPTIONS", "/api/v1/dashboard/profile/no-such-route/", preflight=("POST", "content-type"))
    add("no-origin:board", "GET", f"{L}/students/?perPage=5", no_origin=True)
    return reqs


def write_requests(fx: dict, seed: int) -> list[dict]:
    """Mutating requests, each on its own actor; `check` names the rows compared afterwards."""
    w = fx["writers"]
    reqs: list[dict] = []

    def add(name, i, method, path, body, meta=None, check=(), **kw):
        uid, muid = w[i]
        reqs.append({"name": name, "method": method, "path": path, "token": mint(uid, muid), "body": body,
                     "meta": {"user": uid, "muid": muid, **(meta or {})}, "check": check, **kw})

    dist = fx["districts"][0] if fx["districts"] else None
    add("edit:valid", 0, "PATCH", f"{P}/", {"full_name": f"Parity Seed {seed}", "gender": "Female",
        "dob": "2001-02-03", "district_id": dist}, check=("user",))
    add("edit:form", 1, "PATCH", f"{P}/", {"full_name": f"Form Seed {seed}"}, form=True, check=("user",))
    add("edit:invalid", 2, "PATCH", f"{P}/", {"full_name": "x" * 151, "email": "not-an-email", "gender": "x",
        "dob": "31-12-2000", "district_id": "nope"}, check=("user",))
    add("edit:communities", 3, "PATCH", f"{P}/", {"communities": fx["communities"]}, check=("communities",))
    add("edit:B12-college-as-community", 4, "PATCH", f"{P}/", {"communities": fx["college_ids"]},
        meta={"rule": "B12"}, check=("communities",))
    add("edit:mobile-clear", 5, "PATCH", f"{P}/", {"mobile": ""}, meta={"rule": "B14"}, check=("user",))
    add("share:private", 6, "PUT", f"{P}/share-user-profile/", {"is_public": False}, check=("settings",))
    add("share:bad", 6, "PUT", f"{P}/share-user-profile/", {"is_public": "maybe"}, check=("settings",))
    add("socials:set", 7, "PUT", f"{P}/socials/edit/", {"github": f"gh-parity-{seed}", "linkedin": f"li-{seed}"},
        check=("socials", "karma"))
    add("socials:clear", 7, "PUT", f"{P}/socials/edit/", {"github": ""}, check=("socials", "karma"))
    add("ig:set", 8, "PATCH", f"{P}/ig-edit/", {"interest_group": fx["igs"][:3]}, check=("igs", "roles"))
    add("ig:too-many", 9, "PATCH", f"{P}/ig-edit/", {"interest_group": fx["igs"] * 2}, check=("igs",))
    add("ig:unknown", 9, "PATCH", f"{P}/ig-edit/", {"interest_group": ["nope"]}, check=("igs",))
    add("password:no-password", 10, "POST", f"{P}/change-password/", {"current_password": "x", "password": "new-pass-9"},
        meta={"rule": "B22"}, check=("password",))
    add("password:missing", 10, "POST", f"{P}/change-password/", {})
    # Writer 11 gets the same known hash in both copies first (setup_writes).
    add("password:wrong", 11, "POST", f"{P}/change-password/", {"current_password": "nope", "password": "new-pass-1"},
        check=("password",))
    add("password:ok", 11, "POST", f"{P}/change-password/", {"current_password": "old-pass-1", "password": "new-pass-1"},
        check=("password",))
    # ADR 0014: Rust refuses a short new password and stores the new one as typed (writers 12, 13).
    add("password:short", 12, "POST", f"{P}/change-password/", {"current_password": "old-pass-1", "password": "short"},
        meta={"rule": "B25"}, check=("password",))
    add("password:padded", 13, "POST", f"{P}/change-password/",
        {"current_password": " old-pass-1 ", "password": " new-pass-1 "}, meta={"rule": "B25"}, check=("password",))
    return reqs


def password_view(encoded: str) -> str:
    """A stored hash as 'algorithm$iterations$<which known password it verifies>'."""
    if encoded in ("NULL", ""):
        return "<none>"
    algo, iterations, salt, _ = encoded.split("$", 3)
    for raw in ("old-pass-1", "new-pass-1", " new-pass-1 ", "short"):
        if django_hash(raw, salt, int(iterations)) == encoded:
            return f"{algo}${iterations}$<verifies {raw}>"
    return f"{algo}${iterations}$<other>"


def setup_writes(args, fx: dict, seed: int) -> None:
    """Same known password for writers 11-13 in both copies (local parity copies only)."""
    encoded = django_hash("old-pass-1", f"paritysalt{seed}")
    for db in (args.dj_db, args.rs_db):
        for writer in fx["writers"][11:14]:
            sql(db, "UPDATE user SET password = %s WHERE id = %s", encoded, writer[0])


CHECKS = {
    "user": "SELECT full_name, email, IFNULL(mobile, '<null>'), IFNULL(gender, '<null>'), IFNULL(dob, '<null>'), "
            "IFNULL(district_id, '<null>') FROM user WHERE id = %s",
    "communities": "SELECT l.org_id, l.verified FROM user_organization_link l JOIN organization o ON o.id = l.org_id "
                   "WHERE l.user_id = %s ORDER BY l.org_id",
    "settings": "SELECT is_public FROM user_settings WHERE user_id = %s",
    "socials": "SELECT IFNULL(github, '<null>'), IFNULL(linkedin, '<null>') FROM socials WHERE user_id = %s",
    "karma": "SELECT (SELECT karma FROM wallet WHERE user_id = %s), "
             "(SELECT COUNT(*) FROM karma_activity_log WHERE user_id = %s)",
    "igs": "SELECT ig_id FROM user_ig_link WHERE user_id = %s ORDER BY ig_id",
    "roles": "SELECT r.title, l.verified FROM user_role_link l JOIN role r ON r.id = l.role_id "
             "WHERE l.user_id = %s ORDER BY r.title",
    "password": "SELECT IFNULL(password, 'NULL') FROM user WHERE id = %s",
}


UUID_RE = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")


def hook_view(db: str, messages: list[str], req: dict) -> list[str]:
    """Discord messages with new karma-log ids masked, once the row is found in that copy."""
    user = req["meta"]["user"]

    def mask(m):
        def one(match):
            i = match.group(0)
            if i == user:
                return i
            found = sql(db, "SELECT 1 FROM karma_activity_log WHERE id = %s AND user_id = %s", i, user)
            return "<new karma_activity_log row>" if found else i
        return UUID_RE.sub(one, m)
    return sorted(mask(m) for m in messages)


def rows_for(db: str, check: str, req: dict) -> list[list[str]]:
    user = req["meta"]["user"]
    query = CHECKS[check]
    rows = sql(db, query, *([user] * query.count("%s")))
    return [[password_view(r[0])] for r in rows] if check == "password" else rows

