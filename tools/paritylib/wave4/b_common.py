"""Wave 4b helpers shared by the `og`, `co`, `cx`, `cl`, `mn` and `mx` modules: the MARK, fixed ids, user pickers,
row builders (organisations, companies, co-admins, mentors, role links), the partner key header and the Django cache.

Every row a 4b setup or request creates carries the seed's MARK: `W4B<seed>` at the start of titles, names and
organisation codes, `w4b<seed>-` in slugs. Setup ids are uuid5 values of the seed, the area and a name (namespace
`mulearn-parity-w4b`), so both copies hold the same ids. Learners come from offsets above every 4a area (600 on),
20 per seed, so no two areas or seeds pick the same people; seeds 1 and 2 pick different seed rows with `nth`.
"""

from __future__ import annotations

import subprocess
import urllib.request
import uuid

from ..core import PROTECTION_KEY, sql
from ..wave2.achievements import multipart, workbook  # noqa: F401  (re-exported for the 4b modules)
from .common import ACTIVE, LEARNER_ONLY, NEW, WHEN, adder, admin, at, both, iso  # noqa: F401  (re-exported)

BASE = {"og": 600, "co": 700, "cx": 800, "cl": 900, "mn": 1000, "mx": 1100}
KEY = PROTECTION_KEY  # the partner key both servers are given in parity runs (scripts/parity_run.sh)


def mark(seed: int) -> str:
    return f"W4B{seed}"


def slug(seed: int) -> str:
    return f"w4b{seed}-"


def fixed(seed: int, area: str, name: str) -> str:
    return str(uuid.uuid5(uuid.NAMESPACE_URL, f"mulearn-parity-w4b/{seed}/{area}/{name}"))


def nth(rows: list, seed: int, offset: int = 0):
    """The seed's pick of `rows` (deterministic; seeds 1 and 2 differ when there are two rows or more)."""
    if not rows:
        raise SystemExit("wave4b: the parity seed has no row for a fixture")
    return rows[(seed - 1 + offset) % len(rows)]


def people(db: str, area: str, seed: int, n: int) -> list[list[str]]:
    """`n` active learners (Student/Mulearner only, no company, no mentor profile) with a verified College link:
    [id, muid, college]."""
    rows = sql(db, f"""SELECT u.id, u.muid, MIN(l.org_id) FROM user u
                       JOIN user_organization_link l ON l.user_id = u.id AND l.verified = 1
                       JOIN organization o ON o.id = l.org_id AND o.org_type = 'College'
                       WHERE {ACTIVE} AND {LEARNER_ONLY} AND u.muid <> 'system@mulearn'
                         AND EXISTS (SELECT 1 FROM wallet w WHERE w.user_id = u.id)
                         AND NOT EXISTS (SELECT 1 FROM company c WHERE c.company_user_id = u.id)
                         AND NOT EXISTS (SELECT 1 FROM user_mentor m WHERE m.user_id = u.id)
                       GROUP BY u.id, u.muid ORDER BY u.id LIMIT {n} OFFSET {BASE[area] + 20 * (seed - 1)}""")
    if len(rows) < n:
        raise SystemExit(f"wave4b {area}: only {len(rows)} learners for seed {seed}")
    return rows


def insert(args, table: str, cols: dict) -> None:
    """One row in both copies; None is NULL."""
    names = ", ".join(f"`{k}`" for k in cols)
    marks = ", ".join("NULL" if v is None else "%s" for v in cols.values())
    both(args, f"INSERT INTO {table} ({names}) VALUES ({marks})", *[str(v) for v in cols.values() if v is not None])


def forget(args, *statements: str) -> None:
    """Statements (no parameters) run in both copies, in order."""
    for db in (args.dj_db, args.rs_db):
        for s in statements:
            sql(db, s)


def role(args, seed: int, area: str, key: str, user_id: str, title: str, verified: int = 1, active: int = 1) -> str:
    """A role link with a fixed id (`<area>/role-<key>`)."""
    rid = fixed(seed, area, f"role-{key}")
    both(args, f"""INSERT INTO user_role_link (id, user_id, role_id, verified, is_active, created_by, created_at)
                   SELECT %s, %s, r.id, {verified}, {active}, %s, '{WHEN}' FROM role r WHERE r.title = %s""",
         rid, user_id, user_id, title)
    return rid


def org(args, seed: int, area: str, key: str, kind: str, by: str, district: str | None = None,
        affiliation: str | None = None) -> dict:
    """An organisation `W4B<seed> <area> <key>` with code `W4B<seed><code>` (`key` upper-cased, at most 12)."""
    oid = fixed(seed, area, f"org-{key}")
    code = f"{mark(seed)}{key.upper()}"[:12]
    insert(args, "organization", {"id": oid, "title": f"{mark(seed)} {area} {key}", "code": code, "org_type": kind,
                                  "affiliation_id": affiliation, "district_id": district, "updated_by": by,
                                  "updated_at": WHEN, "created_by": by, "created_at": WHEN})
    if kind == "College":
        insert(args, "college", {"id": fixed(seed, area, f"college-{key}"), "level": 0, "org_id": oid, "updated_by": by,
                                 "updated_at": WHEN, "created_by": by, "created_at": WHEN})
    return {"id": oid, "code": code}


def member(args, seed: int, area: str, key: str, user_id: str, org_id: str, verified: int = 1,
           department: str | None = None) -> str:
    lid = fixed(seed, area, f"uol-{key}")
    insert(args, "user_organization_link", {"id": lid, "user_id": user_id, "org_id": org_id, "verified": verified,
                                            "department_id": department, "created_by": user_id, "created_at": WHEN})
    return lid


