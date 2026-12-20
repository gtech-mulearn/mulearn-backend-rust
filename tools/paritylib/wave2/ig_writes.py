"""Wave 2 interest-group writes: creating (`POST ig/`), requesting (`POST ig/request/`), editing (PUT
`ig/{pk}/`, PATCH `ig/get/{pk}/`) and deleting (`DELETE ig/{pk}/`).

Each seed gets three groups of its own with fixed ids, in both copies, all inactive so no list of active
groups ever shows them: `PW2W{seed} edit` (code `PW{seed}E`, led by the seed's lead, who holds its
`IGLead` role), `PW2W{seed} gone` (no uses) and `PW2W{seed} used` (the cluster user is a member). Their
member label, campus lead and lead roles are seeded as Django's create makes them.

Groups the requests create are named `PW2W{seed} made` and `PW2W{seed} asked`; their ids differ in the two
copies, so the row checks read names and codes, never ids. The writes Django makes and Rust refuses run
last on their group (W2-IGA-43, Q5 on `edit`, W2-IGA-44 on `used`), so no case compares a group the
copies already hold apart; the next seed's setup removes the `used` group Rust kept from both copies.
"""

from __future__ import annotations

import uuid

from ..core import placeholders, sql

IG = "/api/v1/dashboard/ig"
WHEN = "2026-12-01 00:00:00"
FIXED = {"edit": "E", "gone": "D", "used": "U"}
# What each server makes for itself in a request's answer (`InterestGroupSerializer`).
CARD_MASK = (r"\.response\.interestGroup\.(id|created_at|updated_at)",)


def wid(seed: int, name: str) -> str:
    return str(uuid.uuid5(uuid.NAMESPACE_URL, f"mulearn-parity-w2w/{seed}/{name}"))


def wname(seed: int, name: str) -> str:
    return f"PW2W{seed} {name}"


def wcode(seed: int, letter: str) -> str:
    return f"PW{seed}{letter}"


def roles_of(name: str, code: str) -> list[tuple[str, str, str]]:
    """The roles Django's `POST ig/` makes: (title, description, is_execom_role as SQL text)."""
    return [(name, f"{name} Interest Group Member", "0"),
            (f"{code} CampusIGLead", f"{name} Interest Group Campus Lead", "1"),
            (f"{code} IGLead", f"{name} Interest Group Lead", "0")]


def drop_refused(db: str, seed: int) -> None:
    """Earlier seeds' `used` groups, which Django deleted and Rust refused to (W2-IGA-44), go from both
    copies with their member link and roles, so a later seed's lists show the same groups."""
    groups = [wid(s, "used") for s in range(1, seed)]
    if not groups:
        return
    roles = [wid(s, f"used_role_{i}") for s in range(1, seed) for i in range(3)]
    sql(db, f"DELETE FROM user_ig_link WHERE ig_id IN ({placeholders(len(groups))})", *groups)
    sql(db, f"DELETE FROM interest_group WHERE id IN ({placeholders(len(groups))})", *groups)
    sql(db, f"DELETE FROM user_role_link WHERE role_id IN ({placeholders(len(roles))})", *roles)
    sql(db, f"DELETE FROM role WHERE id IN ({placeholders(len(roles))})", *roles)


def setup_ig_writes(args, fx: dict, seed: int) -> None:
    admin, lead, member = fx["admin"][0], fx["lead"][0], fx["cluster"][0]
    for db in (args.dj_db, args.rs_db):
        drop_refused(db, seed)
        for name, letter in FIXED.items():
            title, code = wname(seed, name), wcode(seed, letter)
            sql(db, """INSERT INTO interest_group (id, name, code, category, status, leads, about, updated_by,
                         updated_at, created_by, created_at)
                       VALUES (%s, %s, %s, 'maker', 'inactive', '[]', 'parity group', %s, %s, %s, %s)""",
                wid(seed, name), title, code, admin, WHEN, admin, WHEN)
            for i, (role, description, execom) in enumerate(roles_of(title, code)):
                sql(db, """INSERT INTO role (id, title, description, updated_by, updated_at, created_by, created_at,
                             is_execom_role) VALUES (%s, %s, %s, %s, %s, %s, %s, %s)""",
                    wid(seed, f"{name}_role_{i}"), role, description, admin, WHEN, admin, WHEN, execom)
        sql(db, """INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at, is_active)
                   VALUES (%s, %s, %s, 1, %s, %s, 1)""", wid(seed, "lead_link"), lead, wid(seed, "edit_role_2"),
            admin, WHEN)
        sql(db, """INSERT INTO user_ig_link (id, user_id, ig_id, created_by, created_at, assignment_type, is_active)
                   VALUES (%s, %s, %s, %s, %s, 'LEARNER', 1)""", wid(seed, "member"), member, wid(seed, "used"),
            admin, WHEN)


