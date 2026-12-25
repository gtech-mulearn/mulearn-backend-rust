"""Wave 4d helpers shared by the `lf:` modules (the leftovers of waves 0 to 3): the MARK, fixed ids, the user
pickers, header, burst and broker hooks, and the Django cache keys the area touches.

Every row a 4d setup or request creates carries the seed's MARK: `W4D<seed>` at the start of titles and names,
`#w4d<seed>-` at the start of task hashtags; rows with no text column (capability and role links, campaigns)
have fixed ids. Setup ids are uuid5 values of the seed and a name (namespace `mulearn-parity-w4d`), so both
copies hold the same ids.

All 4d users who sign in come from `POOL`: active learners (Student/Mulearner roles only, no company, no mentor
profile) with no verified College link, which no 4a, 4b or 4c picker takes (theirs need one). Write users are
`PER_SEED` per seed from the end of the user table, after the first `SKIP` (the cx area picks public users from
that end); read callers come from the other end and never from the write users' stretch, so no read warms
Django's 60 s role cache for a user a setup grants a role to. Users only looked at (rank, permute, QR targets)
can be anyone.
"""

from __future__ import annotations

import base64
import json
import subprocess
import urllib.request
import uuid

from ..core import call, sql
from .b_common import _Header, both, chain, drop_cache, forget, insert, multipart, nth, workbook  # noqa: F401
from .common import ACTIVE, LEARNER_ONLY, WHEN, adder, admin  # noqa: F401  (re-exported)

ROOT = "/api/v1/"
PER_SEED = 12
SKIP = 40
SEEDS = 5  # the most seeds a run takes (parity.py's default): read callers stay clear of all their write users
VERSION = ":1:dynamic_access:version"  # both servers key capability grants on it (wave2/team.py)
BEAT = ":1:beat_test_count"  # Django's cache key of the beat probe's counter (mu_celery/beat_test_cron.py)
EMAIL_RATE = 30  # W2-REG-28: email checks a client may make in an hour (accounts::lookups::EMAIL_RATE)
CLAIM_TASK = "mu_celery.achievement_tasks.bulk_check_and_issue_achievements"
POOL = f"""{ACTIVE} AND {LEARNER_ONLY} AND u.muid <> 'system@mulearn'
           AND NOT EXISTS (SELECT 1 FROM company c WHERE c.company_user_id = u.id)
           AND NOT EXISTS (SELECT 1 FROM user_mentor m WHERE m.user_id = u.id)
           AND NOT EXISTS (SELECT 1 FROM user_organization_link l JOIN organization o ON o.id = l.org_id
                           WHERE l.user_id = u.id AND l.verified = 1 AND o.org_type = 'College')"""
SETTINGS = "EXISTS (SELECT 1 FROM user_settings s WHERE s.user_id = u.id AND {})"


def mark(seed: int) -> str:
    return f"W4D{seed}"


def tag(seed: int) -> str:
    """The start of every task hashtag of the seed."""
    return f"#w4d{seed}-"


def fixed(seed: int, name: str) -> str:
    return str(uuid.uuid5(uuid.NAMESPACE_URL, f"mulearn-parity-w4d/{seed}/{name}"))


def quoted(ids: list[str]) -> str:
    """Ids as an SQL list (ids are uuids or muids the copy holds; none has a quote)."""
    return ", ".join("'" + i.replace("'", "''") + "'" for i in ids) or "''"


def ascii_rows(rows: list[list[str]]) -> list[list[str]]:
    """Rows whose muid (column 1) is ASCII: it goes into a header and a path as it is."""
    return [r for r in rows if r[1].isascii()]


def caller(db: str, seed: int, where: str, offset: int = 0) -> list[str]:
    """The seed's read caller matching `where`: [id, muid, email], from the start of `POOL`."""
    top = sql(db, f"SELECT u.id FROM user u WHERE {POOL} ORDER BY u.id DESC LIMIT {SKIP + PER_SEED * SEEDS}")
    rows = sql(db, f"""SELECT u.id, u.muid, u.email FROM user u WHERE {POOL} AND {where}
                       AND u.id NOT IN ({quoted([r[0] for r in top])}) ORDER BY u.id LIMIT 40""")
    return nth(ascii_rows(rows)[:8], seed, offset)


def target(db: str, seed: int, where: str, offset: int = 0) -> list[str]:
    """The seed's pick of any user matching `where` (only looked at, never signed in): [id, muid, email]."""
    rows = sql(db, f"SELECT u.id, u.muid, u.email FROM user u WHERE {where} ORDER BY u.id LIMIT 40")
    return nth(ascii_rows(rows)[:6], seed, offset)


def crowd(db: str, seed: int) -> list[list[str]]:
    """The seed's write users: [id, muid, is_public, terms approved, settings rows], `PER_SEED` of the pool."""
    rows = sql(db, f"""SELECT u.id, u.muid, IFNULL(MIN(s.is_public), '-'), IFNULL(MIN(s.is_userterms_approved), '-'),
                              COUNT(s.id)
                       FROM user u LEFT JOIN user_settings s ON s.user_id = u.id WHERE {POOL}
                       GROUP BY u.id, u.muid ORDER BY u.id DESC LIMIT {PER_SEED}
                       OFFSET {SKIP + PER_SEED * (seed - 1)}""")
    if len(rows) < PER_SEED:
        raise SystemExit(f"wave4d: only {len(rows)} write users for seed {seed}")
    return rows


