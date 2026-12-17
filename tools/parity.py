#!/usr/bin/env python3
"""A/B differential parity: Django dev (the baseline) against mulearn-api, request by request.

    tools/parity.py --seeds 1 2 3 4 5 [--out bench/results/parity.json]

Setup (BLUEPRINT.md section 4):
  scripts/local_db.sh clone mu_parity_dj mu_parity      # two identical copies of mu_parity
  scripts/local_db.sh clone mu_parity_rs mu_parity
  AUTH_DOMAIN=http://127.0.0.1:8199 DISCORD_WEBHOOK_LINK=http://127.0.0.1:8199/webhook/dj \\
      BENCH_DB=mu_parity_dj tools/run_django.sh gunicorn 8101 4
  AUTH_DOMAIN=http://127.0.0.1:8199 DISCORD_WEBHOOK_LINK=http://127.0.0.1:8199/webhook/rs \\
      BENCH_DB=mu_parity_rs scripts/serve_rust.sh release 8201

This script serves that fake authserver and webhook on 127.0.0.1:8199, so nothing leaves the
machine. Per seed it picks users, muids, board pages, searches, mentor scopes and token variants
from the database, sends each request to both servers, normalises the two answers (key order,
role sets, rows inside one tie group, floats within EPSILON) and classes the request:

  MATCH       identical after normalisation;
  INTENDED    every difference is explained by a catalogued fix (BLUEPRINT.md 1.2, 1.3), and the
              rule that says so checked the data behind it (not just the status codes);
  REGRESSION  anything else.

Then per seed, mutating writes on actors no other seed uses: the responses, the rows each write
leaves in its own database copy, and the Discord messages each server sent are compared.
Exits 1 if any request is a REGRESSION.
"""

from __future__ import annotations

import argparse
import base64
import collections
import hashlib
import re
import http.server
import json
import random
import subprocess
import sys
import threading
import time
import unicodedata
import urllib.error
import urllib.parse
import urllib.request
import uuid
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
DEVCLONE = ROOT / "_worktrees" / ".tools" / "devclone.sh"
sys.path.insert(0, str(HERE))
from mint_token import mint  # noqa: E402

EPSILON = 1e-9
UPSTREAM_PORT = 8199
TIE_KEYS = ("completed_sessions", "total_karma", "karma")
P = "/api/v1/dashboard/profile"
# Every request carries a browser Origin, as the dashboard's do; these response headers must match too
# (CORS and the security headers). List-valued ones compare as sets.
ORIGIN = "https://app.mulearn.org"
CONTRACT_HEADERS = ("access-control-allow-origin", "access-control-allow-methods", "access-control-allow-headers",
                    "access-control-max-age", "x-frame-options", "x-content-type-options", "referrer-policy",
                    "cross-origin-opener-policy")
LIST_HEADERS = ("access-control-allow-methods", "access-control-allow-headers")
L = "/api/v1/leaderboard"


# ---------------------------------------------------------------- database (local clone only)

def sql(db: str, query: str, *args: str) -> list[list[str]]:
    """Read-only query on a local parity copy; %s placeholders are quoted here."""
    if not db.startswith(("mu_parity", "mu_test")):
        raise SystemExit(f"refusing to query {db}: parity reads only mu_parity*/mu_test* copies")
    for a in args:
        query = query.replace("%s", "'" + a.replace("\\", "\\\\").replace("'", "''") + "'", 1)
    out = subprocess.run(
        ["bash", str(DEVCLONE), "sql", db, "--default-character-set=utf8mb4", "-N", "-e", query],
        check=True, capture_output=True, text=True,
    ).stdout
    return [line.split("\t") for line in out.splitlines() if line]


# ---------------------------------------------------------------- fake authserver and webhook

class Upstream(http.server.ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self) -> None:
        super().__init__(("127.0.0.1", UPSTREAM_PORT), UpstreamHandler)
        self.hooks: dict[str, list[str]] = {"dj": [], "rs": []}
        self.lock = threading.Lock()

    def take_hooks(self) -> dict[str, list[str]]:
        with self.lock:
            out = {k: sorted(v) for k, v in self.hooks.items()}
            for v in self.hooks.values():
                v.clear()
        return out


