"""Wave 1 writes: locations, community partners and the college change.

`setup_writes` inserts the same rows, with the same ids, into both copies; every name carries the
seed's mark (`W1P{seed} `), so the checks read exactly the rows one seed's writes touch.
"""

from __future__ import annotations

import uuid

from ..core import mint, sql

A = "/api/v1/dashboard"
WHEN = "2026-12-01 00:00:00"
STUDENTS_ONLY = """NOT EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id
                   WHERE rl.user_id = u.id AND r.title <> 'Student')"""


def mark(seed: int) -> str:
    return f"W1P{seed} "


def fixed(seed: int, name: str) -> str:
    return str(uuid.uuid5(uuid.NAMESPACE_URL, f"mulearn-parity-w1/{seed}/{name}"))


def write_fixtures(db: str, seed: int) -> dict:
    """Actors and targets of the writes; each seed takes its own change-college user."""
    codes = dict(sql(db, "SELECT code, id FROM interest_group WHERE code IN ('AI', 'WEB', 'CLOUD', 'HW')"))
    lead = sql(db, """SELECT u.id, u.muid FROM user u JOIN user_role_link l ON l.user_id = u.id
                       JOIN role r ON r.id = l.role_id
                       WHERE r.title = 'WEB IGLead' AND l.verified = 1 AND l.is_active = 1
                         AND NOT EXISTS (SELECT 1 FROM user_role_link x JOIN role y ON y.id = x.role_id
                                         WHERE x.user_id = u.id AND y.title IN ('Admins', 'Associate', 'IG Lead'))
                       ORDER BY u.id LIMIT 1""")
    mover = sql(db, f"""SELECT u.id, u.muid, l.org_id FROM user u JOIN user_organization_link l ON l.user_id = u.id
                        JOIN organization o ON o.id = l.org_id AND o.org_type = 'College'
                        WHERE l.verified = 1 AND u.suspended_at IS NULL AND {STUDENTS_ONLY}
                          AND (SELECT COUNT(*) FROM user_organization_link c JOIN organization co ON co.id = c.org_id
                               WHERE c.user_id = u.id AND co.org_type = 'College') = 1
                        ORDER BY u.id LIMIT 1 OFFSET {7 * seed}""")[0]
    target = sql(db, "SELECT id FROM organization WHERE org_type = 'College' AND id <> %s ORDER BY id LIMIT 1",
                 mover[2])[0][0]
    return {"codes": codes, "lead": lead[0], "mover": mover, "college": target,
            "department": sql(db, "SELECT id FROM department ORDER BY id LIMIT 1")[0][0]}


def setup_writes(args, fx: dict, seed: int) -> None:
    w, m, admin = fx["writes"], mark(seed), fx["admin"][0]
    rows = {
        "country": [("base", f"{m}Base Country", None)],
        "state": [("state", f"{m}Base State", "base"), ("rename", f"{m}Rename State", "base")],
        "zone": [("zone", f"{m}Base Zone", "state"), ("owner", f"{m}Owner Zone", "state")],
        "district": [("spare", f"{m}Spare District", "zone"), ("used", f"{m}Used District", "zone")],
    }
    parent = {"state": "country_id", "zone": "state_id", "district": "zone_id"}
    partners = [("web", f"{m}Web Partner", ["WEB"]), ("ai", f"{m}AI Partner", ["AI"]),
                ("edit", f"{m}Edit Partner", ["AI", "WEB"]), ("dup", f"{m}Dup Partner", ["CLOUD"]),
                ("gone", f"{m}Delete Partner", ["HW"]), ("shared", f"{m}Shared Partner", ["AI", "WEB"])]
    for db in (args.dj_db, args.rs_db):
        for table, items in rows.items():
            for key, name, up in items:
                cols, vals = ["id", "name"], [fixed(seed, key), name]
                if up:
                    cols.append(parent[table])
                    vals.append(fixed(seed, up))
                sql(db, f"INSERT INTO {table} ({', '.join(cols)}, created_by, updated_by, created_at, updated_at) "
                        f"VALUES ({', '.join(['%s'] * len(vals))}, %s, %s, %s, %s)", *vals, admin, admin, WHEN, WHEN)
        sql(db, "INSERT INTO organization (id, title, code, org_type, district_id, created_by, updated_by, created_at, "
                "updated_at) VALUES (%s, %s, %s, 'Community', %s, %s, %s, %s, %s)", fixed(seed, "org"),
            f"{m}Used Org", f"W1P{seed}ORG", fixed(seed, "used"), admin, admin, WHEN, WHEN)
        for key, name, igs in partners:
            sql(db, "INSERT INTO community_partner (id, name, website, created_by, updated_by, created_at, updated_at) "
                    "VALUES (%s, %s, %s, %s, %s, %s, %s)", fixed(seed, key), name, "ftp://legacy.example.test",
                admin, admin, WHEN, WHEN)
            for code in igs:
                sql(db, "INSERT INTO ig_community_partner_link (id, community_partner_id, ig_id, created_by, created_at) "
                        "VALUES (%s, %s, %s, %s, %s)", fixed(seed, f"{key}-{code}"), fixed(seed, key),
                    w["codes"][code], admin, WHEN)


