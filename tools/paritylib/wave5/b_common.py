"""Wave 5a lane B helpers shared by the `dm`, `el`, `tr`, `dd` and `sl` modules: the MARK, fixed ids, the user
pickers, role and capability grants, the audit rows each area compares, and the 405 requests.

Every row a lane B setup or request creates carries the seed's MARK: `W5B<seed>` at the start of titles, names,
reasons and message ids, `w5b<seed>-` at the start of short URLs. Setup ids are uuid5 values of the seed, the area
and a name (namespace `mulearn-parity-w5b`), so both copies hold the same ids.

Users who sign in come from `people`: active learners (Student/Mulearner roles only, ASCII muid), 20 per area and
seed, so no two areas or seeds pick the same people. The first of an area's people is its read-phase learner; the
setup grants roles only to the others, so no read warms Django's 60 s role cache for a user a setup grants a role
to. The seed has one Admin, who makes every staff call; it has no `Fellow` or `Tech Team` role, so `staff_roles`
adds both (shared ids, kept for the run: the parity copies are made afresh for each run).

A write only Django takes (one Rust refuses as intended) is undone in Django's copy by `keep_rust`, an `after` hook
that copies Rust's rows over Django's (wave 4's `mirror`), so later requests start from the same rows and only the
request itself is classed against that difference.
"""

from __future__ import annotations

import uuid

from ..core import sql
from ..wave4.b_common import both, chain, drop_cache, forget, insert  # noqa: F401  (re-exported)
from ..wave4.comics_even import mirror
from ..wave4.common import ACTIVE, LEARNER_ONLY, WHEN, adder, admin  # noqa: F401  (re-exported)

BASE = {"dm": 0, "el": 40, "tr": 80, "dd": 120, "sl": 160}
VERSION = ":1:dynamic_access:version"  # both servers key capability grants on it (wave2/team.py)
DASH = "/api/v1/dashboard/"


def mark(seed: int) -> str:
    return f"W5B{seed}"


def slug(seed: int) -> str:
    return f"w5b{seed}-"


def fixed(seed: int, area: str, name: str) -> str:
    return str(uuid.uuid5(uuid.NAMESPACE_URL, f"mulearn-parity-w5b/{seed}/{area}/{name}"))


def shared(name: str) -> str:
    """An id every seed shares (rows added once, with INSERT IGNORE)."""
    return str(uuid.uuid5(uuid.NAMESPACE_URL, f"mulearn-parity-w5b/shared/{name}"))


def quoted(ids) -> str:
    """Ids as an SQL list (uuids and muids the copy holds; none has a quote)."""
    return ", ".join("'" + i.replace("'", "''") + "'" for i in ids) or "''"


def people(db: str, area: str, seed: int, n: int) -> list[list[str]]:
    """`n` active learners with an ASCII muid: [id, muid, email, full_name]."""
    rows = sql(db, f"""SELECT u.id, u.muid, u.email, u.full_name FROM user u WHERE {ACTIVE} AND {LEARNER_ONLY}
                       AND u.muid <> 'system@mulearn' AND u.muid REGEXP '^[a-z0-9.@_-]+$'
                       ORDER BY u.id LIMIT {n} OFFSET {BASE[area] + 20 * (seed - 1)}""")
    if len(rows) < n:
        raise SystemExit(f"wave5 {area}: only {len(rows)} learners for seed {seed}")
    return rows


def staff_roles(args, by: str) -> None:
    """The `Fellow` and `Tech Team` roles the seed lacks, in both copies (shared ids, added once)."""
    for title in ("Fellow", "Tech Team"):
        both(args, f"""INSERT IGNORE INTO role (id, title, description, updated_by, updated_at, created_by, created_at,
                       is_execom_role) VALUES (%s, %s, 'Added by the wave 5 parity run.', %s, '{WHEN}', %s, '{WHEN}', 0)""",
             shared(f"role-{title}"), title, by, by)


def role_link(args, seed: int, area: str, key: str, user_id: str, title: str) -> str:
    """A verified, active role link with a fixed id (`<area>/role-<key>`)."""
    rid = fixed(seed, area, f"role-{key}")
    both(args, f"""INSERT INTO user_role_link (id, user_id, role_id, verified, is_active, created_by, created_at)
                   SELECT %s, %s, r.id, 1, 1, %s, '{WHEN}' FROM role r WHERE r.title = %s""",
         rid, user_id, user_id, title)
    return rid


def capability(args, seed: int, area: str, key: str, user_id: str, kind: str, by: str) -> str:
    """A `dynamic_user` grant with a fixed id; the shared version key makes both servers read the grants again."""
    gid = fixed(seed, area, f"cap-{key}")
    insert(args, "dynamic_user", {"id": gid, "type": kind, "user_id": user_id, "updated_by": by, "updated_at": WHEN,
                                  "created_by": by, "created_at": WHEN})
    drop_cache(VERSION)
    return gid


AUDIT = """SELECT 'audit', a.action_type, a.entity_name, a.entity_id, COALESCE(a.subject_user_id, '-'),
           COALESCE(CAST(a.old_data AS CHAR), '-'), COALESCE(CAST(a.new_data AS CHAR), '-')
           FROM system_action_log a WHERE a.actor_user_id IN ({actors}) AND a.action_type IN ({actions})"""


def audits(db: str, actors, actions) -> list[list[str]]:
    """The audit rows `actors` wrote with one of `actions` (Django writes none of these; a delta check shows the
    ones a request added)."""
    return sql(db, AUDIT.format(actors=quoted(actors), actions=quoted(actions)))


def broken(add, pairs, who) -> None:
    """One request per method/path pair Django routes but always fails on (Django 500, Rust 405), named
    `405 <METHOD> <path shape>`."""
    for method, path, shape in pairs:
        add(f"405 {method} {shape}", method, path, who, {})


def keep_rust(reqs: list[dict], name: str, table: str, where: str, cache: str | None = None) -> None:
    """After request `name`, Rust's rows of `table` matching `where` (over alias `t`) replace Django's; `cache`, a
    key both servers share, is dropped after."""
    req = next(r for r in reqs if r["name"].endswith(f":{name}"))

    def hook(args):
        mirror(args, "rs", [(table, where)])
        if cache:
            drop_cache(cache)
    req["after"] = chain(req.get("after"), hook)
