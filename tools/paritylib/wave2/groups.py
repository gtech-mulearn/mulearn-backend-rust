"""Wave 2 interest-group cases: the admin list, one group's page, the active list, joining and leaving
(`crates/groups`).

Each seed gets four users with no role (a requester, a lead, a cluster lead and a learner) and two groups
of its own with fixed ids, in both copies: `PW2G{seed} requested` (code `PG{seed}R`, requested by the
requester) and `PW2G{seed} inactive` (code `PG{seed}I`, led by the lead). Both list the lead in `leads`
and are in the `maker` cluster, which the cluster lead leads. Lists are searched for the seed's names, so
the rows of earlier seeds (equal in both copies) never move a page.

The learner joins an active group they are not in and leaves it again. The crossed routes (POST on
`leave/`, DELETE on `join/`) follow: Django joins and leaves through them, Rust refuses them.

Requests and a group's status (Q5) run last, on four more groups (`PW2H{seed} approve`, `reject` and
`mine`, requested by the requester, who holds the Company role, and `switch`, inactive), named apart so
the lists above never see them. Then come the moves Django made and Rust refuses (W2-IGA-11), on the
`PW2G` groups: each leaves the group inactive in Django's copy, so no later list of active groups differs.
"""

from __future__ import annotations

import uuid

from ..core import mint, sql
from .ig_projects import IGP_CHECKS, ig_project_requests, igp_rows, setup_ig_projects
from .ig_writes import IGW_CHECKS, igw_rows, ig_write_requests, setup_ig_writes
from .tasks import ADMIN, ROLELESS, WHEN

IG = "/api/v1/dashboard/ig"
CLUSTER_ROLE = "maker ClusterIGLead"
COMPANY_ROLE = "Company"
# name -> (code letter, status, creator); the PW2G groups, then the PW2H ones.
GROUPS = {"requested": ("R", "requested", "requester"), "inactive": ("I", "inactive", "admin")}
LIFE = {"approve": ("A", "requested", "requester"), "reject": ("J", "requested", "requester"),
        "mine": ("M", "requested", "requester"), "switch": ("S", "inactive", "admin")}
LEARNERS = """(SELECT COUNT(*) FROM user_ig_link g WHERE g.user_id = u.id AND g.assignment_type = 'LEARNER'
               AND g.is_active = 1) < 2"""


def gid(seed: int, name: str) -> str:
    return str(uuid.uuid5(uuid.NAMESPACE_URL, f"mulearn-parity-w2g/{seed}/{name}"))


def code(seed: int, name: str) -> str:
    return f"PG{seed}{GROUPS[name][0]}" if name in GROUPS else f"PH{seed}{LIFE[name][0]}"


def title(seed: int, name: str) -> str:
    return f"PW2G{seed} {name}" if name in GROUPS else f"PW2H{seed} {name}"


def group_fixtures(db: str, seed: int) -> dict:
    """Four roleless users of this seed with room for one more group, the Admin, and an active group the
    learner is not in."""
    users = sql(db, f"""SELECT u.id, u.muid FROM user u WHERE {ROLELESS} AND {LEARNERS}
                        ORDER BY u.id LIMIT 4 OFFSET {30 + 4 * seed}""")
    learner = users[3]
    free = sql(db, """SELECT id FROM interest_group WHERE status = 'active' AND id NOT IN
                      (SELECT ig_id FROM user_ig_link WHERE user_id = %s) ORDER BY id LIMIT 1""", learner[0])[0][0]
    return {"requester": users[0], "lead": users[1], "cluster": users[2], "learner": learner,
            "admin": sql(db, ADMIN)[0], "free": free}


