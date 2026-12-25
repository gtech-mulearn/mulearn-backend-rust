"""Wave 4c, role grants (`rg:`, `/api/v1/dashboard/roles/`): `user-role/` POST and DELETE, `bulk-assign/<role>/`
POST and PUT, `bulk-assign-excel/` and `base-template/`, for Intern, Intern Lead, Mentor, Company and one plain role
(wave 3 covers the role list, rename, delete and the PATCH bulk removal). Fixtures, the read phase, the setup, the
rows a write checks and the cleanup; the write requests are in `role_grants_writes`.

The read phase is the Admin's template download and the PUT list of users without a role (pages 1 and 2, search,
sort), refused for anonymous callers and a plain learner. `setup_rg` adds, in both copies: the plain role
`W4C<seed> rg Plain` (held by `p3`), the shared Company role the parity copy lacks (`companies_core.ROLE`), an
active team T (`W4C<seed>GT`) and an inactive X, a College and a Company organisation, an intern of T (`i_old`), an
approved IG mentor (`m_old`) and a verified company owner (`c_old`). Writes check `rg`: every role link of the write
users, their intern memberships and history, mentor rows, IG and organisation links, companies, the seed's
organisations and notices. The last request removes it all (`mentors_apps.forget_people` plus the intern rows).
"""

from __future__ import annotations

import json

from ..core import sql
from .c_common import (WHEN, adder, admin, both, cast, day, drop_role, fixed, forget, insert, mark, nth, people,
                       quoted, role, shared_role)
from .companies_core import ROLE as COMPANY_ROLE
from .interns_setup import code_of, member, team
from .mentors_apps import forget_people, people_rows, snapshot

R = "/api/v1/dashboard/roles/"
NAMES = ("stranger", "p1", "p2", "p3", "i1", "i2", "i_old", "l1", "m_ig", "m_campus", "m_co", "m_bad", "m_old",
         "c_new", "c_old", "x1", "x2", "x3", "b1", "b2", "b3")
TITLES = ("Intern", "Intern Lead", "Mentor", "Admins")


def _roles(db: str) -> dict:
    return {t: i for i, t in sql(db, f"SELECT id, title FROM role WHERE title IN ({quoted(TITLES)})")}


def rg_read_fixtures(db: str, seed: int) -> dict:
    return {"learner": people(db, "rg", seed, 1)[0], "admin": admin(db), "roles": _roles(db),
            "nope": fixed(seed, "rg", "nope")}


def rg_read_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "rg:", R, fx, seed)
    intern, mentor = fx["roles"]["Intern"], fx["roles"]["Mentor"]
    add("anon base-template", "GET", "base-template/")
    add("anon bulk list", "PUT", f"bulk-assign/{intern}/", None, {})
    add("learner base-template", "GET", "base-template/", "learner")
    add("learner bulk list", "PUT", f"bulk-assign/{intern}/", "learner", {})
    add("admin base-template", "GET", "base-template/", "admin")
    size = nth((5, 7), seed)
    for q in ("", f"?perPage={size}&pageIndex=2", f"?search={nth(('an', 'ar'), seed)}", "?sortBy=muid",
              "?sortBy=-full_name"):
        add(f"admin bulk list{q}", "PUT", f"bulk-assign/{intern}/{q}", "admin", {})
    add("admin bulk list mentor", "PUT", f"bulk-assign/{mentor}/?perPage={size}", "admin", {})
    add("admin bulk list unknown role", "PUT", f"bulk-assign/{fx['nope']}/?perPage={size}", "admin", {})
    return reqs


def rg_write_fixtures(db: str, seed: int) -> dict:
    crowd = people(db, "rg", seed, len(NAMES) + 1)[1:]
    ids = [c[0] for c in crowd]
    f = lambda name: fixed(seed, "rg", name)  # noqa: E731
    ig = nth(sql(db, "SELECT id FROM interest_group WHERE code IN ('AI', 'CLOUD', 'WEB') ORDER BY code"), seed)[0]
    return {**cast(NAMES, crowd), "users": ids, "admin": admin(db), "roles": {**_roles(db), "Company": COMPANY_ROLE,
            "Plain": f("plain-role")}, "plain_title": f"{mark(seed)} rg Plain", "snap": snapshot(db, ids), "ig": ig,
            "team": {k: f(f"team-{k}") for k in ("t", "x")}, "code": {k: f"{code_of(seed, 'rg')}{k.upper()}"
                                                                     for k in ("t", "x")},
            "orgs": {k: f(f"org-{k}") for k in ("col", "co", "old")}, "company": f("company-old"), "nope": f("nope")}


def _org(args, seed: int, fx: dict, key: str, kind: str, by: str) -> None:
    oid = fx["orgs"][key]
    insert(args, "organization", {"id": oid, "title": f"{mark(seed)} rg {key}", "code": f"{mark(seed)}G{key.upper()}",
                                  "org_type": kind, "updated_by": by, "updated_at": WHEN, "created_by": by,
                                  "created_at": WHEN})
    if kind == "College":
        insert(args, "college", {"id": fixed(seed, "rg", f"college-{key}"), "level": 0, "org_id": oid,
                                 "updated_by": by, "updated_at": WHEN, "created_by": by, "created_at": WHEN})


