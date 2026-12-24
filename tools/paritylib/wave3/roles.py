"""Wave 3, role management (`roles`) and the affiliation routes (`orgs`).

`setup_roles` adds, identically in both copies and with fixed ids: four roles of the seed (`temp`
unheld, `held` held by two learners, one link verified and one pending, `rename`, and `sysig`, unheld, whose
title has an interest-group role's ending and so is a system role in Rust), two affiliations (`aff_temp`
unused, `aff_used` with one organisation of the seed). Every write names these rows, so a Django write the
port refuses (a system role renamed or deleted, a cascading delete) changes only the seed's own rows; the
one exception, a rename into a fixed title ("Campus lead"), is undone in Django's copy by its `after` hook,
and the seed's last request removes the seed's rows from both copies, so the next seed starts level.
"""

from __future__ import annotations

import uuid

from ..core import mint, sql

R, A = "/api/v1/dashboard/roles", "/api/v1/dashboard/affiliation"
ACTIVE = "COALESCE(u.suspended_at, u.suspended_by) IS NULL"
LEARNER_ONLY = """NOT EXISTS (SELECT 1 FROM user_role_link rl JOIN role rr ON rr.id = rl.role_id
                  WHERE rl.user_id = u.id AND rr.title NOT IN ('Student', 'Mulearner'))"""
ADMIN = f"""SELECT u.id, u.muid FROM user u WHERE {ACTIVE} AND EXISTS (SELECT 1 FROM user_role_link rl
            JOIN role r ON r.id = rl.role_id WHERE rl.user_id = u.id AND r.title = 'Admins' AND rl.verified = 1
            AND rl.is_active = 1) ORDER BY u.id LIMIT 1"""
WHEN = "2026-12-03 09:00:00"


def tag(seed: int) -> str:
    return f"W3P{seed}"


def fixed(seed: int, name: str) -> str:
    return str(uuid.uuid5(uuid.NAMESPACE_URL, f"mulearn-parity-w3/{seed}/roles/{name}"))


def role_fixtures(db: str, seed: int) -> dict:
    learners = sql(db, f"""SELECT u.id, u.muid, u.full_name FROM user u WHERE {ACTIVE} AND {LEARNER_ONLY}
                           AND u.muid <> 'system@mulearn' ORDER BY u.id LIMIT 2 OFFSET {seed + 40}""")
    system = {t: sql(db, "SELECT id FROM role WHERE title = %s", t)[0][0] for t in ("Admins", "Campus Lead", "Mentor")}
    district = sql(db, "SELECT id FROM district ORDER BY id LIMIT 1")[0][0]
    return {"admin": sql(db, ADMIN)[0], "learners": [l[:2] for l in learners], "first_name": learners[0][2].split()[0],
            "system": system, "district": district,
            "ids": {k: fixed(seed, k) for k in ("temp", "held", "rename", "sysig", "aff_temp", "aff_used", "org", "l1", "l2")}}


def sysig_title(seed: int) -> str:
    """A system role's title in Rust (the `IGLead` ending), unheld and the seed's own."""
    return f"{tag(seed)}X IGLead"


def setup_roles(args, fx: dict, seed: int) -> None:
    t, ids, admin = tag(seed), fx["ids"], fx["admin"][0]
    (l1, _), (l2, _) = fx["learners"]
    for db in (args.dj_db, args.rs_db):
        for key in ("temp", "held", "rename", "sysig"):
            title = sysig_title(seed) if key == "sysig" else f"{t} {key} role"
            sql(db, f"""INSERT INTO role (id, title, description, created_by, updated_by, created_at, updated_at)
                        VALUES (%s, %s, 'parity', %s, %s, '{WHEN}', '{WHEN}')""", ids[key], title, admin, admin)
        for key, uid, verified in (("l1", l1, "1"), ("l2", l2, "0")):
            sql(db, f"""INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at)
                        VALUES (%s, %s, %s, %s, %s, '{WHEN}')""", ids[key], uid, ids["held"], verified, admin)
        for key in ("aff_temp", "aff_used"):
            sql(db, f"""INSERT INTO org_affiliation (id, title, created_by, updated_by, created_at, updated_at)
                        VALUES (%s, %s, %s, %s, '{WHEN}', '{WHEN}')""", ids[key], f"{t} {key}", admin, admin)
        sql(db, f"""INSERT INTO organization (id, title, code, org_type, affiliation_id, district_id, created_by,
                    updated_by, created_at, updated_at) VALUES (%s, %s, %s, 'College', %s, %s, %s, %s, '{WHEN}', '{WHEN}')""",
            ids["org"], f"{t} parity college", f"{t}PC", ids["aff_used"], fx["district"], admin, admin)


