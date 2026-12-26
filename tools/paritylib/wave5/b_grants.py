"""Wave 5a `dm:`: dynamic management (Django `api/dashboard/dynamic_management/`, Rust `admin::grants`) under
`/api/v1/dashboard/dynamic-management/`: the capability grants of roles (`dynamic-role/`) and accounts
(`dynamic-user/`), and the two dropdowns (`types/`, `roles/`).

The parity seed holds no grant, so the read phase sends the empty lists, the dropdowns (the Admin, a learner and
an anonymous caller) and the 16 method/path pairs Django routes but always fails on. `setup_dm` adds three roles
no one holds (`W5B<seed> dm alpha`, `beta`, `gamma`) and grants with fixed ids: role grants of alpha and beta
(two under one type, so the role order inside a type shows) and account grants of the seed's first person. The
write phase lists them (search, sort, pages, `?type=`), creates grants on both create paths (a role every learner
holds included), re-points and revokes the fixed ones on both id paths, and sends each refusal; its row check reads
every grant (the seed holds none of its own) and the capability audit rows the Admin wrote. The last request removes
the seed's grants and roles. The two writes naming the learner role (W5-DYN-1) are undone in Django's copy after
they are classed (`keep_rust`).
"""

from __future__ import annotations

from ..core import sql
from .b_common import (DASH, VERSION, WHEN, adder, admin, audits, broken, drop_cache, fixed, forget, insert,
                       keep_rust, mark, people, quoted)

DM = DASH + "dynamic-management/"
ROLES = ("alpha", "beta", "gamma")
# key -> (table, type, role key or person index): the setup's grants
GRANTS = {"r keep": ("dynamic_role", "College Levels", "alpha"), "r move": ("dynamic_role", "Hackathon", "alpha"),
          "r pair": ("dynamic_role", "Hackathon", "beta"), "r gone": ("dynamic_role", "Manage Locations", "beta"),
          "r alias": ("dynamic_role", "LC Reports", "alpha"),
          "u keep": ("dynamic_user", "College Levels", 1), "u move": ("dynamic_user", "Hackathon", 1),
          "u gone": ("dynamic_user", "Manage Locations", 1), "u alias": ("dynamic_user", "LC Reports", 1)}
ACTIONS = ("CAPABILITY_GRANT", "CAPABILITY_UPDATE", "CAPABILITY_REVOKE")
# The grants' own ids each server makes for itself: a create's row and its place in a list.
MASK = (r"\.response\.data\[\d+\]\.(roles|users)\[\d+\]\.(id|dynamic_user_id)",)


def dm_read_fixtures(db: str, seed: int) -> dict:
    return {"admin": admin(db), "learner": people(db, "dm", seed, 1)[0]}


def dm_read_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "dm:", DM, fx, seed)
    for kind in ("role", "user"):
        add(f"r {kind} list", "GET", f"dynamic-{kind}/", "admin")
        add(f"r {kind} list create path", "GET", f"dynamic-{kind}/create/?search=Hack&sortBy=-type", "admin")
        add(f"r {kind} list learner", "GET", f"dynamic-{kind}/", "learner")
        add(f"r {kind} list anon", "GET", f"dynamic-{kind}/")
    for drop in ("types", "roles"):
        for who in ("admin", "learner", None):
            add(f"r {drop} {who or 'anon'}", "GET", f"{drop}/", who)
    nope = fixed(seed, "dm", "no-grant")
    pairs = []
    for kind in ("role", "user"):
        for path, shape in ((f"dynamic-{kind}/", f"{kind} list"), (f"dynamic-{kind}/create/", f"{kind} create")):
            pairs += [("PATCH", path, shape), ("DELETE", path, shape)]
        for op in ("update", "delete"):
            pairs += [(m, f"dynamic-{kind}/{op}/{nope}/", f"{kind} {op}") for m in ("GET", "POST")]
    broken(add, pairs, "admin")  # W5-DYN-3
    return reqs


def dm_write_fixtures(db: str, seed: int) -> dict:
    p = people(db, "dm", seed, 5)
    student = sql(db, "SELECT id FROM role WHERE title = 'Student'")[0][0]
    return {"admin": admin(db), "learner": p[0], "people": p[1:], "student": student,
            "roles": {k: fixed(seed, "dm", f"role-{k}") for k in ROLES},
            "grants": {k: fixed(seed, "dm", f"grant-{k}") for k in GRANTS}}


def setup_dm(args, fx: dict, seed: int) -> None:
    by = fx["admin"][0]
    for key in ROLES:
        insert(args, "role", {"id": fx["roles"][key], "title": f"{mark(seed)} dm {key}",
                              "description": "A role no one holds.", "updated_by": by, "updated_at": WHEN,
                              "created_by": by, "created_at": WHEN, "is_execom_role": 0})
    for key, (table, kind, target) in GRANTS.items():
        cols = {"id": fx["grants"][key], "type": kind}
        if table == "dynamic_role":
            cols["role"] = fx["roles"][target]
        else:
            cols["user_id"] = fx["people"][target - 1][0]
        insert(args, table, {**cols, "updated_by": by, "updated_at": WHEN, "created_by": by, "created_at": WHEN})
    drop_cache(VERSION)