class UpstreamHandler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_a) -> None:
        pass

    def reply(self, status: int, body: object, ctype: str = "application/json") -> None:
        raw = body if isinstance(body, bytes) else json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def do_POST(self) -> None:  # noqa: N802
        raw = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        try:
            body = json.loads(raw or b"null")
        except ValueError:
            body = None
        path = self.path.split("?")[0]
        if path.startswith("/webhook/"):
            with self.server.lock:
                self.server.hooks[path.rsplit("/", 1)[1]].append((body or {}).get("content", ""))
            self.send_response(204)
            self.end_headers()
            return
        if path == "/api/v1/auth/user-authentication/":
            who = (body or {}).get("emailOrMuid") if isinstance(body, dict) else None
            if who == "ok@mulearn.test":
                return self.reply(200, {"hasError": False, "statusCode": 200, "message": {"general": ["Login successful"]},
                                        "response": {"accessToken": "access-t", "refreshToken": "refresh-t", "forwarded": body}})
            if who == "html@mulearn.test":
                return self.reply(502, b"<html>bad gateway</html>", "text/html")
            if who == "list@mulearn.test":
                return self.reply(200, [1, 2])
            if who == "plain@mulearn.test":
                return self.reply(401, {"hasError": True})
            return self.reply(400, {"hasError": True, "statusCode": 400, "message": {"general": ["Invalid credentials"]}})
        if path in ("/api/v1/auth/google-mobile/", "/api/v1/auth/apple-mobile/", "/api/v1/auth/get-access-token/"):
            return self.reply(200, {"hasError": False, "statusCode": 200, "message": {"general": []},
                                    "response": {"forwarded": body}})
        self.reply(404, {"detail": "not found"})


# ---------------------------------------------------------------- HTTP

def contract_headers(raw) -> dict:
    out = {}
    for name in CONTRACT_HEADERS:
        value = raw.get(name)
        if value is not None and name in LIST_HEADERS:
            value = ", ".join(sorted(v.strip().lower() for v in value.split(",")))
        out[name] = value
    return out


def call(base: str, req: dict) -> dict:
    headers = {} if req.get("no_origin") else {"Origin": ORIGIN}
    if req.get("preflight"):
        headers["Access-Control-Request-Method"], headers["Access-Control-Request-Headers"] = req["preflight"]
    if req.get("token"):
        headers["Authorization"] = f"Bearer {req['token']}"
    data = None
    if "body" in req:
        if req.get("form"):
            data = urllib.parse.urlencode(req["body"], doseq=True).encode()
            headers["Content-Type"] = "application/x-www-form-urlencoded"
        elif isinstance(req["body"], bytes):
            data = req["body"]
            headers["Content-Type"] = req.get("ctype", "application/json")
        else:
            data = json.dumps(req["body"]).encode()
            headers["Content-Type"] = "application/json"
    r = urllib.request.Request(base + req["path"], data=data, method=req["method"], headers=headers)
    try:
        with urllib.request.urlopen(r, timeout=180) as res:
            status, raw, got = res.status, res.read(), contract_headers(res.headers)
    except urllib.error.HTTPError as e:
        status, raw, got = e.code, e.read(), contract_headers(e.headers)
    try:
        body = json.loads(raw)
    except ValueError:
        body = {"<non-json>": raw[:200].decode(errors="replace")}
    return {"status": status, "json": body, "headers": got}


# ---------------------------------------------------------------- normalisation and diff

def norm(v, key: str | None = None):
    if isinstance(v, dict):
        return {k: norm(x, k) for k, x in v.items()}
    if isinstance(v, list):
        items = [norm(x) for x in v]
        if key == "roles" and all(isinstance(i, str) for i in items):
            return sorted(items)
        return items
    return v


def tie_of(row) -> tuple | None:
    if not isinstance(row, dict):
        return None
    t = tuple(row[k] for k in TIE_KEYS if k in row)
    return t or None


def canon(v) -> str:
    return json.dumps(v, sort_keys=True, ensure_ascii=False)