def setup_groups(args, fx: dict, seed: int) -> None:
    admin, lead = fx["admin"][0], fx["lead"]
    leads = f'[{{"muid": "{lead[1]}"}}]'
    for db in (args.dj_db, args.rs_db):
        for name, (_, status, creator) in {**GROUPS, **LIFE}.items():
            sql(db, """INSERT INTO interest_group (id, name, code, category, status, leads, about, updated_by,
                         updated_at, created_by, created_at)
                       VALUES (%s, %s, %s, 'maker', %s, %s, 'parity group', %s, %s, %s, %s)""",
                gid(seed, name), title(seed, name), code(seed, name), status, leads, fx[creator][0], WHEN,
                fx[creator][0], WHEN)
        sql(db, """INSERT INTO role (id, title, description, updated_by, updated_at, created_by, created_at,
                     is_execom_role) VALUES (%s, %s, 'parity lead', %s, %s, %s, %s, 0)""",
            gid(seed, "role"), f"{code(seed, 'inactive')} IGLead", admin, WHEN, admin, WHEN)
        sql(db, """INSERT INTO role (id, title, description, updated_by, updated_at, created_by, created_at,
                     is_execom_role) SELECT %s, %s, 'parity cluster', %s, %s, %s, %s, 0 FROM DUAL
                   WHERE NOT EXISTS (SELECT 1 FROM role WHERE title = %s)""",
            gid(seed, "cluster_role"), CLUSTER_ROLE, admin, WHEN, admin, WHEN, CLUSTER_ROLE)
        sql(db, """INSERT INTO role (id, title, description, updated_by, updated_at, created_by, created_at,
                     is_execom_role) SELECT %s, %s, 'parity company', %s, %s, %s, %s, 0 FROM DUAL
                   WHERE NOT EXISTS (SELECT 1 FROM role WHERE title = %s)""",
            gid(seed, "company_role"), COMPANY_ROLE, admin, WHEN, admin, WHEN, COMPANY_ROLE)
        for name, (user, role) in {"lead": (lead[0], gid(seed, "role")), "cluster": (fx["cluster"][0], None),
                                   "company": (fx["requester"][0], None)}.items():
            sql(db, f"""INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at, is_active)
                        SELECT %s, %s, r.id, 1, %s, %s, 1 FROM role r WHERE {'r.id' if role else 'r.title'} = %s""",
                gid(seed, f"link_{name}"), user, admin, WHEN, role or (COMPANY_ROLE if name == "company" else CLUSTER_ROLE))
    setup_ig_writes(args, fx, seed)
    setup_ig_projects(args, fx, seed)


def group_requests(fx: dict, seed: int) -> list[dict]:
    s = seed
    tok = {k: mint(*fx[k][:2]) for k in ("admin", "requester", "lead", "cluster", "learner")}
    reqs: list[dict] = []
    joins, lives = ("ig_links", "ig_levels"), ("ig_state", "ig_roles", "ig_notes")

    def add(name, method, path, who="admin", write=False, life=False, body=None, **kw):
        # Rows are checked for the caller; an anonymous call must leave the learner's as they are.
        meta = {"seed": s, "user": fx[who if who in fx else "learner"][0], "fx": fx}
        sent = {} if body is None else {"body": body}
        reqs.append({"name": f"g:{name}", "method": method, "path": path, "token": tok.get(who), "meta": meta,
                     "check": lives if life else joins if write else (), **sent, **kw})

    search = f"search=PW2G{s}"
    page = lambda name: f"{IG}/get/{gid(s, name)}/"  # noqa: E731
    # The admin list, by caller.
    add("list", "GET", f"{IG}/?{search}")
    add("list-sorted", "GET", f"{IG}/?{search}&sortBy=-name")
    add("list-members", "GET", f"{IG}/?{search}&sortBy=members&perPage=1&pageIndex=2")
    add("list-requester", "GET", f"{IG}/?{search}", who="requester")
    add("list-lead", "GET", f"{IG}/?{search}", who="lead")
    add("list-learner", "GET", f"{IG}/?{search}", who="learner")
    add("list-all", "GET", f"{IG}/?perPage=3&sortBy=name")
    add("scope-lead", "GET", f"{IG}/?scope=lead", who="lead")
    add("scope-none", "GET", f"{IG}/?scope=lead", who="learner")
    add("scope-bad", "GET", f"{IG}/?scope=all", who="lead")
    # One group's page.
    add("page", "GET", page("inactive"))
    add("page-lead", "GET", page("inactive"), who="lead")
    add("page-other-lead", "GET", page("requested"), who="lead")
    add("page-cluster", "GET", page("inactive"), who="cluster")
    add("page-learner", "GET", page("inactive"), who="learner")
    add("page-missing", "GET", f"{IG}/get/{gid(s, 'nothing')}/")
    # The active list.
    add("active", "GET", f"{IG}/list/", who=None)
    add("active-admin", "GET", f"{IG}/list/")
    # Joining and leaving.
    join, leave = f"{IG}/{fx['free']}/join/", f"{IG}/{fx['free']}/leave/"
    add("join", "POST", join, who="learner", write=True)
    add("join-again", "POST", join, who="learner", write=True)
    add("join-inactive", "POST", f"{IG}/{gid(s, 'inactive')}/join/", who="learner", write=True)
    add("active-after-join", "GET", f"{IG}/list/", who=None)
    add("leave", "DELETE", leave, who="learner", write=True)
    add("leave-again", "DELETE", leave, who="learner", write=True)
    add("join-anonymous", "POST", join, who=None, write=True)
    # Last: Django joins and leaves through the crossed routes, which leaves the rows apart (W2-IGA-14).
    add("join-crossed", "POST", leave, who="learner", write=True)
    add("leave-crossed", "DELETE", join, who="learner", write=True)
    life_requests(add, s, fx)
    ig_project_requests(add, s, fx)
    ig_write_requests(add, s, fx)
    return reqs