def write_requests(fx: dict, seed: int) -> list[dict]:
    w, m, s = fx["writes"], mark(seed), seed
    admin, lead, mover = mint(*fx["admin"]), mint(*w["lead"]), mint(*w["mover"][:2])
    ig = w["codes"]
    reqs: list[dict] = []

    def add(name, method, path, body, token=admin, check=(), meta=None, **kw):
        sent = {} if body is None else {"body": body}
        reqs.append({"name": name, "method": method, "path": A + path, "token": token, **sent,
                     "meta": {"seed": s, **(meta or {})}, "check": check, **kw})

    L = "/location"
    loc = ("locations", "orgs")
    add("loc:create-country", "POST", f"{L}/countries/", {"label": f"{m}New Country"}, check=loc)
    add("loc:create-state", "POST", f"{L}/states/", {"label": f"{m}New State", "country": fixed(s, "base")}, check=loc)
    add("loc:create-zone", "POST", f"{L}/zones/", {"label": f"{m}New Zone", "state": fixed(s, "state")}, check=loc)
    add("loc:create-district", "POST", f"{L}/districts/", {"label": f"{m}New District", "zone": fixed(s, "zone")},
        check=loc)
    add("loc:form", "POST", f"{L}/countries/", {"label": f"{m}Form Country"}, form=True, check=loc)
    add("loc:not-object", "POST", f"{L}/countries/", [f"{m}List Country"], check=loc)
    add("loc:long-name", "POST", f"{L}/countries/", {"label": m + "x" * 80}, check=loc)
    add("loc:same-name", "POST", f"{L}/countries/", {"label": f"{m}BASE COUNTRY"}, check=loc)
    add("loc:missing-parent", "POST", f"{L}/states/", {"label": f"{m}Orphan State"}, check=loc)
    add("loc:rename", "PATCH", f"{L}/states/{fixed(s, 'rename')}/", {"label": f"{m}Renamed State"}, check=loc)
    add("loc:created-by", "PATCH", f"{L}/zones/{fixed(s, 'owner')}/",
        {"label": f"{m}Owned Zone", "created_by": w["mover"][0]}, check=loc)
    add("loc:rename-unknown", "PATCH", f"{L}/states/{fixed(s, 'nope')}/", {"label": f"{m}Ghost"}, check=loc)
    add("loc:delete-spare", "DELETE", f"{L}/districts/{fixed(s, 'spare')}/", None, check=loc)
    add("loc:delete-used", "DELETE", f"{L}/districts/{fixed(s, 'used')}/", None, check=loc)
    add("loc:delete-unknown", "DELETE", f"{L}/districts/{fixed(s, 'nope')}/", None, check=loc)
    add("loc:not-admin", "POST", f"{L}/countries/", {"label": f"{m}Lead Country"}, token=lead, check=loc)

    P = "/community-partner/"
    new = (r"\.response\.(id|created_at|updated_at)",)
    add("cp:create", "POST", P, {"name": f"{m}New Partner", "website": "https://new.example.test",
                                 "interest_groups": [ig["AI"], ig["WEB"]]}, check=("partners",), mask=new)
    add("cp:create-repeat", "POST", P, {"name": f"{m}Repeat Partner", "interest_groups": [ig["AI"], ig["AI"]]},
        check=("partners",), mask=new)
    add("cp:create-ftp", "POST", P, {"name": f"{m}Ftp Partner", "website": "ftp://files.example.test"},
        check=("partners",), mask=new)
    add("cp:create-unknown-ig", "POST", P, {"name": f"{m}Unknown Partner", "interest_groups": ["nope"]},
        check=("partners",), mask=new)
    add("cp:create-form", "POST", P, {"name": f"{m}Form Partner"}, form=True, check=("partners",), mask=new)
    edited = (r"\.response\.updated_at",)
    add("cp:edit", "PATCH", f"{P}{fixed(s, 'edit')}/", {"name": f"{m}Edited Partner", "interest_groups": [ig["HW"]]},
        check=("partners",), mask=edited)
    add("cp:edit-repeat", "PATCH", f"{P}{fixed(s, 'dup')}/", {"interest_groups": [ig["WEB"], ig["WEB"]]},
        check=("partners",), mask=edited)
    add("cp:edit-keep-legacy", "PATCH", f"{P}{fixed(s, 'edit')}/",
        {"name": f"{m}Edited Partner", "website": "ftp://legacy.example.test"}, check=("partners",), mask=edited)
    add("cp:lead-own", "PATCH", f"{P}{fixed(s, 'web')}/", {"description": f"{m}lead edit"}, token=lead,
        check=("partners",), mask=edited)
    add("cp:lead-other", "PATCH", f"{P}{fixed(s, 'ai')}/", {"description": f"{m}lead edit"}, token=lead,
        check=("partners",), mask=edited)
    add("cp:lead-unlink", "DELETE", f"{P}{fixed(s, 'shared')}/", None, token=lead, check=("partners",))
    add("cp:delete", "DELETE", f"{P}{fixed(s, 'gone')}/", None, check=("partners",))
    add("cp:delete-unknown", "DELETE", f"{P}{fixed(s, 'nope')}/", None, check=("partners",))

    C = "/college/change-college/"
    add("college:move", "PATCH", C, {"org_id": w["college"], "department_id": w["department"]}, token=mover,
        check=("college",), meta={"user": w["mover"][0]})
    add("college:bad", "PATCH", C, {"org_id": "nope"}, token=mover, check=("college",), meta={"user": w["mover"][0]})
    return reqs


