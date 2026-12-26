#!/usr/bin/env python3
"""Every routed operation, once per persona: the end-to-end report's per-operation sweep.

    python3 tools/e2e_sweep.py --census census.json --api http://127.0.0.1:8202 \
        --login http://127.0.0.1:8080 --out sweep.json

Each operation of the Django census (tools/census.py) is sent to a mulearn-api that serves a throwaway copy of
the e2e database (scripts/e2e_sweep.sh starts it), once logged out and once as each persona of
e2e/.auth/personas.json (`--as all`, the admin last) or as the ones named (`--as learner,admin`).
Path parameters take a real id where a list read earlier in the sweep holds one under the same path prefix,
and a dummy otherwise; a read that needs a query parameter gets one (QUERY); writes send `{}`. The order is reads, then creates and edits, then deletes, and
deleting one's own account comes last, so a delete cannot hide a later read. Real deletes are the point: the copy
is dropped afterwards.

Passwords: the admin's comes from E2E_ADMIN_PASSWORD, the others' from e2e/.auth/personas.json (mode 0600).
Neither is printed or written. Messages kept in the output have email addresses and muids masked.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
DUMMY_UUID = "00000000-0000-4000-8000-00000000abcd"
DUMMY = {"int": "1", "uuid": DUMMY_UUID, "path": "x/y.png", "slug": "x"}
PLACEHOLDER = re.compile(r"<(?:(\w+):)?(\w+)>|\(\?P<(\w+)>[^)]*\)")
EMAIL = re.compile(r"[\w.+-]+@[\w-]+(\.[\w-]+)+")
MUID = re.compile(r"\b[\w.-]+@mulearn\b")
PHASES = ("read", "write", "delete", "self-delete")
SELF_DELETE = {("DELETE", "/api/v1/dashboard/profile/")}
# Reads that answer 400 without a query parameter: the sweep sends a plausible one, so it reaches the query.
QUERY = {
    "/api/v1/register/location/": "q=ko",
    "/api/v1/dashboard/campus/execom/search/": "q=a",
    "/api/v1/dashboard/events/calendar/": "start_date=2026-12-01&end_date=2026-12-31",
    "/api/v1/push/admin/audience-options/": "type=roles",
}


def clean(path: str) -> str:
    """The census path as a URL path: anchors dropped, a leading slash.

    >>> clean("^api/v1/x/<str:pk>/$")
    '/api/v1/x/<str:pk>/'
    """
    return "/" + path.replace("^", "").replace("$", "").lstrip("/")


def prefix(path: str) -> str | None:
    """The part of a path before its first parameter, or None when it has none.

    >>> prefix("/api/v1/ig/<str:pk>/edit/")
    '/api/v1/ig/'
    >>> prefix("/api/v1/ig/list/") is None
    True
    """
    m = PLACEHOLDER.search(path)
    return path[: m.start()] if m else None


def fill(path: str, first: str | None = None) -> str:
    """The path with its parameters filled: the first with `first` when given and of a fitting kind, the rest
    (and the first otherwise) with dummies of their converter's kind.

    >>> fill("/a/<int:id>/b/<str:x>/")
    '/a/1/b/00000000-0000-4000-8000-00000000abcd/'
    >>> fill("/a/<str:pk>/", "7f3c")
    '/a/7f3c/'
    >>> fill("/a/<int:pk>/", "7f3c")
    '/a/1/'
    >>> fill("/m/(?P<path>.*)")
    '/m/x/y.png'
    """
    used = [False]

    def one(m: re.Match) -> str:
        kind = "path" if m.group(3) == "path" else (m.group(1) or "str")
        if first is not None and not used[0]:
            used[0] = True
            if kind != "int" or first.isdigit():
                return urllib.parse.quote(first, safe="")
        used[0] = True
        return DUMMY.get(kind, DUMMY_UUID)

    return PLACEHOLDER.sub(one, path)


def ids_in(body: object, limit: int = 5) -> list[str]:
    """Up to `limit` distinct `id` values found anywhere in a JSON body, in document order.

    >>> ids_in({"response": {"data": [{"id": "a", "x": {"id": 3}}, {"id": "a"}, {"id": "b"}]}})
    ['a', '3', 'b']
    """
    found: list[str] = []

    def walk(v: object) -> None:
        if len(found) >= limit:
            return
        if isinstance(v, dict):
            got = v.get("id")
            if isinstance(got, (str, int)) and not isinstance(got, bool) and str(got) and str(got) not in found:
                found.append(str(got))
            for child in v.values():
                walk(child)
        elif isinstance(v, list):
            for child in v:
                walk(child)

    walk(body)
    return found[:limit]


def id_for(path: str, harvested: dict[str, list[str]]) -> str | None:
    """A real id for a path's first parameter: from the shortest read path under the same prefix that gave ids.

    >>> h = {"/a/ig/list/": ["x1"], "/a/ig/": ["x0"], "/a/other/": ["y"]}
    >>> id_for("/a/ig/<str:pk>/", h)
    'x0'
    >>> id_for("/a/zz/<str:pk>/", h) is None
    True
    """
    p = prefix(path)
    if not p:
        return None
    under = sorted((k for k, v in harvested.items() if k.startswith(p) and v), key=len)
    return harvested[under[0]][0] if under else None


def phase(method: str, path: str) -> str:
    """Which pass sends an operation: reads, then creates and edits, then deletes, then deleting one's account.

    >>> [phase("GET", "/x/"), phase("PATCH", "/x/"), phase("DELETE", "/x/<int:id>/")]
    ['read', 'write', 'delete']
    >>> phase("DELETE", "/api/v1/dashboard/profile/")
    'self-delete'
    """
    if (method, path) in SELF_DELETE:
        return "self-delete"
    return {"GET": "read", "DELETE": "delete"}.get(method, "write")


def verdict(status: int) -> str:
    """The sweep's reading of a status.

    >>> [verdict(s) for s in (200, 201, 400, 401, 403, 404, 405, 429, 500, 0)]
    ['ok', 'ok', 'refused', 'denied', 'denied', 'refused', 'refused', 'throttled', 'server-error', 'no-answer']
    """
    if 200 <= status < 300:
        return "ok"
    if status in (401, 403):
        return "denied"
    if status == 429:
        return "throttled"
    if status >= 500:
        return "server-error"
    if status == 0:
        return "no-answer"
    return "refused"


def mask(text: str) -> str:
    """Text with email addresses and muids masked.

    >>> mask("user a.b@x.org or jo-3@mulearn exists")
    'user <email> or <muid> exists'
    """
    return EMAIL.sub("<email>", MUID.sub("<muid>", text))


def message_of(body: object) -> str:
    """A short, masked form of an envelope's message, for the report.

    >>> message_of({"message": {"general": ["Not found"]}})
    'Not found'
    >>> message_of({"message": {"name": ["This field is required."], "x": ["y"]}})
    'name: This field is required.; x: y'
    >>> message_of("<html>")
    ''
    """
    if not isinstance(body, dict):
        return ""
    msg = body.get("message")
    parts: list[str] = []
    if isinstance(msg, dict):
        for k, v in msg.items():
            text = "; ".join(map(str, v)) if isinstance(v, list) else str(v)
            parts.append(text if k == "general" else f"{k}: {text}")
    elif msg is not None:
        parts.append(str(msg))
    return mask("; ".join(parts))[:160]


def send(base: str, method: str, path: str, token: str | None) -> tuple[int, object, float]:
    """One request; returns the status, the parsed body (or None) and the time in milliseconds."""
    data = b"{}" if method in ("POST", "PUT", "PATCH") else None
    headers = {"Content-Type": "application/json", "Accept": "application/json"}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    req = urllib.request.Request(base.rstrip("/") + path, data=data, method=method, headers=headers)
    started = time.perf_counter()
    try:
        with urllib.request.urlopen(req, timeout=60) as res:
            status, raw = res.status, res.read()
    except urllib.error.HTTPError as e:
        status, raw = e.code, e.read()
    except (urllib.error.URLError, TimeoutError, ConnectionError):
        status, raw = 0, b""
    ms = (time.perf_counter() - started) * 1000
    try:
        body = json.loads(raw) if raw else None
    except ValueError:
        body = None
    return status, body, ms


def login(base: str, muid: str, password: str) -> str:
    """An access token from the e2e gateway's login (the authserver behind mulearn-api)."""
    form = urllib.parse.urlencode({"emailOrMuid": muid, "password": password}).encode()
    req = urllib.request.Request(base.rstrip("/") + "/api/v1/auth/user-authentication/", data=form, method="POST",
                                 headers={"Content-Type": "application/x-www-form-urlencoded"})
    with urllib.request.urlopen(req, timeout=60) as res:
        return json.loads(res.read())["response"]["accessToken"]