def diff(a, b, path: str = "") -> list[dict]:
    """Differences between two normalised values; rows tied on TIE_KEYS compare as sets."""
    if isinstance(a, float) or isinstance(b, float):
        if isinstance(a, (int, float)) and isinstance(b, (int, float)) and not isinstance(a, bool) \
                and not isinstance(b, bool) and abs(a - b) <= EPSILON:
            return []
    if isinstance(a, dict) and isinstance(b, dict):
        out = []
        for k in list(a) + [k for k in b if k not in a]:
            if k not in a:
                out.append({"path": f"{path}.{k}", "dj": "<missing>", "rs": b[k]})
            elif k not in b:
                out.append({"path": f"{path}.{k}", "dj": a[k], "rs": "<missing>"})
            else:
                out += diff(a[k], b[k], f"{path}.{k}")
        return out
    if isinstance(a, list) and isinstance(b, list):
        ties_a, ties_b = [tie_of(r) for r in a], [tie_of(r) for r in b]
        if a and b and all(ties_a) and all(ties_b):
            return diff_ranked(a, b, ties_a, ties_b, path)
        if len(a) != len(b):
            return [{"path": f"{path}[len]", "dj": len(a), "rs": len(b)}]
        out = []
        for i, (x, y) in enumerate(zip(a, b)):
            out += diff(x, y, f"{path}[{i}]")
        return out
    if a != b:
        return [{"path": path, "dj": a, "rs": b}]
    return []


def diff_ranked(a: list, b: list, ties_a: list, ties_b: list, path: str) -> list[dict]:
    """Ranked rows: same tie sequence; inside a tie group rows (and ranks) compare as multisets.
    A tie group cut by the page edge may hold different members: tagged tie-boundary."""
    if ties_a != ties_b:
        return [{"path": f"{path}[ties]", "dj": ties_a, "rs": ties_b}]
    out = []
    groups = [list(g) for _, g in __import__("itertools").groupby(range(len(a)), key=lambda i: ties_a[i])]
    for n, idx in enumerate(groups):
        strip = lambda r: canon({k: v for k, v in r.items() if k != "rank"})  # noqa: E731
        ra = collections.Counter(strip(a[i]) for i in idx)
        rb = collections.Counter(strip(b[i]) for i in idx)
        ranks_a = sorted(a[i].get("rank") for i in idx if a[i].get("rank") is not None)
        ranks_b = sorted(b[i].get("rank") for i in idx if b[i].get("rank") is not None)
        if len(idx) == 1:
            out += diff(a[idx[0]], b[idx[0]], f"{path}[{idx[0]}]")
            continue
        if ra != rb or ranks_a != ranks_b:
            edge = n in (0, len(groups) - 1)
            out.append({"path": f"{path}[{idx[0]}..{idx[-1]}]", "tag": "tie-boundary" if edge else "tie-group",
                        "dj": sorted((ra - rb).elements()), "rs": sorted((rb - ra).elements()),
                        "ranks": [ranks_a, ranks_b]})
    return out


# ---------------------------------------------------------------- fixtures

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


def django_hash(raw: str, salt: str, iterations: int = 600_000) -> str:
    dk = hashlib.pbkdf2_hmac("sha256", raw.encode(), salt.encode(), iterations)
    return f"pbkdf2_sha256${iterations}${salt}${base64.b64encode(dk).decode()}"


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


def hook_view(db: str, messages: list[str], user: str) -> list[str]:
    """Discord messages with new karma-log ids masked, once the row is found in that copy."""
    def mask(m):
        def one(match):
            i = match.group(0)
            if i == user:
                return i
            found = sql(db, "SELECT 1 FROM karma_activity_log WHERE id = %s AND user_id = %s", i, user)
            return "<new karma_activity_log row>" if found else i
        return UUID_RE.sub(one, m)
    return sorted(mask(m) for m in messages)


def rows_for(db: str, check: str, user: str) -> list[list[str]]:
    query = CHECKS[check]
    rows = sql(db, query, *([user] * query.count("%s")))
    return [[password_view(r[0])] for r in rows] if check == "password" else rows


# ---------------------------------------------------------------- classification