CHECKS = {
    "locations": """SELECT 'country', name, '', created_by, updated_by FROM country WHERE name LIKE %s
                    UNION ALL SELECT 'state', s.name, c.name, s.created_by, s.updated_by FROM state s
                      JOIN country c ON c.id = s.country_id WHERE s.name LIKE %s
                    UNION ALL SELECT 'zone', z.name, s.name, z.created_by, z.updated_by FROM zone z
                      JOIN state s ON s.id = z.state_id WHERE z.name LIKE %s
                    UNION ALL SELECT 'district', d.name, z.name, d.created_by, d.updated_by FROM district d
                      JOIN zone z ON z.id = d.zone_id WHERE d.name LIKE %s
                    ORDER BY 1, 2""",
    "orgs": "SELECT title, IFNULL(district_id, '<null>') FROM organization WHERE title LIKE %s ORDER BY title",
    "partners": """SELECT p.name, IFNULL(p.website, '<null>'), IFNULL(p.description, '<null>'),
                          IFNULL((SELECT GROUP_CONCAT(ig.code ORDER BY ig.code) FROM ig_community_partner_link l
                                  JOIN interest_group ig ON ig.id = l.ig_id WHERE l.community_partner_id = p.id), '')
                   FROM community_partner p WHERE p.name LIKE %s ORDER BY p.name""",
}


def rows_for(db: str, check: str, req: dict) -> list[list[str]]:
    if check == "college":
        return sql(db, """SELECT l.org_id, l.verified, IFNULL(l.department_id, '<null>') FROM user_organization_link l
                          JOIN organization o ON o.id = l.org_id AND o.org_type = 'College'
                          WHERE l.user_id = %s ORDER BY l.org_id""", req["meta"]["user"])
    query = CHECKS[check]
    return sql(db, query, *[mark(req["meta"]["seed"]) + "%"] * query.count("%s"))


def hook_view(db: str, messages: list[str], req: dict) -> list[str]:
    return sorted(messages)
