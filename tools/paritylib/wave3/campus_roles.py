"""Wave 3, campus role writes (`campus::manage`: discovery B ops #19-#33), in the write phase.

The seed's Campus Lead from `campus_fixtures` (`lead`, its college `org`) reads the execom, its role directory,
the member search and the IG lead seats, and is refused the transfers, grants, removals, student-type changes and
nominations it may not make. The only writes that succeed add one directory title (`W3R{seed} ...`) and find it
again. `peer` is a current member of the college with no office; `learner` a member of another college.

Checked rows: the seed's directory titles (`cr_dir`), the role links of the three accounts (`cr_links`), and
their mentor applications and college links (`cr_apps`).
"""

from __future__ import annotations

import uuid

from ..core import mint, sql
from .campus_reads import ACTIVE, C, LEARNER_ONLY, NEWEST_VERIFIED

NOBODY = "nobody-w3r@mulearn"


def tag(seed: int) -> str:
    return f"W3R{seed}"


def fixed(seed: int, what: str) -> str:
    return str(uuid.uuid5(uuid.NAMESPACE_URL, f"parity-w3-cr-{seed}-{what}"))


def campus_role_fixtures(db: str, seed: int, campus: dict) -> dict:
    lead, org = campus["lead"], campus["org"]
    peer = sql(db, f"""SELECT u.id, u.muid FROM user u WHERE {ACTIVE} AND {LEARNER_ONLY} AND u.id <> %s
                       AND {NEWEST_VERIFIED} = %s
                       AND EXISTS (SELECT 1 FROM user_organization_link l WHERE l.user_id = u.id AND l.org_id = %s
                                   AND l.verified = 1 AND l.is_alumni = 0)
                       ORDER BY u.id LIMIT 1 OFFSET {seed - 1}""", lead[0], org, org)
    return {"lead": lead, "org": org, "peer": peer[0][:2] if peer else None, "learner": campus["learner"]}


def campus_role_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    t = tag(seed)

    def add(name, method, path, who="lead", body=None):
        user = fx[who] if who else None
        req = {"name": f"cr:{name}", "method": method, "path": f"{C}/{path}",
               "token": mint(user[0], user[1]) if user else None,
               "meta": {"seed": seed, "user": user[0] if user else None, "fx": fx},
               "check": ["cr_dir", "cr_links", "cr_apps"]}
        if body is not None:
            req["body"] = body
        reqs.append(req)

    peer = fx["peer"][1] if fx["peer"] else fx["learner"][1]
    outsider = fx["learner"][1]
    for path in ("execom/", "execom/roles/", "execom/search/?q=a", "execom/search/?q=zzqx", "execom/search/",
                 "transfer-ig-role/"):
        add(f"get {path}", "GET", path)
    add("get execom/ learner", "GET", "execom/", "learner")
    add("get execom/roles/ learner", "GET", "execom/roles/", "learner")
    for route, key in (("transfer-lead-role/", "new_lead_muid"), ("transfer-enabler-role/", "new_enabler_muid")):
        add(f"{route} missing", "POST", route, body={})
        add(f"{route} unknown", "POST", route, body={key: NOBODY})
        add(f"{route} outsider", "POST", route, body={key: outsider})
        add(f"{route} self", "POST", route, body={key: fx["lead"][1]})
        add(f"{route} learner", "POST", route, "learner", {key: outsider})
    add("transfer-ig-role/ missing", "POST", "transfer-ig-role/", body={"new_ig_muid": peer})
    add("transfer-ig-role/ outsider", "POST", "transfer-ig-role/", body={"new_ig_muid": outsider, "ig_code": "WEB"})
    add("transfer-ig-role/ no-chapter", "POST", "transfer-ig-role/", body={"new_ig_muid": peer, "ig_code": f"{t}NOIG"})
    add("execom missing", "POST", "execom/", body={"muid": outsider})
    add("execom system", "POST", "execom/", body={"muid": peer, "role_title": "admins"})
    add("execom unknown", "POST", "execom/", body={"muid": NOBODY, "role_title": "Treasurer"})
    add("execom outsider", "POST", "execom/", body={"muid": outsider, "role_title": "Treasurer"})
    add("execom learner", "POST", "execom/", "learner", {"muid": peer, "role_title": "Treasurer"})
    add("execom delete unknown", "DELETE", f"execom/{fixed(seed, 'link')}/")
    add("execom delete bare", "DELETE", "execom/")
    add("execom get member", "GET", f"execom/{fixed(seed, 'link')}/")
    add("roles missing", "POST", "execom/roles/", body={})
    add("roles system", "POST", "execom/roles/", body={"role_title": "admins"})
    add("roles ig", "POST", "execom/roles/", body={"role_title": "WEB CampusIGLead"})
    add("roles create", "POST", "execom/roles/", body={"role_title": f"  {t} parity   treasurer "})
    add("roles again", "POST", "execom/roles/", body={"role_title": f"{t} Parity Treasurer"})
    add("roles long", "POST", "execom/roles/", body={"role_title": f"{t} " + "x" * 80})
    add("roles learner", "POST", "execom/roles/", "learner", {"role_title": f"{t} by learner"})
    add("student-type unknown", "PATCH", f"change-student-type/{fixed(seed, 'member')}/", body={"is_alumni": True})
    add("student-type outsider", "PATCH", f"change-student-type/{fx['learner'][0]}/", body={"is_alumni": True})
    add("mentor missing", "POST", "assign-mentor/", body={})
    add("mentor unknown", "POST", "assign-mentor/", body={"muid": NOBODY})
    add("mentor outsider", "POST", "assign-mentor/", body={"muid": outsider})
    reqs[-1]["after"] = lambda args: forget_seed(args, seed)
    return reqs


def forget_seed(args, seed: int) -> None:
    """The seed's directory titles, gone from both copies."""
    for db in (args.dj_db, args.rs_db):
        sql(db, f"DELETE FROM campus_execom_role WHERE title LIKE '{tag(seed)} %'")


def campus_role_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    fx, seed = meta["fx"], meta["seed"]
    ids = [fx["lead"][0], (fx["peer"] or fx["learner"])[0], fx["learner"][0]]
    if check == "cr_dir":
        return sql(db, "SELECT title FROM campus_execom_role WHERE title LIKE %s ORDER BY 1", f"{tag(seed)} %")
    if check == "cr_links":
        return sql(db, """SELECT rl.user_id, r.title, rl.verified, rl.is_active, IFNULL(rl.revoked_at, '-')
                          FROM user_role_link rl JOIN role r ON r.id = rl.role_id
                          WHERE rl.user_id IN (%s, %s, %s) ORDER BY 1, 2, 3""", *ids)
    return sql(db, """SELECT 'app', user_id, mentor_tier, status FROM mentor_application WHERE user_id IN (%s, %s, %s)
                      UNION ALL SELECT 'org', user_id, org_id, CONCAT(verified, '/', IFNULL(is_alumni, '-'))
                      FROM user_organization_link WHERE user_id IN (%s, %s, %s) ORDER BY 1, 2, 3, 4""", *ids, *ids)