def general(res: dict) -> list:
    j = res["json"]
    return (j.get("message") or {}).get("general", []) if isinstance(j, dict) else []


def header_diffs(dj: dict, rs: dict) -> list[dict]:
    return [{"path": f"<header:{k}>", "dj": v, "rs": rs["headers"][k]} for k, v in dj["headers"].items()
            if rs["headers"][k] != v]


def classify(req: dict, dj: dict, rs: dict, diffs: list[dict], ctx: dict) -> tuple[str, list[str]]:
    """INTENDED only if one rule explains the whole request; returns the rule codes. No rule explains a
    header difference: browsers would see it."""
    if not diffs:
        return "MATCH", []
    if any(d["path"].startswith("<header:") for d in diffs):
        return "REGRESSION", ["response headers differ"]
    for code, rule in RULES:
        why = rule(req, dj, rs, diffs, ctx)
        if why:
            return "INTENDED", [f"{code}: {why}"]
    return "REGRESSION", []


def rust_fold(text: str) -> str:
    """platform::search::fold: NFKD, combining marks dropped, ß -> ss, lowercase."""
    out = []
    for c in unicodedata.normalize("NFKD", text):
        if unicodedata.combining(c):
            continue
        out.append("ss" if c in "ßẞ" else c.lower())
    return "".join(out)


def rows_of(res: dict) -> list:
    r = res["json"].get("response") if isinstance(res["json"], dict) else None
    return r.get("data", []) if isinstance(r, dict) else (r or [])


def only_paths(diffs: list[dict], *prefixes: str) -> bool:
    return all(d["path"].startswith(prefixes) for d in diffs)


def placeholders(n: int) -> str:
    return ", ".join(["%s"] * n)


MONTH = ("k.created_at >= DATE_FORMAT(UTC_TIMESTAMP(), '%Y-%m-01') "
         "AND k.created_at < DATE_FORMAT(UTC_TIMESTAMP(), '%Y-%m-01') + INTERVAL 1 MONTH")


def user_has(db: str, uid: str, table: str) -> bool:
    return bool(sql(db, f"SELECT 1 FROM {table} WHERE user_id = %s LIMIT 1", uid))


def r_b1(req, dj, rs, diffs, ctx):
    m = req["meta"]
    if m.get("kind") != "no_wallet" or dj["status"] != 500 or rs["status"] != 200:
        return None
    if user_has(ctx["args"].dj_db, m["user"], "wallet"):
        return None
    karma = (rs["json"].get("response") or {}).get("karma", 0) if isinstance(rs["json"].get("response"), dict) else 0
    return "no wallet row: Django 500, Rust karma 0" if karma in (0, None) else None


def r_b2(req, dj, rs, diffs, ctx):
    m = req["meta"]
    if m.get("kind") != "no_settings" or dj["status"] != 500 or user_has(ctx["args"].dj_db, m["user"], "user_settings"):
        return None
    if rs["status"] == 400 and general(rs) == ["Private Profile"]:
        return "no user_settings row: Django 500, Rust treats it as private"
    return None


def r_b3(req, dj, rs, diffs, ctx):
    m = req["meta"]
    if m.get("kind") not in ("unknown", "suspended") or dj["status"] != 500:
        return None
    active = sql(ctx["args"].dj_db, "SELECT 1 FROM user WHERE muid = %s AND suspended_at IS NULL "
                                    "AND suspended_by IS NULL", m["muid"])
    if not active and rs["status"] == 400 and general(rs) == ["Invalid muid"]:
        return f"{m['kind']} muid: Django 500, Rust 400 Invalid muid"
    return None


