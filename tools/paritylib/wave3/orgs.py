"""Wave 3, the organisation routes (`orgs`): public lists, CSV, info, prefill, create, edit, delete,
departments and the organisation request queue.

`setup_orgs` adds, identically in both copies and with fixed ids (tag `W3O<seed>`): an affiliation, a free
College (`free`, deletable), a used Company (`used`, with a learner's membership), a College to map requests
onto (`target`), a free and a used department (the used one named by a request), and three requests of a
second learner: an undecided College one (`req_a`), an undecided Company one (`req_b`) and an approved one
(`req_done`). Every write names these rows; the seed's last request removes them (and whatever the seed
created) from both copies, so the next seed starts level and Django's cascading deletes stay inside the seed.
"""

from __future__ import annotations

import uuid

from ..core import mint, sql

O = "/api/v1/dashboard/organisation"
ACTIVE = "COALESCE(u.suspended_at, u.suspended_by) IS NULL"
LEARNER_ONLY = """NOT EXISTS (SELECT 1 FROM user_role_link rl JOIN role rr ON rr.id = rl.role_id
                  WHERE rl.user_id = u.id AND rr.title NOT IN ('Student', 'Mulearner'))"""
ADMIN = f"""SELECT u.id, u.muid FROM user u WHERE {ACTIVE} AND EXISTS (SELECT 1 FROM user_role_link rl
            JOIN role r ON r.id = rl.role_id WHERE rl.user_id = u.id AND r.title = 'Admins' AND rl.verified = 1
            AND rl.is_active = 1) ORDER BY u.id LIMIT 1"""
WHEN = "2026-12-04 09:00:00"
KEYS = ("aff", "free", "used", "target", "dept_free", "dept_used", "link", "req_a", "req_b", "req_done", "free_college",
        "target_college")


def tag(seed: int) -> str:
    return f"W3O{seed}"


def fixed(seed: int, name: str) -> str:
    return str(uuid.uuid5(uuid.NAMESPACE_URL, f"mulearn-parity-w3/{seed}/orgs/{name}"))


def org_fixtures(db: str, seed: int) -> dict:
    learners = sql(db, f"""SELECT u.id, u.muid FROM user u WHERE {ACTIVE} AND {LEARNER_ONLY}
                           AND u.muid <> 'system@mulearn' ORDER BY u.id LIMIT 2 OFFSET {seed * 2 + 60}""")
    district = sql(db, "SELECT id FROM district ORDER BY id LIMIT 1")[0][0]
    word = sql(db, "SELECT title FROM organization WHERE org_type = 'College' ORDER BY id LIMIT 1")[0][0].split()[0]
    return {"admin": sql(db, ADMIN)[0], "learner": learners[0], "requester": learners[1], "district": district,
            "word": word, "ids": {k: fixed(seed, k) for k in KEYS}}


def setup_orgs(args, fx: dict, seed: int) -> None:
    t, ids, admin = tag(seed), fx["ids"], fx["admin"][0]
    learner, requester, district = fx["learner"][0], fx["requester"][0], fx["district"]
    for db in (args.dj_db, args.rs_db):
        sql(db, f"""INSERT INTO org_affiliation (id, title, created_by, updated_by, created_at, updated_at)
                    VALUES (%s, %s, %s, %s, '{WHEN}', '{WHEN}')""", ids["aff"], f"{t} aff", admin, admin)
        for key, title, code, kind, aff in (("free", "free college", "F", "College", ids["aff"]),
                                           ("used", "used company", "U", "Company", None),
                                           ("target", "target college", "T", "College", ids["aff"])):
            sql(db, f"""INSERT INTO organization (id, title, code, org_type, affiliation_id, district_id, created_by,
                        updated_by, created_at, updated_at) VALUES (%s, %s, %s, %s, {'%s' if aff else 'NULL'}, %s, %s,
                        %s, '{WHEN}', '{WHEN}')""", *[v for v in (ids[key], f"{t} {title}", f"{t}{code}", kind, aff,
                                                                  district, admin, admin) if v is not None])
        for key, org in (("free_college", ids["free"]), ("target_college", ids["target"])):
            sql(db, f"""INSERT INTO college (id, level, org_id, created_by, updated_by, created_at, updated_at)
                        VALUES (%s, 0, %s, %s, %s, '{WHEN}', '{WHEN}')""", ids[key], org, admin, admin)
        for key in ("dept_free", "dept_used"):
            sql(db, f"""INSERT INTO department (id, title, created_by, updated_by, created_at, updated_at)
                        VALUES (%s, %s, %s, %s, '{WHEN}', '{WHEN}')""", ids[key], f"{t} {key}", admin, admin)
        sql(db, f"""INSERT INTO user_organization_link (id, user_id, org_id, verified, created_by, created_at)
                    VALUES (%s, %s, %s, 1, %s, '{WHEN}')""", ids["link"], learner, ids["used"], admin)
        for key, kind, verified, at in (("req_a", "College", "NULL", "2026-12-04 10:00:00"),
                                        ("req_b", "Company", "NULL", "2026-12-04 11:00:00"),
                                        ("req_done", "College", "1", "2026-12-04 12:00:00")):
            sql(db, f"""INSERT INTO unverified_organization (id, title, org_type, graduation_year, department_id, verified,
                        created_by, created_at) VALUES (%s, %s, %s, 2027, %s, {verified}, %s, '{at}')""",
                ids[key], f"{t} {key}", kind, ids["dept_used"], requester)