def dm_write_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "dm:", DM, fx, seed, check=("dm",))
    g, r, p, m = fx["grants"], fx["roles"], fx["people"], mark(seed)
    nope = fixed(seed, "dm", "no-grant")
    for q, name in (("", "list"), (f"?search={m} dm", "search"), ("?sortBy=role", "sort role"),
                    ("?sortBy=-role&perPage=2", "sort -role"), ("?sortBy=-type&perPage=1&pageIndex=2", "page 2")):
        add(f"w role {name}", "GET", f"dynamic-role/{q}", "admin", mask=MASK)
    for q, name in (("", "list"), ("?type=Hackathon", "type"), (f"?search={p[0][3][:6]}", "search"),
                    ("?sortBy=user&perPage=2", "sort user")):
        add(f"w user {name}", "GET", f"dynamic-user/{q}", "admin", mask=MASK)
    rp = "dynamic-role/"
    add("w role create", "POST", rp, "admin", {"type": "Dynamic Type", "role": r["gamma"]})
    add("w role create path", "POST", f"{rp}create/", "admin", {"type": "Campus", "role": r["beta"]})
    add("w role create duplicate", "POST", rp, "admin", {"type": "College Levels", "role": r["alpha"]})
    add("w role create blank", "POST", rp, "admin", {})
    add("w role create bad", "POST", rp, "admin", {"type": "college levels", "role": nope})
    add("w role create learner role", "POST", rp, "admin", {"type": "Hackathon", "role": fx["student"]})  # W5-DYN-1
    add("w role create learner", "POST", rp, "learner", {"type": "Dynamic Type", "role": r["alpha"]})
    add("w role patch", "PATCH", f"{rp}update/{g['r move']}/", "admin", {"new_role": r["gamma"]})
    add("w role patch taken", "PATCH", f"{rp}update/{g['r pair']}/", "admin", {"new_role": r["gamma"]})
    add("w role patch blank", "PATCH", f"{rp}update/{g['r keep']}/", "admin", {})
    add("w role patch bad", "PATCH", f"{rp}update/{g['r keep']}/", "admin", {"new_role": nope})
    add("w role patch learner role", "PATCH", f"{rp}delete/{g['r keep']}/", "admin", {"new_role": fx["student"]})
    add("w role patch unknown", "PATCH", f"{rp}update/{nope}/", "admin", {"new_role": r["beta"]})  # W5-DYN-4
    add("w role delete", "DELETE", f"{rp}delete/{g['r gone']}/", "admin")
    add("w role delete again", "DELETE", f"{rp}delete/{g['r gone']}/", "admin")
    add("w role delete update path", "DELETE", f"{rp}update/{g['r alias']}/", "admin")
    up = "dynamic-user/"
    add("w user create", "POST", up, "admin", {"type": "Dynamic Type", "user": p[1][1]})
    add("w user create email", "POST", f"{up}create/", "admin", {"type": "Campus", "user": p[2][2]})
    add("w user create duplicate", "POST", up, "admin", {"type": "College Levels", "user": p[0][1]})
    add("w user create blank", "POST", up, "admin", {"type": ""})
    add("w user create bad", "POST", up, "admin", {"type": "Nope", "user": f"{m.lower()}-nobody@mulearn"})
    add("w user patch", "PATCH", f"{up}update/{g['u move']}/", "admin", {"new_user": p[3][1]})
    add("w user patch email", "PATCH", f"{up}delete/{g['u keep']}/", "admin", {"new_user": p[3][2]})
    add("w user patch taken", "PATCH", f"{up}update/{g['u alias']}/", "admin", {"new_user": p[3][1]})
    add("w user patch bad", "PATCH", f"{up}update/{g['u alias']}/", "admin", {"new_user": "nobody"})
    add("w user patch unknown", "PATCH", f"{up}update/{nope}/", "admin", {"new_user": p[3][1]})  # W5-DYN-4
    add("w user delete", "DELETE", f"{up}delete/{g['u gone']}/", "admin")
    add("w user delete again", "DELETE", f"{up}update/{g['u gone']}/", "admin")
    add("w role list after", "GET", "dynamic-role/", "admin", mask=MASK)
    add("w user list after", "GET", "dynamic-user/?perPage=20", "admin", mask=MASK)
    keep_rust(reqs, "w role create learner role", "dynamic_role", f"t.role = '{fx['student']}'", VERSION)
    keep_rust(reqs, "w role patch learner role", "dynamic_role", f"t.id = '{g['r keep']}'", VERSION)
    reqs[-1]["after"] = lambda args: forget_dm(args, fx)
    return reqs


def dm_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    """Every grant (the seed holds none of its own) as [kind, type, role title or muid, fixed key or "new"], and the
    capability audit rows the Admin wrote."""
    fx = meta["fx"]
    keys = {v: k for k, v in fx["grants"].items()}
    rows = sql(db, """SELECT 'role', d.type, r.title, d.id FROM dynamic_role d JOIN role r ON r.id = d.role
                      UNION ALL SELECT 'user', d.type, u.muid, d.id FROM dynamic_user d JOIN user u ON u.id = d.user_id""")
    return [[k, t, who, keys.get(i, "new")] for k, t, who, i in rows] + audits(db, [fx["admin"][0]], ACTIONS)


def forget_dm(args, fx: dict) -> None:
    roles = list(fx["roles"].values()) + [fx["student"]]
    forget(args, f"DELETE FROM dynamic_role WHERE role IN ({quoted(roles)})",
           f"DELETE FROM dynamic_user WHERE user_id IN ({quoted(u[0] for u in fx['people'])})",
           f"DELETE FROM role WHERE id IN ({quoted(fx['roles'].values())})")
    drop_cache(VERSION)