def r_b4(req, dj, rs, diffs, ctx):
    if req["name"] != "own:karma-feed/" or not only_paths(diffs, ".response.top_college"):
        return None
    oracle = sql(ctx["args"].rs_db, """
        SELECT o.title, SUM(m.k) FROM
          (SELECT k.user_id, SUM(k.karma) k FROM karma_activity_log k
           WHERE k.appraiser_approved = 1
             AND k.created_at >= DATE_FORMAT(UTC_TIMESTAMP() - INTERVAL 1 MONTH, '%Y-%m-01')
             AND k.created_at < DATE_FORMAT(UTC_TIMESTAMP(), '%Y-%m-01') GROUP BY k.user_id) m
        JOIN (SELECT DISTINCT l.user_id, l.org_id FROM user_organization_link l
              JOIN organization o ON o.id = l.org_id AND o.org_type = 'College') c ON c.user_id = m.user_id
        JOIN organization o ON o.id = c.org_id JOIN user u ON u.id = m.user_id
        WHERE u.suspended_at IS NULL AND u.suspended_by IS NULL
        GROUP BY o.id, o.title ORDER BY 2 DESC""")
    top = rs["json"]["response"]["top_college"]
    best = int(oracle[0][1]) if oracle else 0
    winners = {t for t, k in oracle if int(k) == best}
    if top["karma"] == best and (top["name"] in winners or (not oracle and top["name"] is None)):
        return f"top college recomputed (College orgs, distinct links, approved, UTC last month) = {best}"
    return None


def month_sums(db: str, muids: list[str]) -> dict[str, tuple[int, int]]:
    if not muids:
        return {}
    rows = sql(db, f"""SELECT u.muid, CAST(SUM(CASE WHEN k.appraiser_approved = 1 THEN k.karma ELSE 0 END) AS SIGNED),
                              CAST(SUM(k.karma) AS SIGNED)
                       FROM karma_activity_log k JOIN user u ON u.id = k.user_id
                       WHERE u.muid IN ({placeholders(len(muids))}) AND {MONTH} GROUP BY u.muid""", *muids)
    return {r[0]: (int(r[1]), int(r[2])) for r in rows}


def r_b5(req, dj, rs, diffs, ctx):
    if req["meta"].get("board") != "students-monthly" or dj["status"] != 200 or rs["status"] != 200:
        return None
    if not only_paths(diffs, ".response"):
        return None
    a, b = rows_of(dj), rows_of(rs)
    sums = month_sums(ctx["args"].rs_db, sorted({r["muid"] for r in a + b}))
    if any(sums.get(r["muid"], (0, 0))[1] != r["total_karma"] for r in a):
        return None
    if any(sums.get(r["muid"], (0, 0))[0] != r["total_karma"] for r in b):
        return None
    if any(x["total_karma"] < y["total_karma"] for x, y in zip(b, b[1:])):
        return None
    term = req["meta"].get("search")
    if term and term.strip():
        if any(term.casefold() not in (r["full_name"].casefold() + "\n" + r["muid"].casefold()) for r in a):
            return None
        if any(rust_fold(term) not in (rust_fold(r["full_name"]) + "\n" + rust_fold(r["muid"])) for r in b):
            return None
    return "monthly karma recomputed per row: Django counts every log, Rust approved logs only"


def r_b6(req, dj, rs, diffs, ctx):
    if not req["name"].endswith("-mentor") or dj["status"] != 200 or rs["status"] != 200:
        return None
    a, b = rows_of(dj), rows_of(rs)
    ids = [r["mentor_id"] for r in a]
    if not ids:
        return None
    suspended = {r[0] for r in sql(ctx["args"].dj_db, f"""SELECT id FROM user WHERE id IN ({placeholders(len(ids))})
                 AND (suspended_at IS NOT NULL OR suspended_by IS NOT NULL)""", *ids)}
    kept = [dict(r) for r in a if r["mentor_id"] not in suspended]
    for i, r in enumerate(kept, start=1):
        r["rank"] = i
    if suspended and not diff(norm(kept), norm(b)):
        return f"{len(suspended)} suspended mentor(s) listed by Django; the rest identical"
    return None


def full_board(base: str, path: str) -> list[dict]:
    rows, page = [], 1
    while True:
        res = call(base, {"method": "GET", "path": f"{path}?perPage=1000&pageIndex={page}"})
        rows += res["json"]["response"]["data"]
        if not res["json"]["response"]["pagination"]["isNext"]:
            return rows
        page += 1