def role_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    t, ids, sysr = tag(seed), fx["ids"], fx["system"]
    (l1, _), (l2, _) = fx["learners"]

    def add(name, method, path, who="admin", body=None, check=("roles", "links", "affiliations")):
        user = fx["learners"][0] if who == "learner" else (fx["admin"] if who == "admin" else None)
        req = {"name": f"ro:{name}", "method": method, "path": path, "token": mint(user[0], user[1]) if user else None,
               "meta": {"seed": seed, "user": user[0] if user else None, "fx": fx}, "check": list(check)}
        if body is not None:
            req["body"] = body
        reqs.append(req)

    for q in ("", f"?search={t}", "?sortBy=title&perPage=5", "?sortBy=-members&perPage=5", "?sortBy=members&perPage=3",
              "?sortBy=-created_at&perPage=3"):
        add(f"list{q}", "GET", f"{R}/{q}")
    add("list-learner", "GET", f"{R}/", "learner")
    add("list-anon", "GET", f"{R}/", None)
    add("csv", "GET", f"{R}/csv/")
    for q in ("", f"?search={fx['first_name']}", "?sortBy=-muid"):
        add(f"holders{q}", "GET", f"{R}/user-role/{ids['held']}/{q}")
        add(f"bulk-get{q}", "GET", f"{R}/bulk-assign/{ids['held']}/{q}")
    add("create", "POST", f"{R}/", body={"title": f"{t} new role", "description": "parity"})
    add("create-system-folded", "POST", f"{R}/", body={"title": "admins"})
    add("create-duplicate", "POST", f"{R}/", body={"title": f"{t} temp role"})
    add("create-no-title", "POST", f"{R}/", body={"description": "no title"})
    add("create-learner", "POST", f"{R}/", "learner", {"title": f"{t} by learner"})
    add("rename", "PATCH", f"{R}/{ids['rename']}/", body={"title": f"{t} renamed role"})
    add("rename-system", "PATCH", f"{R}/{ids['sysig']}/", body={"title": f"{t} sysig renamed"})
    add("rename-to-system", "PATCH", f"{R}/{ids['rename']}/", body={"title": "Campus lead"})
    reqs[-1]["after"] = lambda args: undo_rename(args, ids["rename"])
    add("patch-created-by", "PATCH", f"{R}/{ids['rename']}/", body={"created_by": fx["admin"][0]})
    add("patch-unknown", "PATCH", f"{R}/{fixed(seed, 'nope')}/", body={"title": "x"})
    add("bulk-remove", "PATCH", f"{R}/bulk-assign/{ids['held']}/", body={"users": [l2]})
    add("bulk-remove-admins", "PATCH", f"{R}/bulk-assign/{sysr['Admins']}/", body={"users": [l1]})
    add("bulk-remove-mentor", "PATCH", f"{R}/bulk-assign/{sysr['Mentor']}/", body={"users": [l1]})
    add("delete-system", "DELETE", f"{R}/{ids['sysig']}/")
    add("delete-unknown", "DELETE", f"{R}/{fixed(seed, 'nope')}/")
    add("delete-temp", "DELETE", f"{R}/{ids['temp']}/")
    add("delete-held", "DELETE", f"{R}/{ids['held']}/")
    for q in ("", f"?search={t}", "?sortBy=-title"):
        add(f"aff-list{q}", "GET", f"{A}/{q}")
    add("aff-list-learner", "GET", f"{A}/", "learner")
    add("aff-create", "POST", f"{A}/", body={"title": f"{t} aff new"})
    add("aff-create-blank", "POST", f"{A}/", body={"title": ""})
    add("aff-create-learner", "POST", f"{A}/", "learner", {"title": f"{t} aff learner"})
    add("aff-edit", "PUT", f"{A}/{ids['aff_temp']}/", body={"title": f"{t} aff edited"})
    add("aff-edit-unknown", "PUT", f"{A}/{fixed(seed, 'nope')}/", body={"title": "x"})
    add("aff-delete-used", "DELETE", f"{A}/{ids['aff_used']}/")
    add("aff-delete-temp", "DELETE", f"{A}/{ids['aff_temp']}/")
    reqs[-1]["after"] = lambda args: forget_seed(args, fx, seed)
    return reqs