def life_requests(add, s: int, fx: dict) -> None:
    """Requests for new groups and a group's status (Q5)."""
    reqs, hs = f"{IG}/request/", f"search=PW2H{s}"
    one = lambda name: f"{reqs}{gid(s, name)}/"  # noqa: E731
    switch = lambda name, to: f"{IG}/{gid(s, name)}/{to}/"  # noqa: E731
    add("req-list", "GET", f"{reqs}?{hs}", who="requester")
    add("req-list-admin", "GET", f"{reqs}?{hs}")
    add("req-list-sorted", "GET", f"{reqs}?{hs}&sortBy=-ig_name")
    add("req-list-own-id", "GET", f"{reqs}?{hs}&user_id={fx['requester'][0]}", who="requester")
    add("req-list-other", "GET", f"{reqs}?{hs}&user_id={fx['admin'][0]}", who="requester")
    add("req-list-bad", "GET", f"{reqs}?status=inactive", who="requester")
    add("req-list-learner", "GET", f"{reqs}?{hs}", who="learner")
    # Reviews (Admin).
    add("review-company", "PATCH", one("approve"), who="requester", life=True, body={"status": "active"})
    add("review-required", "PATCH", one("approve"), life=True, body={})
    add("review-invalid", "PATCH", one("approve"), life=True, body={"status": "inactive"})
    add("review-missing", "PATCH", one("nothing"), life=True, body={"status": "active"})
    add("review-approve", "PATCH", one("approve"), life=True, body={"status": "active"})
    add("review-reject", "PATCH", one("reject"), life=True, body={"status": "rejected"})
    # Cancelling.
    add("cancel-other", "DELETE", one("inactive"), who="requester", life=True)
    add("cancel-own", "DELETE", one("mine"), who="requester", life=True)
    add("cancel-again", "DELETE", one("mine"), who="requester", life=True)
    add("cancel-missing", "DELETE", one("nothing"), life=True)
    add("req-list-cancelled", "GET", f"{reqs}?{hs}&status=cancelled", who="requester")
    # Activating and deactivating.
    add("activate-learner", "POST", switch("switch", "activate"), who="learner", life=True)
    add("activate", "POST", switch("switch", "activate"), life=True)
    add("activate-again", "POST", switch("switch", "activate"), life=True)
    add("deactivate", "POST", switch("switch", "deactivate"), life=True)
    add("deactivate-again", "POST", switch("switch", "deactivate"), life=True)
    add("activate-missing", "POST", switch("nothing", "activate"), life=True)
    # Moves Django made and Rust refuses (W2-IGA-11). Each pair ends inactive in Django's copy.
    add("review-same", "PATCH", one("requested"), life=True, body={"status": "requested"})
    add("activate-requested", "POST", switch("requested", "activate"), life=True)
    add("deactivate-requested", "POST", switch("requested", "deactivate"), life=True)
    add("review-inactive", "PATCH", one("inactive"), life=True, body={"status": "rejected"})
    add("cancel-admin", "DELETE", one("inactive"), life=True)


GROUP_CHECKS = {
    "ig_links": """SELECT ig_id, CAST(assignment_type AS CHAR), is_active, IF(unassigned_at IS NULL, '-', 'set'),
                          IFNULL(assigned_by, '-'), created_by
                   FROM user_ig_link WHERE user_id = %s ORDER BY 1, 2""",
    "ig_levels": "SELECT ig_id, level_id, created_by FROM user_ig_lvl_link WHERE user_id = %s ORDER BY 1",
    "ig_state": """SELECT id, status, updated_by FROM interest_group
                   WHERE name LIKE %s OR name LIKE %s ORDER BY 1""",
    "ig_roles": """SELECT title, IFNULL(description, '-'), is_execom_role, created_by FROM role
                   WHERE title LIKE %s OR title LIKE %s OR title LIKE %s OR title LIKE %s
                   ORDER BY title COLLATE utf8mb4_bin""",
    "ig_notes": """SELECT title, description, IFNULL(button, '-'), IFNULL(url, '-'), created_by FROM notification
                   WHERE user_id = %s AND title LIKE 'Interest Group %' ORDER BY 1, 2""",
    **IGW_CHECKS,
    **IGP_CHECKS,
}


def group_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    if check in IGW_CHECKS:
        return igw_rows(db, check, meta)
    if check in IGP_CHECKS:
        return igp_rows(db, check, meta)
    s = meta["seed"]
    names = (f"PW2G{s} %", f"PW2H{s} %")
    args = {"ig_state": names, "ig_roles": (*names, f"PG{s}_ %", f"PH{s}_ %"),
            "ig_notes": (meta["fx"]["requester"][0],)}.get(check, (meta["user"],))
    return sql(db, GROUP_CHECKS[check], *args)