def r_b7(req, dj, rs, diffs, ctx):
    """College boards: Django searched its cached list with str.casefold (accent-sensitive);
    Rust folds accents everywhere. Both search results are rebuilt from each side's full board."""
    term, board = req["meta"].get("search"), req["meta"].get("board")
    if not term or board not in ("college", "college-monthly") or dj["status"] != 200 or rs["status"] != 200:
        return None
    path = req["path"].split("?")[0]
    full_dj, full_rs = full_board(ctx["args"].django, path), full_board(ctx["args"].rust, path)
    if diff(norm(full_dj), norm(full_rs)):
        return None
    hit_dj = [r for r in full_dj if any(term.casefold() in str(r[f]).casefold() for f in ("title", "code"))]
    hit_rs = [r for r in full_rs if any(rust_fold(term) in rust_fold(str(r[f])) for f in ("title", "code"))]
    if diff(norm(hit_dj[:50]), norm(rows_of(dj))) or diff(norm(hit_rs[:50]), norm(rows_of(rs))):
        return None
    if dj["json"]["response"]["pagination"]["count"] != len(hit_dj) or \
            rs["json"]["response"]["pagination"]["count"] != len(hit_rs):
        return None
    return f"search {term!r}: Django {len(hit_dj)} hits (casefold only), Rust {len(hit_rs)} (accents folded)"


def r_b20(req, dj, rs, diffs, ctx):
    edge = req["meta"].get("edge", "")
    if edge not in ("pageIndex=0", "pageIndex=-3"):
        return None
    page1 = {**req, "path": req["path"].split("?")[0] + "?pageIndex=1"}
    r1, d1 = call(ctx["args"].rust, page1), call(ctx["args"].django, page1)
    if not diff(norm(r1["json"]), norm(rs["json"])) and not diff(norm(d1["json"]), norm(r1["json"])):
        return f"{edge}: Rust serves page 1 (identical to Django's page 1); Django sliced from the end"
    return None


UNORDERED = {"own:ig-edit/": None, "user-profile/muid": "interest_groups", "own:user-profile/": "interest_groups",
             "own:edit": "communities", "edit:communities": "communities", "edit:valid": "communities",
             "edit:form": "communities"}


def r_b21(req, dj, rs, diffs, ctx):
    if req["name"] not in UNORDERED or dj["status"] != 200 or rs["status"] != 200:
        return None
    key = UNORDERED[req["name"]]
    if any(d["path"].startswith("<") for d in diffs):
        return None

    def split(res):
        r = res["json"]["response"]
        if key is None:
            return r, None
        return r.get(key, []), {k: v for k, v in r.items() if k != key}

    (a, rest_a), (b, rest_b) = split(dj), split(rs)
    if collections.Counter(map(canon, norm(a))) != collections.Counter(map(canon, norm(b))):
        return None
    if diff(norm(rest_a), norm(rest_b)):
        return None
    return f"same {key or 'interest groups'}; Django's query had no ORDER BY (index order), Rust sorts"


def r_b16(req, dj, rs, diffs, ctx):
    if req["name"] != "badges/muid" or not only_paths(diffs, ".response.completed_tasks"):
        return None
    a, b = dj["json"]["response"]["completed_tasks"], rs["json"]["response"]["completed_tasks"]
    if not set(b) <= set(a) or set(a) == set(b):
        return None
    for title in set(a) - set(b):
        logs = sql(ctx["args"].dj_db, """SELECT COUNT(*), COALESCE(SUM(k.appraiser_approved = 1), 0)
                                        FROM karma_activity_log k
                                        JOIN task_list t ON t.id = k.task_id JOIN user u ON u.id = k.user_id
                                        WHERE u.muid = %s AND t.title = %s""", req["meta"]["muid"], title)
        if int(logs[0][0]) == 0 or int(logs[0][1]) != 0:
            return None
    return "Django showed TFP badges whose only logs are unapproved; Rust shows approved ones"


def r_d1(req, dj, rs, diffs, ctx):
    if dj["status"] != 400 or rs["status"] != 400 or [d["path"] for d in diffs] != [".message.general[0]"]:
        return None
    if diffs[0]["dj"].startswith("JSON parse error - ") and diffs[0]["rs"].startswith("JSON parse error - "):
        return "parser's own wording after 'JSON parse error - '"
    return None