def org_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    t, ids, district = tag(seed), fx["ids"], fx["district"]

    def add(name, method, path, who="admin", body=None):
        user = fx.get(who) if who else None
        req = {"name": f"og:{name}", "method": method, "path": f"{O}/{path}",
               "token": mint(user[0], user[1]) if user else None,
               "meta": {"seed": seed, "user": user[0] if user else None, "fx": fx},
               "check": ["orgs", "departments", "requests", "members"]}
        if body is not None:
            req["body"] = body
        reqs.append(req)

    for q in ("", "?perPage=5", f"?search={fx['word']}", "?sortBy=title", "?sortBy=-karma", "?sortBy=code&perPage=7",
              f"?search={t}"):
        add(f"list{q}", "GET", f"institutes/College/{q}", None)
    add("list-lowercase", "GET", "institutes/college/", None)
    add("list-company", "GET", "institutes/Company/", None)
    add("list-district", "GET", f"institutes/College/{district}/", None)
    add("csv", "GET", "institutes/Company/csv/")
    add("csv-learner", "GET", "institutes/Company/csv/", "learner")
    add("csv-bogus", "GET", "institutes/Univ/csv/")
    add("info", "GET", f"institutes/info/{t}F/")
    add("info-folded", "GET", f"institutes/info/{t.lower()}f/")
    add("info-unknown", "GET", "institutes/info/W3NOPE/")
    add("prefill", "GET", f"institutes/prefill/{t}F/")
    add("prefill-unknown", "GET", "institutes/prefill/W3NOPE/")
    base = {"title": f"{t} new college", "code": f"{t}N", "org_type": "College", "affiliation": ids["aff"], "district": district}
    add("create", "POST", "institutes/create/", body=base)
    add("create-dup-code", "POST", "institutes/create/", body={**base, "title": f"{t} dup", "code": f"{t.lower()}n"})
    add("create-bad-type", "POST", "institutes/create/", body={**base, "code": f"{t}B", "org_type": "Univ"})
    add("create-no-aff", "POST", "institutes/create/", body={**base, "code": f"{t}A", "affiliation": None})
    add("create-company", "POST", "institutes/create/", body={**base, "title": f"{t} new company", "code": f"{t}C",
                                                              "org_type": "Company"})
    add("create-bad-district", "POST", "institutes/create/", body={**base, "code": f"{t}D", "district": "nope"})
    add("create-learner", "POST", "institutes/create/", "learner", {**base, "code": f"{t}L"})
    edit = {"title": f"{t} free college edited", "code": f"{t}F", "org_type": "College", "affiliation": ids["aff"],
            "district": district}
    add("edit", "PUT", f"institutes/edit/{t}F/", body=edit)
    add("edit-same", "PUT", f"institutes/edit/{t}F/", body=edit)
    add("edit-unknown", "PUT", "institutes/edit/W3NOPE/", body=edit)
    add("delete-used", "DELETE", f"institutes/delete/{t}U/")
    add("delete-unknown", "DELETE", "institutes/delete/W3NOPE/")
    add("delete-free", "DELETE", f"institutes/delete/{t}F/")
    for q in ("", f"?search={t}", "?sortBy=-title&perPage=3"):
        add(f"depts{q}", "GET", f"departments/{q}")
    add("depts-learner", "GET", "departments/", "learner")
    add("dept-create", "POST", "departments/create/", body={"title": f"{t} dept new"})
    add("dept-create-blank", "POST", "departments/create/", body={"title": ""})
    add("dept-edit", "PUT", f"departments/edit/{ids['dept_free']}/", body={"title": f"{t} dept edited"})
    add("dept-edit-unknown", "PUT", f"departments/edit/{fixed(seed, 'nope')}/", body={"title": "x"})
    add("dept-delete-used", "DELETE", f"departments/delete/{ids['dept_used']}/")
    add("dept-delete-free", "DELETE", f"departments/delete/{ids['dept_free']}/")
    for q in ("", "?org_type=college", f"?search={t}"):
        add(f"verify-list{q}", "GET", f"verify/list/{q}")
    add("verify-mismatch", "POST", f"verify/{ids['req_b']}/", body={"verified": True, "org_id": ids["target"]})
    add("verify-approve", "POST", f"verify/{ids['req_a']}/", body={"verified": True, "org_id": ids["target"]})
    add("verify-reject", "POST", f"verify/{ids['req_b']}/", body={"verified": False})
    add("verify-done", "POST", f"verify/{ids['req_done']}/", body={"verified": True, "org_id": ids["target"]})
    add("verify-unknown", "POST", f"verify/{fixed(seed, 'nope')}/", body={"verified": True, "org_id": ids["target"]})
    reqs[-1]["after"] = lambda args: forget_seed(args, fx, seed)
    return reqs