def operations(census: dict) -> list[tuple[str, str]]:
    """(method, path) for every operation of the census, in census order."""
    return [(m.upper(), clean(r["path"])) for r in census["routes"] for m in r["methods"]]


def sweep(ops, api, personas, out_rows):
    """Run the four passes; `personas` maps a name to a token getter (None for logged out)."""
    harvested: dict[str, list[str]] = {}
    tokens = {name: (get() if get else None) for name, get in personas.items()}
    for current in PHASES:
        for name, get in personas.items():
            for method, path in ops:
                if phase(method, path) != current:
                    continue
                real = id_for(path, harvested)
                url = fill(path, real) + (f"?{QUERY[path]}" if method == "GET" and path in QUERY else "")
                status, body, ms = send(api, method, url, tokens[name])
                if status == 401 and get:  # a 15-minute access token ran out: log in again, once
                    tokens[name] = get()
                    status, body, ms = send(api, method, url, tokens[name])
                if method == "GET" and prefix(path) is None and status == 200 and not harvested.get(path):
                    harvested[path] = ids_in(body)
                out_rows.append({"method": method, "path": path, "persona": name, "phase": current,
                                 "real_id": real is not None and prefix(path) is not None, "status": status,
                                 "verdict": verdict(status), "ms": round(ms, 2), "message": message_of(body)})