def r_d2(req, dj, rs, diffs, ctx):
    if req["name"] == "unknown-route" and dj["status"] == rs["status"] == 404 and "<non-json>" in dj["json"] \
            and rs["json"].get("statusCode") == 404:
        return "unrouted path: JSON 404 envelope, not Django's HTML page (never reached behind nginx)"
    return None


def r_b12(req, dj, rs, diffs, ctx):
    if req["meta"].get("rule") != "B12" or dj["status"] != 200 or rs["status"] != 400:
        return None
    if (rs["json"].get("response") or {}).get("communities") != ["One or more communities are invalid"]:
        return None
    a = rows_for(ctx["args"].dj_db, "communities", req["meta"]["user"])
    b = rows_for(ctx["args"].rs_db, "communities", req["meta"]["user"])
    college = req["body"]["communities"][0]
    if [college, "1"] in a and a.count([college, "1"]) > b.count([college, "1"]):
        return "Django made a verified link to a College sent as a community; Rust refused it"
    return None


def r_b14(req, dj, rs, diffs, ctx):
    if req["meta"].get("rule") != "B14":
        return None
    for d in diffs:
        if d["path"] == ".response.mobile" and d["dj"] == "" and d["rs"] is None:
            continue
        if d["path"] == "<rows:user>" and len(d["dj"]) == len(d["rs"]) == 1:
            x, y = d["dj"][0], d["rs"][0]
            if x[2] == "" and y[2] == "<null>" and x[:2] + x[3:] == y[:2] + y[3:]:
                continue
        return None
    return "cleared mobile stored as NULL, not '' (unique index)"


def r_b22(req, dj, rs, diffs, ctx):
    if req["meta"].get("rule") != "B22" or dj["status"] != 500 or rs["status"] != 400:
        return None
    stored = sql(ctx["args"].dj_db, "SELECT password IS NULL FROM user WHERE id = %s", req["meta"]["user"])
    if stored == [["1"]] and general(rs) == ["Current Password is incorrect"] \
            and not [d for d in diffs if d["path"].startswith("<rows")]:
        return "no password set: Django's check_password(x, None) raised TypeError (500)"
    return None


def r_b25(req, dj, rs, diffs, ctx):
    """B25 (ADR 0014): the new password is stored as typed and must have 8 characters."""
    if req["meta"].get("rule") != "B25":
        return None
    rows = [d for d in diffs if d["path"] == "<rows:password>"]
    if len(rows) != 1:
        return None
    was, now = rows[0]["dj"], rows[0]["rs"]
    short = req["body"]["password"] == "short"
    if short and dj["status"] == 200 and rs["status"] == 400 \
            and (rs["json"].get("response") or {}).get("password") == ["Ensure this field has at least 8 characters."] \
            and "<verifies short>" in was[0][0] and "<verifies old-pass-1>" in now[0][0]:
        return "Django saved a 5-character password; Rust refuses it and keeps the old one"
    if not short and dj["status"] == rs["status"] == 200 and len(diffs) == 1 \
            and "<verifies new-pass-1>" in was[0][0] and "<verifies  new-pass-1 >" in now[0][0]:
        return "Django trimmed the new password; Rust stores it as typed (the padded current one still matched)"
    return None


RULES = [("B1", r_b1), ("B2", r_b2), ("B3", r_b3), ("B4", r_b4), ("B5", r_b5), ("B6", r_b6), ("B7", r_b7),
         ("B12", r_b12), ("B14", r_b14), ("B16", r_b16), ("B20", r_b20), ("B21", r_b21), ("B22", r_b22), ("B25", r_b25),
         ("D1", r_d1), ("D2", r_d2)]


# ---------------------------------------------------------------- run

