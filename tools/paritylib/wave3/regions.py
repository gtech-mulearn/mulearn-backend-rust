"""Wave 3, zonal and district dashboards (`campus::region`): seven pages each, read by leads the setup
creates in both copies.

The parity copy holds no Zonal or District Campus Lead, so `setup_regions` adds the two roles (fixed
ids) and grants them, identically in both copies, to:
- `lead`: a verified member of a college, whose only College link it is;
- `decoy`: a verified member of the same college who also has a newer, unverified link to a college
  of another zone and district (W3-ZD-12: Django takes the newest link, Rust the newest verified);
- `nolink`: a user with no College link (400 on both);
and keeps `plain`, an active user with neither role (403 on both).
"""

from __future__ import annotations

import uuid

from ..core import mint, sql

Z, D = "/api/v1/dashboard/zonal", "/api/v1/dashboard/district"
ACTIVE = "u.suspended_at IS NULL AND u.suspended_by IS NULL"
ROLES = {"zl": "Zonal Campus Lead", "dl": "District Campus Lead"}
# Users holding only these roles count as plain learners for the fixtures.
LEARNER_ONLY = """NOT EXISTS (SELECT 1 FROM user_role_link rl JOIN role rr ON rr.id = rl.role_id
                              WHERE rl.user_id = u.id AND rr.title NOT IN ('Student', 'Mulearner'))"""
WHEN = "2026-12-01 09:00:00"


def fixed(seed: int, name: str) -> str:
    return str(uuid.uuid5(uuid.NAMESPACE_URL, f"mulearn-parity-w3/{seed}/{name}"))


def role_id(title: str) -> str:
    return str(uuid.uuid5(uuid.NAMESPACE_URL, f"mulearn-parity-w3/role/{title}"))


def one_college_members(db: str) -> str:
    """Active users whose only College link is verified, with that college and its zone."""
    return f"""SELECT u.id, u.muid, l.org_id, d.id, d.zone_id FROM `user` u
               JOIN user_organization_link l ON l.user_id = u.id AND l.verified = 1
               JOIN organization o ON o.id = l.org_id AND o.org_type = 'College'
               JOIN district d ON d.id = o.district_id
               WHERE {ACTIVE}
                 AND (SELECT COUNT(*) FROM user_organization_link x JOIN organization xo ON xo.id = x.org_id
                      WHERE x.user_id = u.id AND xo.org_type = 'College') = 1
                 AND {LEARNER_ONLY}"""


def region_fixtures(db: str, seed: int) -> dict:
    # The college with the most such members, a different one per seed.
    college = sql(db, f"""SELECT m.org_id FROM ({one_college_members(db)}) m (uid, muid, org_id, did, zid)
                          GROUP BY m.org_id ORDER BY COUNT(*) DESC, m.org_id LIMIT 1 OFFSET {seed - 1}""")[0][0]
    members = sql(db, f"""SELECT * FROM ({one_college_members(db)}) m (uid, muid, org_id, did, zid)
                          WHERE m.org_id = %s ORDER BY m.uid LIMIT 2""", college)
    lead, decoy = members[0], members[1]
    # A college of another zone for the decoy's newer, unverified link.
    other = sql(db, """SELECT o.id FROM organization o JOIN district d ON d.id = o.district_id
                       WHERE o.org_type = 'College' AND d.zone_id <> %s ORDER BY o.id LIMIT 1""", lead[4])[0][0]
    nolink = sql(db, f"""SELECT u.id, u.muid FROM `user` u WHERE {ACTIVE}
                         AND NOT EXISTS (SELECT 1 FROM user_organization_link l JOIN organization o ON o.id = l.org_id
                                         WHERE l.user_id = u.id AND o.org_type = 'College')
                         AND {LEARNER_ONLY}
                         ORDER BY u.id LIMIT 1 OFFSET {seed}""")[0]
    plain = sql(db, f"""SELECT u.id, u.muid FROM `user` u WHERE {ACTIVE}
                        AND {LEARNER_ONLY}
                        ORDER BY u.id DESC LIMIT 1 OFFSET {seed}""")[0]
    return {"lead": lead[:2], "decoy": decoy[:2], "nolink": nolink, "plain": plain, "college": college,
            "other": other, "district": lead[3], "zone": lead[4]}


def setup_regions(args, fx: dict, seed: int) -> None:
    for db in (args.dj_db, args.rs_db):
        for title in ROLES.values():
            sql(db, f"""INSERT IGNORE INTO role (id, title, description, created_by, updated_by, created_at, updated_at)
                        VALUES (%s, %s, 'parity', %s, %s, '{WHEN}', '{WHEN}')""",
                role_id(title), title, fx["plain"][0], fx["plain"][0])
        for who in ("lead", "decoy", "nolink"):
            for key, title in ROLES.items():
                # By title: a copy that already holds the role (the e2e database's dev rows) kept its own id.
                sql(db, f"""INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at)
                            SELECT %s, %s, r.id, 1, %s, '{WHEN}' FROM role r WHERE r.title = %s""",
                    fixed(seed, f"{who}-{key}"), fx[who][0], fx[who][0], title)
        sql(db, """INSERT INTO user_organization_link (id, user_id, org_id, verified, created_by, created_at)
                   VALUES (%s, %s, %s, 0, %s, '2026-12-20 09:00:00')""",
            fixed(seed, "decoy-link"), fx["decoy"][0], fx["other"], fx["decoy"][0])


def region_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []

    def add(name, path, who):
        user = fx[who] if who else None
        reqs.append({"name": f"r:{name}", "method": "GET", "path": path,
                     "token": mint(user[0], user[1]) if user else None,
                     "meta": {"seed": seed, "user": user[0] if user else None, "fx": fx}})

    for base, kind, details, top in ((Z, "z", "zonal-details", "top-districts"),
                                     (D, "d", "district-details", "top-campus")):
        for who in ("lead", "decoy", "nolink", "plain", None):
            add(f"{kind}-details-{who or 'anon'}", f"{base}/{details}/", who)
        add(f"{kind}-top", f"{base}/{top}/", "lead")
        add(f"{kind}-levels", f"{base}/student-level/", "lead")
        add(f"{kind}-levels-decoy", f"{base}/student-level/", "decoy")
        for q in ("", "?perPage=5", "?pageIndex=2&perPage=5", "?search=a", "?sortBy=karma", "?sortBy=-karma",
                  "?sortBy=full_name&perPage=7", "?sortBy=level", "?sortBy=rank", "?perPage=1000"):
            add(f"{kind}-students{q}", f"{base}/student-details/{q}", "lead")
        add(f"{kind}-students-decoy", f"{base}/student-details/", "decoy")
        add(f"{kind}-students-csv", f"{base}/student-details/csv/", "lead")
        for q in ("", "?search=a", "?sortBy=title", "?sortBy=-code", "?sortBy=level", "?pageIndex=2&perPage=3"):
            add(f"{kind}-colleges{q}", f"{base}/college-details/{q}", "lead")
        add(f"{kind}-colleges-csv", f"{base}/college-details/csv/", "lead")
        add(f"{kind}-post-details", f"{base}/{details}/", "lead")
        reqs[-1]["method"] = "POST"
    return reqs
