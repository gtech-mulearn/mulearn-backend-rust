"""Wave 4 helpers shared by the area modules: user pickers, fixed ids, the MARK prefix and the request builder.

Every row a wave 4 setup or request creates carries the seed's MARK, `W4A<seed>` in titles and names and
`w4a<seed>-` in slugs, so the seed's last request can remove it from both copies. Ids of setup rows are
uuid5 values of the seed, the area and a name, so both copies hold the same ids.
"""

from __future__ import annotations

import datetime as dt
import uuid

from ..core import mint, sql

ACTIVE = "COALESCE(u.suspended_at, u.suspended_by) IS NULL"
LEARNER_ONLY = """NOT EXISTS (SELECT 1 FROM user_role_link rl JOIN role rr ON rr.id = rl.role_id
                  WHERE rl.user_id = u.id AND rr.title NOT IN ('Student', 'Mulearner'))"""
ADMIN = f"""SELECT u.id, u.muid FROM user u WHERE {ACTIVE} AND EXISTS (SELECT 1 FROM user_role_link rl
            JOIN role r ON r.id = rl.role_id WHERE rl.user_id = u.id AND r.title = 'Admins' AND rl.verified = 1
            AND rl.is_active = 1) ORDER BY u.id LIMIT 1"""
WHEN = "2026-12-05 09:00:00"
# User offsets per area, so no two areas (or wave 3, which stays below 100) pick the same learners.
BASE = {"ev": 100, "lc": 200, "pj": 300, "ps": 400, "ct": 500}


def mark(seed: int) -> str:
    return f"W4A{seed}"


def slug(seed: int) -> str:
    return f"w4a{seed}-"


def fixed(seed: int, area: str, name: str) -> str:
    return str(uuid.uuid5(uuid.NAMESPACE_URL, f"mulearn-parity-w4/{seed}/{area}/{name}"))


def shared(name: str) -> str:
    """An id shared by every seed (rows added once, with INSERT IGNORE)."""
    return str(uuid.uuid5(uuid.NAMESPACE_URL, f"mulearn-parity-w4/shared/{name}"))


def now() -> dt.datetime:
    return dt.datetime.now(dt.timezone.utc).replace(tzinfo=None, microsecond=0)


def at(days: float = 0, hours: float = 0, minutes: float = 0) -> str:
    """A UTC datetime relative to now, as MySQL stores it."""
    return (now() + dt.timedelta(days=days, hours=hours, minutes=minutes)).strftime("%Y-%m-%d %H:%M:%S")


def iso(days: float = 0, hours: float = 0) -> str:
    """The same as `at`, as a client sends it."""
    return (now() + dt.timedelta(days=days, hours=hours)).strftime("%Y-%m-%dT%H:%M:%SZ")


def learners(db: str, area: str, seed: int, n: int) -> list[list[str]]:
    """`n` active learners (Student/Mulearner roles only, no company) with a verified College link: [id, muid, college]."""
    rows = sql(db, f"""SELECT u.id, u.muid, MIN(l.org_id) FROM user u
                       JOIN user_organization_link l ON l.user_id = u.id AND l.verified = 1
                       JOIN organization o ON o.id = l.org_id AND o.org_type = 'College'
                       WHERE {ACTIVE} AND {LEARNER_ONLY} AND u.muid <> 'system@mulearn'
                         AND EXISTS (SELECT 1 FROM wallet w WHERE w.user_id = u.id)
                         AND NOT EXISTS (SELECT 1 FROM company c WHERE c.company_user_id = u.id)
                       GROUP BY u.id, u.muid ORDER BY u.id LIMIT {n} OFFSET {BASE[area] + 20 * (seed - 1)}""")
    if len(rows) < n:
        raise SystemExit(f"wave4 {area}: only {len(rows)} learners for seed {seed}")
    return rows


def admin(db: str) -> list[str]:
    return sql(db, ADMIN)[0]


def both(args, query: str, *params: str) -> None:
    """The same write in both copies."""
    for db in (args.dj_db, args.rs_db):
        sql(db, query, *params)


def adder(reqs: list, prefix: str, base: str, fx: dict, seed: int, check: tuple = ()):
    """`add(name, method, path, who, body=None, **extra)`: `who` is a key of `fx` (a user [id, muid, ...]),
    a user row, or None for an anonymous call."""
    def add(name, method, path, who=None, body=None, **extra):
        user = fx[who] if isinstance(who, str) else who
        req = {"name": f"{prefix}{name}", "method": method, "path": base + path,
               "token": mint(user[0], user[1]) if user else None,
               "meta": {"seed": seed, "user": user[0] if user else None, "fx": fx}}
        if check:
            req["check"] = list(check)
        if body is not None:
            req["body"] = body
        req.update(extra)
        reqs.append(req)
        return req
    return add


def grant(args, seed: int, area: str, key: str, user_id: str, title: str) -> None:
    """A verified role link (fixed id) for a user the read phase never used, in both copies."""
    both(args, f"""INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at)
                   SELECT %s, %s, r.id, 1, %s, '{WHEN}' FROM role r WHERE r.title = %s""",
         fixed(seed, area, f"role-{key}"), user_id, user_id, title)


def drop_grants(args, seed: int, area: str, keys: tuple) -> None:
    ids = [fixed(seed, area, f"role-{k}") for k in keys]
    if ids:
        both(args, f"DELETE FROM user_role_link WHERE id IN ({', '.join(['%s'] * len(ids))})", *ids)


# The paths a write answers with ids or times each server makes for itself.
NEW = (r"\.response(.*\.)?(id|circle_id|link_id|created_at|updated_at|published_at|submitted_at|joined_at|"
       r"accepted_at|requested_at|invited_at|added_at|responded_at)",)