def run_reads(args, seed: int, fx: dict) -> list[dict]:
    ctx = {"seed": seed, "fx": fx, "args": args}
    results = []
    for req in read_requests(fx, seed):
        dj, rs = call(args.django, req), call(args.rust, req)
        diffs = [{"path": ".status", "dj": dj["status"], "rs": rs["status"]}] if dj["status"] != rs["status"] else []
        diffs += diff(norm(dj["json"]), norm(rs["json"]), "")
        diffs += header_diffs(dj, rs)
        verdict, why = classify(req, dj, rs, diffs, ctx)
        results.append({"phase": "read", "name": req["name"], "method": req["method"], "path": req["path"],
                        "verdict": verdict, "why": why, "diffs": diffs[:20], "status": [dj["status"], rs["status"]]})
    return results


def run_writes(args, seed: int, fx: dict, upstream: Upstream) -> list[dict]:
    """After every seed's reads: a write changes karma, and Django's cached boards and Rust's
    60 s snapshot would then disagree for a while by design."""
    ctx = {"seed": seed, "fx": fx, "args": args}
    results = []
    upstream.take_hooks()
    setup_writes(args, fx, seed)
    for req in write_requests(fx, seed):
        dj, rs = call(args.django, req), call(args.rust, req)
        diffs = [{"path": ".status", "dj": dj["status"], "rs": rs["status"]}] if dj["status"] != rs["status"] else []
        diffs += diff(norm(dj["json"]), norm(rs["json"]), "")
        diffs += header_diffs(dj, rs)
        for check in req["check"]:
            a, b = rows_for(args.dj_db, check, req["meta"]["user"]), rows_for(args.rs_db, check, req["meta"]["user"])
            if a != b:
                diffs.append({"path": f"<rows:{check}>", "dj": a, "rs": b})
        time.sleep(0.3)
        hooks = upstream.take_hooks()
        user = req["meta"]["user"]
        hj, hr = hook_view(args.dj_db, hooks["dj"], user), hook_view(args.rs_db, hooks["rs"], user)
        if hj != hr:
            diffs.append({"path": "<discord>", "dj": hj, "rs": hr})
        verdict, why = classify(req, dj, rs, diffs, ctx)
        results.append({"phase": "write", "name": req["name"], "method": req["method"], "path": req["path"],
                        "verdict": verdict, "why": why, "diffs": diffs[:20], "status": [dj["status"], rs["status"]]})
    return results


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--seeds", type=int, nargs="+", default=[1, 2, 3, 4, 5])
    ap.add_argument("--django", default="http://127.0.0.1:8101")
    ap.add_argument("--rust", default="http://127.0.0.1:8201")
    ap.add_argument("--dj-db", default="mu_parity_dj")
    ap.add_argument("--rs-db", default="mu_parity_rs")
    ap.add_argument("--reads-only", action="store_true", help="skip the mutating writes")
    ap.add_argument("--out", default=str(HERE.parent / "bench" / "results" / "parity.json"))
    args = ap.parse_args()

    upstream = Upstream()
    threading.Thread(target=upstream.serve_forever, daemon=True).start()
    fxs = {s: fixtures(args.dj_db, s) for s in args.seeds}
    seeds = [{"seed": s, "results": run_reads(args, s, fxs[s])} for s in args.seeds]
    if not args.reads_only:
        for entry in seeds:
            entry["results"] += run_writes(args, entry["seed"], fxs[entry["seed"]], upstream)
    upstream.shutdown()

    total = collections.Counter()
    for s in seeds:
        c = collections.Counter(r["verdict"] for r in s["results"])
        total += c
        print(f"seed {s['seed']}: {len(s['results'])} requests  MATCH {c['MATCH']}  INTENDED {c['INTENDED']}  "
              f"REGRESSION {c['REGRESSION']}")
    why = collections.Counter(w.split(":")[0] for s in seeds for r in s["results"] for w in r["why"])
    print("total:", dict(total), " intended by rule:", dict(sorted(why.items())))
    regress = collections.Counter(r["name"] for s in seeds for r in s["results"] if r["verdict"] == "REGRESSION")
    for name, n in regress.most_common():
        print(f"  REGRESSION x{n}: {name}")
    Path(args.out).write_text(json.dumps({"epsilon": EPSILON, "seeds": seeds}, ensure_ascii=False, indent=1,
                                         default=str))
    print(f"wrote {args.out}")
    return 1 if total["REGRESSION"] else 0


if __name__ == "__main__":
    raise SystemExit(main())