def order(keys: list[str], wanted: str) -> list[str]:
    """The personas to sweep as, in order: logged out first and the admin last, so the admin's deletes come after
    every other persona has tried the same rows.

    >>> order(["admin", "learner", "mentor"], "all")
    ['anonymous', 'learner', 'mentor', 'admin']
    >>> order(["admin", "learner", "mentor"], "admin,learner")
    ['anonymous', 'learner', 'admin']
    """
    picked = keys if wanted == "all" else [k for k in keys if k in wanted.split(",")]
    return ["anonymous"] + [k for k in picked if k != "admin"] + (["admin"] if "admin" in picked else [])


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--census", required=True)
    ap.add_argument("--api", default="http://127.0.0.1:8202")
    ap.add_argument("--login", default="http://127.0.0.1:8080")
    ap.add_argument("--personas", default=str(HERE.parent / "e2e" / ".auth" / "personas.json"))
    ap.add_argument("--out", required=True)
    ap.add_argument("--as", dest="who", default="learner,admin", help="'all' or persona keys, comma separated")
    args = ap.parse_args()
    admin_password = os.environ.get("E2E_ADMIN_PASSWORD")
    if not admin_password:
        print("set E2E_ADMIN_PASSWORD", file=sys.stderr)
        return 2
    people = {p["key"]: p for p in json.loads(Path(args.personas).read_text()) if p.get("muid")}

    def getter(key: str):
        p = people[key]
        secret = admin_password if key == "admin" else p.get("password") or os.environ.get(p.get("password_env", ""), "")
        return lambda: login(args.login, p["muid"], secret)

    personas = {k: (None if k == "anonymous" else getter(k)) for k in order(list(people), args.who)}
    rows: list[dict] = []
    sweep(operations(json.loads(Path(args.census).read_text())), args.api, personas, rows)
    Path(args.out).write_text(json.dumps(rows, indent=1))
    counts: dict[tuple[str, str], int] = {}
    for r in rows:
        counts[(r["persona"], r["verdict"])] = counts.get((r["persona"], r["verdict"]), 0) + 1
    for key in sorted(counts):
        print(f"{key[0]:10} {key[1]:13} {counts[key]}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