def setup_rg(args, fx: dict, seed: int) -> None:
    m, by, f = mark(seed), fx["admin"][0], lambda name: fixed(seed, "rg", name)  # noqa: E731
    both(args, f"""INSERT INTO role (id, title, description, updated_by, updated_at, created_by, created_at)
                   VALUES (%s, %s, 'parity plain role', %s, '{WHEN}', %s, '{WHEN}')""",
         fx["roles"]["Plain"], fx["plain_title"], by, by)
    shared_role(args, COMPANY_ROLE, "Company", by)
    role(args, seed, "rg", "p3-plain", fx["p3"][0], fx["plain_title"])
    t = team(args, seed, "rg", "t", by)
    team(args, seed, "rg", "x", by, active=0)
    member(args, seed, "rg", "i_old", fx["i_old"][0], t["id"], by)
    _org(args, seed, fx, "col", "College", by)
    _org(args, seed, fx, "co", "Company", by)
    _org(args, seed, fx, "old", "Company", by)
    mo, ig = fx["m_old"][0], fx["ig"]
    insert(args, "user_mentor", {"id": f("um-old"), "user_id": mo, "about": f"{m} mentor", "expertise": "Rust",
                                 "hours": None, "mentor_tier": "IG_MENTOR", "status": "APPROVED", "is_active": 1,
                                 "created_by": by, "created_at": WHEN, "updated_by": by, "updated_at": WHEN})
    insert(args, "mentor_application", {"id": f("app-old"), "user_id": mo, "mentor_tier": "IG_MENTOR", "org_id": None,
                                        "status": "APPROVED", "reason": f"{m} wants to mentor",
                                        "preferred_ig_ids": json.dumps([ig]), "verified_by_id": by,
                                        "verified_at": WHEN, "created_by_id": mo, "updated_by_id": mo,
                                        "created_at": WHEN, "updated_at": WHEN})
    insert(args, "mentor_scope_grant", {"id": f("grant-old"), "scope_type": "IG_MENTOR", "scope_id": ig, "is_active": 1,
                                        "granted_by": by, "granted_at": WHEN, "application_id": f("app-old")})
    insert(args, "user_ig_link", {"id": f("uil-old"), "user_id": mo, "ig_id": ig, "created_by": by, "created_at": WHEN,
                                  "assignment_type": "MENTOR", "is_active": 1})
    role(args, seed, "rg", "m_old", mo, "Mentor")
    co = fx["c_old"][0]
    insert(args, "company", {"id": fx["company"], "company_user_id": co, "org_id": fx["orgs"]["old"],
                             "name": f"{m} rg old", "description": "A parity company that builds things.",
                             "slug": f"w4c{seed}-rg-old", "status": "verified",
                             "email": f"w4c{seed}-rg-old@company.parity.example",
                             "verification_document_url": "https://docs.parity.example/registration.pdf",
                             "verification_requested_at": WHEN, "verified_at": WHEN, "created_at": WHEN,
                             "updated_at": WHEN})
    insert(args, "user_organization_link", {"id": f("uol-old"), "user_id": co, "org_id": fx["orgs"]["old"],
                                            "verified": 1, "created_by": by, "created_at": WHEN})
    role(args, seed, "rg", "c_old", co, "Company")


MORE = """ UNION ALL SELECT 'uitl', l.user_id, CONCAT_WS('|', t.code, l.intern_status, l.is_current, l.join_date,
                  l.end_date, IFNULL(l.exit_reason, '-')) FROM user_intern_team_link l
           JOIN intern_teams t ON t.id = l.team_id WHERE l.user_id IN ({u})
           UNION ALL SELECT 'hist', h.user_id, CONCAT_WS('|', h.action, IFNULL(t.code, '-'), IFNULL(h.reason, '-'),
                  IFNULL(h.action_by, '-'), h.action_by_role) FROM intern_history h
           LEFT JOIN intern_teams t ON t.id = h.team_id WHERE h.user_id IN ({u})
           UNION ALL SELECT 'company', c.company_user_id, CONCAT_WS('|', c.name, c.slug, c.status,
                  IFNULL(LEFT(c.description, 60), '-'), IF(c.verified_at IS NULL, '-', 'verified'),
                  IFNULL(c.verified_by, '-'), IFNULL(o.title, '-')) FROM company c
           LEFT JOIN organization o ON o.id = c.org_id WHERE c.company_user_id IN ({u})
           UNION ALL SELECT 'org', o.title, CONCAT_WS('|', o.code, o.org_type) FROM organization o
           WHERE o.title LIKE '{m}%' OR o.id IN (SELECT org_id FROM user_organization_link WHERE user_id IN ({u}))"""


def rg_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    fx = meta["fx"]
    return people_rows(db, fx["users"], MORE.replace("{m}", f"{mark(meta['seed'])} rg"))


def forget_rg(args, fx: dict, seed: int) -> None:
    u, c = quoted(fx["users"]), code_of(seed, "rg")
    first = (f"DELETE FROM intern_history WHERE user_id IN ({u})",
             f"DELETE FROM user_intern_team_link WHERE user_id IN ({u})",
             f"DELETE FROM intern_teams WHERE code LIKE '{c}%'",
             f"DELETE FROM company_admin_link WHERE user_id IN ({u})",
             f"DELETE FROM company WHERE company_user_id IN ({u})")
    forget_people(args, fx["users"], fx["snap"], list(fx["orgs"].values()), [fx["company"]], first=first)
    forget(args, f"""DELETE FROM user_organization_link WHERE org_id IN
                     (SELECT id FROM organization WHERE title LIKE '{mark(seed)} rg%')""",
           f"DELETE FROM organization WHERE title LIKE '{mark(seed)} rg%' AND org_type = 'Company'",
           f"DELETE FROM role WHERE id = '{fx['roles']['Plain']}'", drop_role(COMPANY_ROLE))


def rg_dates() -> dict:
    return {"join_date": day(0), "end_date": day(90)}