def company(args, seed: int, area: str, key: str, owner: str, org_id: str | None, status: str = "verified",
            **extra) -> dict:
    """A company `W4B<seed> <area> <key>` (slug `w4b<seed>-<area>-<key>`) owned by `owner`."""
    cid = fixed(seed, area, f"company-{key}")
    cols = {"id": cid, "company_user_id": owner, "org_id": org_id, "name": f"{mark(seed)} {area} {key}",
            "description": "A parity company that builds things.", "slug": f"{slug(seed)}{area}-{key}",
            "status": status, "email": f"{slug(seed)}{area}-{key}@company.parity.example",
            "verification_document_url": "https://docs.parity.example/registration.pdf",
            "verification_requested_at": WHEN, "verified_at": WHEN if status == "verified" else None,
            "created_at": WHEN, "updated_at": WHEN, **extra}
    insert(args, "company", cols)
    return {"id": cid, "slug": cols["slug"], "org": org_id}


def co_admin(args, seed: int, area: str, key: str, company_id: str, user_id: str, by: str,
             status: str = "Accepted") -> str:
    lid = fixed(seed, area, f"cal-{key}")
    insert(args, "company_admin_link", {"id": lid, "company_id": company_id, "user_id": user_id, "role": "co_admin",
                                        "status": status, "invited_by_id": by, "invited_at": WHEN,
                                        "responded_at": WHEN if status != "Pending" else None, "created_by": by,
                                        "updated_by": by, "created_at": WHEN, "updated_at": WHEN})
    return lid


def mentor(args, seed: int, area: str, key: str, user_id: str, tier: str, by: str, status: str = "APPROVED",
           scope: str | None = None, active: int = 1, igs: list[str] | None = None, profile: bool = True,
           grant: bool | None = None, created: str = WHEN) -> dict:
    """A mentor: the `user_mentor` profile (unless `profile` is False), one application, its grant (approved ones,
    or `grant`), the user's Mentor role link for an approval, and MENTOR IG links for `igs`."""
    ids = {k: fixed(seed, area, f"{k}-{key}") for k in ("um", "app", "grant")}
    if profile:
        insert(args, "user_mentor", {"id": ids["um"], "user_id": user_id, "about": f"{mark(seed)} mentor {key}",
                                     "expertise": "Rust, SQL", "hours": None, "mentor_tier": tier, "status": status,
                                     "is_active": active, "created_by": by, "created_at": created, "updated_by": by,
                                     "updated_at": created})
    insert(args, "mentor_application", {"id": ids["app"], "user_id": user_id, "mentor_tier": tier, "org_id": scope
                                        if tier in ("COMPANY_MENTOR", "CAMPUS_MENTOR") else None, "status": status,
                                        "reason": f"{mark(seed)} wants to mentor", "preferred_ig_ids":
                                        "[" + ", ".join(f'"{i}"' for i in igs or []) + "]",
                                        "verified_by_id": by if status == "APPROVED" else None,
                                        "verified_at": created if status == "APPROVED" else None,
                                        "created_by_id": user_id, "updated_by_id": user_id, "created_at": created,
                                        "updated_at": created})
    if grant if grant is not None else status == "APPROVED":
        scopes = [(tier, scope)] if tier != "IG_MENTOR" else [("IG_MENTOR", ig) for ig in igs or []]
        for n, (kind, sid) in enumerate(scopes):
            insert(args, "mentor_scope_grant", {"id": fixed(seed, area, f"grant-{key}-{n}"), "scope_type": kind,
                                                "scope_id": sid, "is_active": 1, "granted_by": by,
                                                "granted_at": created, "application_id": ids["app"]})
    if status == "APPROVED":
        role(args, seed, area, f"mentor-{key}", user_id, "Mentor")
    for n, ig in enumerate(igs or []):
        insert(args, "user_ig_link", {"id": fixed(seed, area, f"uil-{key}-{n}"), "user_id": user_id, "ig_id": ig,
                                      "created_by": by, "created_at": created, "assignment_type": "MENTOR",
                                      "is_active": 1})
    return ids


class _Header(urllib.request.BaseHandler):
    handler_order = 400

    def __init__(self, headers: dict) -> None:
        self.extra = headers

    def http_request(self, req):
        for k, v in self.extra.items():
            req.add_unredirected_header(k, v)
        return req

    https_request = http_request


def keyed(value: str) -> dict:
    """`before`/`after` that send the partner header `protectionKey: <value>` (the name Django's
    `request.headers.get("protectionKey")` reads) with the request to both servers. `core.call` sends no custom
    header, so `before` installs an opener that adds it, and `after` puts the default opener back."""
    def before() -> None:
        urllib.request.install_opener(urllib.request.build_opener(_Header({"protectionKey": value})))

    def after(_args) -> None:
        urllib.request.install_opener(None)
    return {"before": before, "after": after}


def drop_cache(*keys: str) -> None:
    """Both servers share Django's cache (Redis db 1): drop keys so each server decides for itself."""
    if keys:
        subprocess.run(["podman", "exec", "mulearn-bench-redis", "redis-cli", "-n", "1", "DEL", *keys],
                       check=True, capture_output=True)


def chain(*hooks):
    """One `after` hook that runs several in order (e.g. a header reset and a seed's cleanup)."""
    def run(args) -> None:
        for h in hooks:
            if h:
                h(args)
    return run


def broken(add, pairs, who, prefix_path: str = "") -> None:
    """One request per method/path pair Django routes but always fails on (Django 500 or 400, Rust 405), named
    `405 <METHOD> <path shape>` as the 4a modules name them."""
    for method, path, shape in pairs:
        add(f"405 {method} {shape}", method, prefix_path + path, who, {})