def cast(rows: list[list[str]], wants: dict) -> dict:
    """Write users by name: each name takes the first unused row its tests (functions of the row, in order of
    preference) accept."""
    out, used = {}, set()
    for name, tests in wants.items():
        tests = tests if isinstance(tests, tuple) else (tests,)
        row = next((r for t in tests for r in rows if r[0] not in used and t(r)), None)
        if row is None:
            raise SystemExit(f"wave4d: no write user for {name}")
        used.add(row[0])
        out[name] = row
    return out


def role(args, seed: int, key: str, user_id: str, title: str) -> str:
    """A verified, active role link with a fixed id (`role-<key>`)."""
    rid = fixed(seed, f"role-{key}")
    both(args, f"""INSERT INTO user_role_link (id, user_id, role_id, verified, is_active, created_by, created_at)
                   SELECT %s, %s, r.id, 1, 1, %s, '{WHEN}' FROM role r WHERE r.title = %s""",
         rid, user_id, user_id, title)
    return rid


def capability(args, seed: int, key: str, user_id: str, kind: str, by: str) -> str:
    """A `dynamic_user` grant (fixed id `cap-<key>`); the version key makes both servers read grants again."""
    cid = fixed(seed, f"cap-{key}")
    insert(args, "dynamic_user", {"id": cid, "type": kind, "user_id": user_id, "updated_by": by, "updated_at": WHEN,
                                  "created_by": by, "created_at": WHEN})
    drop_cache(VERSION)
    return cid


def headed(headers: dict) -> dict:
    """`before`/`after` that send `headers` with the request to both servers (`core.call` sends no header of its
    own): `before` installs an opener that adds them, `after` puts the default opener back."""
    def before() -> None:
        urllib.request.install_opener(urllib.request.build_opener(_Header(headers)))

    def after(_args) -> None:
        urllib.request.install_opener(None)
    return {"before": before, "after": after}


def hooks(*parts: dict) -> dict:
    """One `before` and one `after` from several `{before, after}` pairs, each run in order."""
    befores = [p["before"] for p in parts if p.get("before")]

    def before() -> None:
        for b in befores:
            b()
    return {"before": before, "after": chain(*[p.get("after") for p in parts])}


def burst(fx: dict, req: dict, n: int):
    """A `before` hook for `req`: `n` copies of it, from its client, to the server `core.send` is about to call
    (Django first, then Rust; the base URLs are the ones the setup stored in `fx["servers"]`), so the request
    itself is the n+1-th of that client. The copies are not compared."""
    calls = {"n": 0}

    def before() -> None:
        base = fx["servers"][calls["n"] % 2]
        calls["n"] += 1
        copy = {k: req[k] for k in ("method", "path", "body", "client", "token", "form") if req.get(k) is not None}
        for _ in range(n):
            call(base, copy)
    return before


def redis(db: int, *argv: str) -> str:
    """One redis-cli command on the bench Redis (db 1: Django's cache; db 2: the Celery broker both servers use)."""
    out = subprocess.run(["podman", "exec", "mulearn-bench-redis", "redis-cli", "-n", str(db), *argv],
                         check=True, capture_output=True, text=True)
    return out.stdout.strip()


def cache_set(key: str, value: str) -> None:
    """Sets one Django cache key (Redis db 1, which both servers read), as django-redis stores an integer."""
    redis(1, "SET", key, value)


def queued(req: dict) -> dict:
    """`before`/`after` that catch the Celery message each server queues for `req` (both push onto the broker's
    `celery` list, newest first). `before` notes the list's length before each send and takes Django's message
    before Rust is called; `lf_rows` takes Rust's lazily (rows are read before `after`); `after` removes both, so
    no job the seed queued stays on the broker."""
    q = req["meta"].setdefault("queue", {})
    calls = {"n": 0}

    def before() -> None:
        size = int(redis(2, "LLEN", "celery") or 0)
        if calls["n"] % 2 == 0:
            q.clear()
            q["start"] = size
        else:
            q["mid"] = size
            q["dj"] = redis(2, "LINDEX", "celery", "0") if size > q["start"] else None
        calls["n"] += 1

    def after(_args) -> None:
        for side in ("dj", "rs"):
            if q.get(side) and CLAIM_TASK in q[side]:
                redis(2, "LREM", "celery", "1", q[side])
        q.clear()
    return {"before": before, "after": after}


def queue_rows(meta: dict, side: str) -> list[list[str]]:
    """The job one server queued for the request: [`queued`, task, date_from_str, date_to_str, performed_by]."""
    q = meta.get("queue") or {}
    if "mid" not in q:
        return []
    if side == "rs" and "rs" not in q:
        size = int(redis(2, "LLEN", "celery") or 0)
        q["rs"] = redis(2, "LINDEX", "celery", "0") if size > q["mid"] else None
    raw = q.get(side)
    if not raw or CLAIM_TASK not in raw:
        return []
    try:
        msg = json.loads(raw)
        _, kwargs, _ = json.loads(base64.b64decode(msg["body"]))
    except (ValueError, KeyError, TypeError):
        return [["queued", "<unreadable message>"]]
    return [["queued", msg["headers"]["task"], str(kwargs.get("date_from_str")), str(kwargs.get("date_to_str")),
             str(kwargs.get("performed_by_id"))]]


def then(req: dict, hook) -> dict:
    """Adds an `after(args)` hook to `req`, after the ones it has."""
    req["after"] = chain(req.get("after"), hook)
    return req
