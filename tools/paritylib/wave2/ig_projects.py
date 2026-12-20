"""Wave 2 impact projects: the public list, a group's list, create, edit and delete.

Each seed gets a group of its own, `PW2W{seed} proj` (code `PW{seed}P`, inactive, led by the seed's lead),
in both copies, holding one project with a fixed id (`PW2W{seed} project`, the lead on its team, one link),
so edits and the delete name the same project in both. The project a request creates gets a different id
in each copy: its answer masks the id and times, and the lists that would show it run before it.

These run before the group writes (`ig_writes`), on a group those never touch.
"""

from __future__ import annotations

from ..core import placeholders, sql
from .ig_writes import IG, WHEN, roles_of, wcode, wid, wname

# What each server makes for itself in a project's answer.
MADE_MASK = (r"\.response\.impactProject\.(id|created_at|updated_at)",)
EDITED_MASK = (r"\.response\.impactProject\.updated_at",)


def drop_announcements(db: str, seed: int) -> None:
    """Earlier seeds' "New Impact Project Published" broadcasts go from both copies: each server gave its
    own an id of its own, so the team cases' mirroring (`team.mirror_broadcasts`) keeps only Django's."""
    groups = [wid(s, "proj") for s in range(1, seed)]
    if not groups:
        return
    news = f"SELECT id FROM broadcast_notification WHERE target_id IN ({placeholders(len(groups))})"
    sql(db, f"DELETE FROM broadcast_notification_read WHERE broadcast_id IN ({news})", *groups)
    sql(db, f"DELETE FROM broadcast_notification WHERE target_id IN ({placeholders(len(groups))})", *groups)


def setup_ig_projects(args, fx: dict, seed: int) -> None:
    admin, lead = fx["admin"][0], fx["lead"][0]
    name, code, ig, project = wname(seed, "proj"), wcode(seed, "P"), wid(seed, "proj"), wid(seed, "project")
    for db in (args.dj_db, args.rs_db):
        drop_announcements(db, seed)
        sql(db, """INSERT INTO interest_group (id, name, code, category, status, leads, about, updated_by,
                     updated_at, created_by, created_at)
                   VALUES (%s, %s, %s, 'maker', 'inactive', '[]', 'parity projects', %s, %s, %s, %s)""",
            ig, name, code, admin, WHEN, admin, WHEN)
        for i, (role, description, execom) in enumerate(roles_of(name, code)):
            sql(db, """INSERT INTO role (id, title, description, updated_by, updated_at, created_by, created_at,
                         is_execom_role) VALUES (%s, %s, %s, %s, %s, %s, %s, %s)""",
                wid(seed, f"proj_role_{i}"), role, description, admin, WHEN, admin, WHEN, execom)
        sql(db, """INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at, is_active)
                   VALUES (%s, %s, %s, 1, %s, %s, 1)""", wid(seed, "proj_lead"), lead, wid(seed, "proj_role_2"),
            admin, WHEN)
        sql(db, """INSERT INTO impact_project (id, ig_id, title, description, updated_by, updated_at, created_by,
                     created_at) VALUES (%s, %s, %s, 'seeded by parity', %s, %s, %s, %s)""",
            project, ig, wname(seed, "project"), lead, WHEN, lead, WHEN)
        sql(db, """INSERT INTO impact_project_user_link (id, project_id, user_id, is_lead, created_at)
                   VALUES (%s, %s, %s, 1, %s)""", wid(seed, "project_member"), project, lead, WHEN)
        sql(db, """INSERT INTO impact_project_link (id, project_id, label, url, created_at)
                   VALUES (%s, %s, 'Repo', 'https://repo.example/p', %s)""", wid(seed, "project_link"), project, WHEN)


def ig_project_requests(add, s: int, fx: dict) -> None:
    """The project cases, through `groups.group_requests`' `add`."""
    checks = tuple(IGP_CHECKS)
    ig = wid(s, "proj")
    group, one = f"{IG}/{ig}/impact-projects/", f"{IG}/{ig}/impact-projects/{wid(s, 'project')}/"
    lead, learner = fx["lead"][1], fx["learner"][1]

    def p(name, method, path, who="lead", body=None, **kw):
        add(f"p:{name}", method, path, who=who, body=body, check=checks, **kw)

    # Lists first: the project a create makes has an id of each copy's own.
    p("public", "GET", f"{IG}/impact-projects/public/?perPage=100", who=None)
    p("public-group", "GET", f"{IG}/impact-projects/public/?ig_id={ig}", who=None)
    p("list-learner", "GET", group, who="learner")
    p("list-lead", "GET", group)
    p("list-search", "GET", f"{group}?search=project&sortBy=-title")
    # Creating.
    p("create-learner", "POST", group, who="learner", body={"title": "x", "description": "y"})
    p("create-no-group", "POST", f"{IG}/{wid(s, 'nothing')}/impact-projects/", body={"title": "x"})
    p("create-empty", "POST", group, body={"title": " "})
    p("create-bad-team", "POST", group, body={"title": "x", "description": "y",
                                              "team": [{"muid": "parity-nobody@mulearn"}],
                                              "links": [{"label": "a", "url": "nope"}]})
    p("create-bad-link", "POST", group, body={"title": "x", "description": "y",
                                              "links": [{"label": "a", "url": "nope"}]})
    p("create", "POST", group, body={"title": wname(s, "made project"), "description": "made by parity",
                                     "team": [{"muid": lead, "is_lead": True}],
                                     "links": [{"label": "Site", "url": "https://site.example"}]}, mask=MADE_MASK)
    # Editing the seeded project.
    p("patch-missing", "PATCH", f"{group}{wid(s, 'nothing')}/", body={"title": "x"})
    p("patch-unknown", "PATCH", one, body={"id": "x"})
    p("patch", "PATCH", one, body={"title": wname(s, "project 2"), "team": [{"muid": learner}], "links": []},
      mask=EDITED_MASK)
    p("patch-dup-team", "PATCH", one, body={"team": [{"muid": learner}, {"muid": learner.upper()}]},
      mask=EDITED_MASK)
    p("image-none", "POST", f"{one}image/", body={})
    # Deleting.
    p("delete-learner", "DELETE", one, who="learner")
    p("delete", "DELETE", one)
    p("delete-again", "DELETE", one)


IGP_CHECKS = {
    "igp_projects": """SELECT title, description, created_by, updated_by FROM impact_project
                       WHERE ig_id = %s ORDER BY title""",
    "igp_team": """SELECT p.title, l.user_id, l.is_lead FROM impact_project_user_link l
                   JOIN impact_project p ON p.id = l.project_id WHERE p.ig_id = %s ORDER BY 1, 2""",
    "igp_links": """SELECT p.title, k.label, k.url FROM impact_project_link k
                    JOIN impact_project p ON p.id = k.project_id WHERE p.ig_id = %s ORDER BY 1, 2, 3""",
    "igp_news": """SELECT title, description, target_type, created_by FROM broadcast_notification
                   WHERE target_id = %s ORDER BY 1, 2""",
}


def igp_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    return sql(db, IGP_CHECKS[check], wid(meta["seed"], "proj"))