def ig_write_requests(add, s: int, fx: dict) -> None:
    """The write cases, through `groups.group_requests`' `add`."""
    checks = tuple(IGW_CHECKS)
    one = lambda name: f"{IG}/{wid(s, name)}/"  # noqa: E731
    patch = f"{IG}/get/{wid(s, 'edit')}/"
    made, asked = wname(s, "made"), wname(s, "asked")

    def w(name, method, path, who="admin", body=None, **kw):
        add(f"w:{name}", method, path, who=who, body=body, check=checks, **kw)

    # Creating (Admins and the IG Lead).
    w("create-learner", "POST", f"{IG}/", who="learner", body={"name": made, "code": wcode(s, "M")})
    w("create-empty", "POST", f"{IG}/", body={})
    w("create-unknown", "POST", f"{IG}/", body={"name": made, "code": wcode(s, "M"), "is_admin": True})
    w("create-bad-muid", "POST", f"{IG}/", body={"name": made, "code": wcode(s, "M"),
                                                 "leads": [{"muid": "parity-nobody@mulearn"}]})
    w("create", "POST", f"{IG}/", body={
        "name": made, "code": wcode(s, "M"), "category": "coder", "about": "  made by parity ",
        "leads": [{"muid": fx["lead"][1]}], "top_blogs": [{"title": "Blog", "url": "https://b.example"}],
        "office_hours": "Mondays"})
    w("create-taken", "POST", f"{IG}/", body={"name": made, "code": wcode(s, "M")})
    # Requesting (Admins and Company).
    w("request-learner", "POST", f"{IG}/request/", who="learner",
      body={"name": asked, "code": wcode(s, "Q"), "category": "maker"})
    w("request", "POST", f"{IG}/request/", who="requester",
      body={"name": asked, "code": wcode(s, "Q"), "category": "maker", "about": "asked by parity"}, mask=CARD_MASK)
    # Editing: an Admin renames, the group's own lead edits its content.
    w("put-learner", "PUT", one("edit"), who="learner", body={"about": "x"})
    w("put-missing", "PUT", one("nothing"), body={"about": "x"})
    w("put-unknown", "PUT", one("edit"), body={"bogus": 1})
    w("put", "PUT", one("edit"), body={"name": wname(s, "renamed"), "code": wcode(s, "N"),
                                       "about": "renamed by parity", "prerequisites": "none"})
    w("patch-learner", "PATCH", patch, who="learner", body={"about": "x"})
    w("patch-missing", "PATCH", f"{IG}/get/{wid(s, 'nothing')}/", body={"about": "x"})
    w("patch-lead", "PATCH", patch, who="lead", body={"about": "lead text", "resource": "https://r.example"})
    w("patch-admin", "PATCH", patch, body={"career_opportunities": ["a", "b"], "thinktank": []})
    w("patch-leads", "PATCH", patch, body={"leads": [{"muid": fx["lead"][1]}, {"muid": fx["learner"][1]}]})
    # Deleting (Admins only, an unused group).
    w("delete-learner", "DELETE", one("gone"), who="learner")
    w("delete-missing", "DELETE", one("nothing"))
    w("delete", "DELETE", one("gone"))
    w("get-one", "GET", one("gone"))
    # Last on their group: writes Django makes and Rust refuses.
    w("patch-lead-code", "PATCH", patch, who="lead", body={"code": wcode(s, "X")})
    w("patch-status", "PATCH", patch, body={"status": "rejected"})
    w("delete-used", "DELETE", one("used"))


IGW_CHECKS = {
    "igw_groups": """SELECT name, code, category, status, IFNULL(about, '-'), IFNULL(prerequisites, '-'),
                            IFNULL(career_opportunities, '-'), IFNULL(resource, '-'), IFNULL(top_blogs, '-'),
                            IFNULL(leads, '-'), IFNULL(thinktank, '-'), IFNULL(office_hours, '-'),
                            created_by, IFNULL(updated_by, '-')
                     FROM interest_group WHERE name LIKE %s OR code LIKE %s ORDER BY name""",
    "igw_roles": """SELECT title, IFNULL(description, '-'), is_execom_role FROM role
                    WHERE title LIKE %s OR title LIKE %s ORDER BY title COLLATE utf8mb4_bin""",
    "igw_leads": """SELECT r.title, l.user_id, l.verified, l.is_active FROM user_role_link l
                    JOIN role r ON r.id = l.role_id WHERE r.title LIKE %s ORDER BY 1, 2""",
    "igw_members": """SELECT g.name, l.user_id, CAST(l.assignment_type AS CHAR), l.is_active FROM user_ig_link l
                      JOIN interest_group g ON g.id = l.ig_id WHERE g.name LIKE %s ORDER BY 1, 2""",
    "igw_notes": """SELECT user_id, title, description, IFNULL(button, '-'), IFNULL(url, '-'), created_by
                    FROM notification WHERE title LIKE %s ORDER BY 1, 2""",
}


def igw_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    s = meta["seed"]
    names, codes = f"PW2W{s} %", f"PW{s}_"
    args = {"igw_groups": (names, codes), "igw_roles": (names, f"{codes} %"), "igw_leads": (f"{codes} IGLead",),
            "igw_members": (names,), "igw_notes": (f"IG % {names}",)}[check]
    return sql(db, IGW_CHECKS[check], *args)