def forget_seed(args, fx: dict, seed: int) -> None:
    """The seed's organisations, departments, requests and links, gone from both copies."""
    t, ids = tag(seed), fx["ids"]
    orgs = f"SELECT id FROM organization WHERE code LIKE '{t}%'"
    for db in (args.dj_db, args.rs_db):
        sql(db, f"DELETE FROM unverified_organization WHERE title LIKE '{t} %'")
        sql(db, f"DELETE FROM user_organization_link WHERE org_id IN ({orgs})")
        sql(db, f"DELETE FROM college WHERE org_id IN ({orgs})")
        sql(db, f"DELETE FROM organization WHERE code LIKE '{t}%'")
        sql(db, f"DELETE FROM department WHERE title LIKE '{t} %'")
        sql(db, f"DELETE FROM org_affiliation WHERE title LIKE '{t} %'")
        sql(db, f"DELETE FROM user_role_link WHERE user_id = %s AND created_at > '{WHEN}' AND role_id = "
                "(SELECT id FROM role WHERE title = 'Student')", fx["requester"][0])


def org_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    fx, seed = meta["fx"], meta["seed"]
    t = tag(seed)
    if check == "orgs":
        return sql(db, f"""SELECT o.code, o.title, o.org_type, IFNULL(a.title, '-'), IFNULL(o.district_id, '-'),
                           (SELECT COUNT(*) FROM college c WHERE c.org_id = o.id)
                           FROM organization o LEFT JOIN org_affiliation a ON a.id = o.affiliation_id
                           WHERE o.code LIKE '{t}%' ORDER BY 1""")
    if check == "departments":
        return sql(db, f"SELECT title FROM department WHERE title LIKE '{t} %' ORDER BY 1")
    if check == "requests":
        return sql(db, f"""SELECT title, org_type, IFNULL(verified, '-'), IFNULL(org_id, '-'), IF(verified_by IS NULL, '-', 'by')
                           FROM unverified_organization WHERE title LIKE '{t} %' ORDER BY 1""")
    return sql(db, """SELECT o.code, l.verified, IFNULL(l.department_id, '-'), IFNULL(l.graduation_year, '-'),
                      (SELECT COUNT(*) FROM user_role_link rl JOIN role r ON r.id = rl.role_id
                       WHERE rl.user_id = l.user_id AND r.title = 'Student')
                      FROM user_organization_link l JOIN organization o ON o.id = l.org_id
                      WHERE l.user_id IN (%s, %s) ORDER BY 1, 2""", fx["learner"][0], fx["requester"][0])