def undo_rename(args, role_id: str) -> None:
    """Django renamed a role into a fixed title (the port refuses it): put Django's back to the Rust copy's
    title, so later Django lookups of that fixed title find one role."""
    title = sql(args.rs_db, "SELECT title FROM role WHERE id = %s", role_id)[0][0]
    sql(args.dj_db, "UPDATE role SET title = %s WHERE id = %s", title, role_id)


def forget_seed(args, fx: dict, seed: int) -> None:
    """The seed's roles, links, affiliations and organisation, gone from both copies (and Django's untitled
    role from W3-ROL-5), so the next seed's lists start level."""
    t, ids = tag(seed), fx["ids"]
    for db in (args.dj_db, args.rs_db):
        sql(db, "DELETE FROM organization WHERE id = %s", ids["org"])
        sql(db, f"DELETE FROM org_affiliation WHERE title LIKE '{t} %'")
        sql(db, f"""DELETE FROM user_role_link WHERE role_id IN (SELECT id FROM role WHERE title LIKE '{t} %'
                    OR title LIKE '{t}X %' OR id IN (%s, %s, %s, %s))""", ids["temp"], ids["held"], ids["rename"], ids["sysig"])
        sql(db, f"""DELETE FROM role WHERE title LIKE '{t} %' OR title LIKE '{t}X %' OR id IN (%s, %s, %s, %s)
                    OR (title = '' AND description = 'no title')""", ids["temp"], ids["held"], ids["rename"], ids["sysig"])


ROLE_ROWS = """SELECT title, IFNULL(description, '-'), is_execom_role, IF(id IN (%s, %s, %s, %s), id, 'new') FROM role
               WHERE title LIKE %s OR id IN (%s, %s, %s, %s) OR title = '' ORDER BY 1, 4"""
LINK_ROWS = """SELECT rl.user_id, rl.role_id, rl.verified FROM user_role_link rl
               WHERE rl.user_id IN (%s, %s) OR rl.role_id IN (%s, %s, %s) ORDER BY 1, 2, 3"""
AFF_ROWS = """SELECT a.title, IF(a.id IN (%s, %s), a.id, 'new'),
                     (SELECT COUNT(*) FROM organization o WHERE o.affiliation_id = a.id)
              FROM org_affiliation a WHERE a.title LIKE %s OR a.id IN (%s, %s) ORDER BY 1, 2"""


def role_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    fx, seed = meta["fx"], meta["seed"]
    ids, like = fx["ids"], tag(seed) + "%"
    (l1, _), (l2, _) = fx["learners"]
    if check == "roles":
        r = (ids["temp"], ids["held"], ids["rename"], ids["sysig"])
        return sql(db, ROLE_ROWS, *r, like, *r)
    if check == "links":
        return sql(db, LINK_ROWS, l1, l2, ids["temp"], ids["held"], ids["rename"])
    return sql(db, AFF_ROWS, ids["aff_temp"], ids["aff_used"], like, ids["aff_temp"], ids["aff_used"])
