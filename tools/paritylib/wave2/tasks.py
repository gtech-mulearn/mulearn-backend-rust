"""Wave 2 task cases: task types, reference lists, staff tasks, the review queue, IG-lead submissions
and the public list (`crates/tasks`).

Each seed gets three users with no role (an IG lead, a cluster lead and a learner), the lead and
cluster roles of the `AI` group (cluster `coder`), and its own task types and tasks with fixed ids,
all named after the seed (`#pw2t{seed}-…`, `PW2T{seed} …`), in both copies. Lists are searched for
the seed's names, so the rows of earlier seeds (equal in both copies) never move a page.

The requests that leave an intended difference behind (deleting a task type in use, W2-TSK-2) run
last.
"""

from __future__ import annotations

import json
import uuid

from ..core import mint, sql

T = "/api/v1/dashboard/task"
IGT = "/api/v1/dashboard/ig/tasks"
AI_CODE = "AI"  # the group's code; its id is read from the copy (the e2e database's AI group is the dev clone's row)
LEAD_ROLE, CLUSTER_ROLE = "AI IGLead", "coder ClusterIGLead"
ROLELESS = """u.suspended_at IS NULL AND u.suspended_by IS NULL
    AND NOT EXISTS (SELECT 1 FROM user_role_link rl WHERE rl.user_id = u.id)
    AND NOT EXISTS (SELECT 1 FROM company c WHERE c.company_user_id = u.id)"""
ADMIN = """SELECT u.id, u.muid FROM user u WHERE u.suspended_at IS NULL AND EXISTS (SELECT 1 FROM user_role_link rl
            JOIN role r ON r.id = rl.role_id WHERE rl.user_id = u.id AND r.title = 'Admins' AND rl.verified = 1
            AND rl.is_active = 1) ORDER BY u.id LIMIT 1"""
WHEN = "2026-12-01 00:00:00"
# name -> (approval_status, active, ig-lead origin)
TASKS = {"staff": ("approved", 1, False), "staff_del": ("approved", 1, False), "used": ("approved", 1, False),
         "pub": ("approved", 1, False), "igp": ("pending", 0, True), "igr": ("rejected", 0, True),
         "iga": ("approved", 1, True), "igd": ("pending", 0, True), "rv1": ("pending", 0, True),
         "rv2": ("pending", 0, True), "rv3": ("pending", 0, True), "rv4": ("pending", 0, True)}
TYPES = ("edit", "drop", "used")
NEW_ROW = (r"\.response\.(id|created_at|updated_at|requested_at)",
           r"\.message\.general\[0\]\.(id|created_at|updated_at)")
NEW_ID = (r"\.response\.id",)
NEW_LOG = (r"\.response\.data\[\d+\]\.(id|created_at)",)


def tid(seed: int, name: str) -> str:
    return str(uuid.uuid5(uuid.NAMESPACE_URL, f"mulearn-parity-w2t/{seed}/{name}"))


def prefix(seed: int) -> str:
    return f"#pw2t{seed}-"


def task_fixtures(db: str, seed: int) -> dict:
    """Three roleless users of this seed: lead, cluster lead, learner; and the Admin."""
    users = sql(db, f"SELECT u.id, u.muid FROM user u WHERE {ROLELESS} ORDER BY u.id LIMIT 3 OFFSET {3 * seed}")
    general = sql(db, "SELECT id FROM task_type WHERE title = 'General' ORDER BY id LIMIT 1")[0][0]
    ai = sql(db, "SELECT id FROM interest_group WHERE code = %s", AI_CODE)[0][0]
    return {"lead": users[0], "cluster": users[1], "learner": users[2], "admin": sql(db, ADMIN)[0],
            "general": general, "ai": ai}


def setup_tasks(args, fx: dict, seed: int) -> None:
    lead, cluster, admin = fx["lead"][0], fx["cluster"][0], fx["admin"][0]
    for db in (args.dj_db, args.rs_db):
        for name, (user, title) in {"lead": (lead, LEAD_ROLE), "cluster": (cluster, CLUSTER_ROLE)}.items():
            sql(db, """INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at, is_active)
                       SELECT %s, %s, r.id, 1, %s, %s, 1 FROM role r WHERE r.title = %s""",
                tid(seed, f"role_{name}"), user, admin, WHEN, title)
        for name in TYPES:
            sql(db, """INSERT INTO task_type (id, title, updated_by, updated_at, created_by, created_at, is_active)
                       VALUES (%s, %s, %s, %s, %s, %s, 1)""",
                tid(seed, f"type_{name}"), f"PW2T{seed} {name}", admin, WHEN, admin, WHEN)
        for n, (name, (status, active, ig_lead)) in enumerate(TASKS.items()):
            by = lead if ig_lead else admin
            ty = tid(seed, "type_used") if name == "used" else fx["general"]
            sql(db, f"""INSERT INTO task_list (id, hashtag, title, description, karma, type_id, ig_id, active,
                          variable_karma, usage_count, bonus_karma, updated_by, updated_at, created_by, created_at,
                          is_deleted, status, requested_by, requested_at, approval_status, rejection_reason)
                        VALUES (%s, %s, %s, 'parity task', 10, %s, {'%s' if ig_lead else 'NULL'}, {active}, 0, 1, 0,
                          %s, DATE_ADD(%s, INTERVAL {n} SECOND), %s, DATE_ADD(%s, INTERVAL {n} SECOND), 0, 'active',
                          {'%s' if ig_lead else 'NULL'}, {'%s' if ig_lead else 'NULL'}, %s,
                          {"'old reason'" if status == 'rejected' else 'NULL'})""",
                *[tid(seed, name), prefix(seed) + name, f"PW2T{seed} {name}", ty]
                + ([fx["ai"]] if ig_lead else []) + [by, WHEN, by, WHEN] + ([lead, WHEN] if ig_lead else []) + [status])
            if ig_lead:
                sql(db, """INSERT INTO system_action_log (id, action_type, actor_user_id, entity_name, entity_id,
                             new_data, remarks, created_at)
                           VALUES (%s, 'TASK_CREATE', %s, 'task_list', %s, %s, 'Task submitted for verification', %s)""",
                    tid(seed, f"log_{name}"), lead, tid(seed, name), json.dumps({"submission_source": "ig_lead"}), WHEN)


def task_requests(fx: dict, seed: int) -> list[dict]:
    s, p = seed, prefix(seed)
    tok = {k: mint(*fx[k][:2]) for k in ("admin", "lead", "cluster", "learner")}
    search = p[1:]
    reqs: list[dict] = []
    writes = ("tasks", "task_log", "task_notes", "task_types")

    def add(name, method, path, body=None, who="admin", write=False, **kw):
        sent = {} if body is None else {"body": body}
        meta = {"seed": s, "user": fx[who][0] if who in fx else None, "fx": fx}
        reqs.append({"name": f"k:{name}", "method": method, "path": path, "token": tok.get(who), **sent,
                     "meta": meta, "check": writes if write else (), **kw})

    one = lambda name: f"{T}/{tid(s, name)}/"  # noqa: E731
    ig_one = lambda name: f"{IGT}/{tid(s, name)}/"  # noqa: E731
    # Task types and the reference lists.
    add("types", "GET", f"{T}/list-task-type/?search=PW2T{s}")
    add("types-sorted", "GET", f"{T}/list-task-type/?search=PW2T{s}&sortBy=-title")
    add("types-page", "GET", f"{T}/list-task-type/?search=PW2T{s}&perPage=2&pageIndex=2")
    add("types-learner", "GET", f"{T}/list-task-type/?search=PW2T{s}", who="learner")
    for ref in ("channel", "ig", "organization", "level", "task-types", "events"):
        add(f"ref-{ref}", "GET", f"{T}/{ref}/")
    add("ref-ig-learner", "GET", f"{T}/ig/", who="learner")
    # Staff lists and reads.
    add("staff-list", "GET", f"{T}/?search={search}")
    add("staff-list-sorted", "GET", f"{T}/?search={search}&sortBy=title")
    add("staff-list-page", "GET", f"{T}/?search={search}&perPage=3&pageIndex=2")
    add("staff-active", "GET", f"{T}/active/?search={search}")
    add("staff-inactive", "GET", f"{T}/inactive/?search={search}")
    add("staff-source", "GET", f"{T}/?search={search}&task_source=ig_lead")
    add("staff-learner", "GET", f"{T}/?search={search}", who="learner")
    add("staff-one", "GET", one("staff"))
    add("staff-one-ig", "GET", one("igp"))
    add("staff-one-missing", "GET", one("nobody"))
    # The review queue.
    add("pending", "GET", f"{T}/pending/?search={search}")
    add("pending-cluster", "GET", f"{T}/pending/?search={search}", who="cluster")
    add("pending-learner", "GET", f"{T}/pending/?search={search}", who="learner")
    add("pending-ig-lead", "GET", f"{T}/pending/?search={search}&source=ig_lead")
    add("pending-any", "GET", f"{T}/pending/?search={search}&approval_status=")
    add("pending-bad-status", "GET", f"{T}/pending/?search={search}&approval_status=nope")
    # IG-lead reads.
    add("ig-list", "GET", f"{IGT}/?search={search}", who="lead")
    add("ig-list-learner", "GET", f"{IGT}/", who="learner")
    add("ig-one", "GET", ig_one("igp"), who="lead")
    add("ig-one-other", "GET", ig_one("staff"), who="lead")
    add("ig-history", "GET", f"{IGT}/{tid(s, 'igp')}/history/", who="lead")
    add("ig-history-admin", "GET", f"{IGT}/{tid(s, 'igp')}/history/")
    add("ig-history-learner", "GET", f"{IGT}/{tid(s, 'igp')}/history/", who="learner")
    # The public list.
    add("public-anon", "GET", f"{T}/list/", who=None)
    add("public-learner", "GET", f"{T}/list/", who="learner")
    add("public-preview", "GET", f"{T}/list/?ig_id={fx['ai']}", who=None)
    reqs.append({"name": "k:public-bad-token", "method": "GET", "path": f"{T}/list/",
                 "token": mint(*fx["learner"][:2], bad_signature=True), "meta": {"seed": s, "fx": fx}})
    # Writes.
    add("type-create", "POST", f"{T}/list-task-type/", {"title": f"PW2T{s} new"}, write=True, mask=NEW_ROW)
    add("type-create-blank", "POST", f"{T}/list-task-type/", {"title": " "}, write=True)
    add("type-edit", "PUT", f"{T}/task-type/{tid(s, 'type_edit')}/", {"title": f"PW2T{s} renamed"}, write=True)
    add("type-drop", "DELETE", f"{T}/task-type/{tid(s, 'type_drop')}/", write=True)
    task = {"hashtag": f"{p}new", "title": f"PW2T{s} new", "karma": 5, "type": fx["general"],
            "description": "made by parity"}
    add("staff-create", "POST", f"{T}/", task, write=True, mask=NEW_ROW)
    add("staff-create-form", "POST", f"{T}/", {**task, "hashtag": f"{p}form", "title": f"PW2T{s} form"},
        write=True, form=True, mask=NEW_ROW)
    add("staff-create-empty", "POST", f"{T}/", {}, write=True)
    add("staff-create-learner", "POST", f"{T}/", task, who="learner", write=True)
    add("staff-edit", "PUT", one("staff"), {"title": f"PW2T{s} edited", "karma": 12}, write=True)
    add("staff-delete", "DELETE", one("staff_del"), write=True)
    ig_task = {"hashtag": f"{p}ignew", "title": f"PW2T{s} ignew", "karma": 5, "type": fx["general"], "ig": fx["ai"]}
    add("ig-create", "POST", f"{IGT}/", ig_task, who="lead", write=True, mask=NEW_ID)
    add("ig-create-locked", "POST", f"{IGT}/", {**ig_task, "hashtag": f"{p}x", "active": True}, who="lead",
        write=True)
    add("ig-patch", "PATCH", ig_one("igp"), {"title": f"PW2T{s} igp edited"}, who="lead", write=True)
    add("ig-resubmit", "PATCH", ig_one("igr"), {"description": "fixed"}, who="lead", write=True)
    add("ig-put-partial", "PUT", ig_one("igp"), {"title": "x"}, who="lead", write=True)
    add("ig-edit-approved", "PATCH", ig_one("iga"), {"title": "x"}, who="lead", write=True)
    add("ig-delete", "DELETE", ig_one("igd"), who="lead", write=True)
    add("ig-delete-again", "DELETE", ig_one("igd"), who="lead", write=True)
    review = lambda name: f"{T}/{tid(s, name)}/review/"  # noqa: E731
    add("review-approve", "PATCH", review("rv1"), {"action": "approve"}, who="cluster", write=True)
    add("review-reject", "PATCH", review("rv2"), {"action": "reject", "reason": "not yet"}, write=True)
    add("review-changes", "PATCH", review("rv3"), {"action": "request_changes", "reason": "fix it"},
        who="cluster", write=True)
    add("review-no-reason", "PATCH", review("rv4"), {"action": "reject"}, write=True)
    add("review-bad-action", "PATCH", review("rv4"), {"action": "nope"}, write=True)
    add("review-learner", "PATCH", review("rv4"), {"action": "approve"}, who="learner", write=True)
    add("review-again", "PATCH", review("rv1"), {"action": "approve"}, who="cluster", write=True)
    add("history-after", "GET", f"{IGT}/{tid(s, 'igr')}/history/", who="lead", mask=NEW_LOG)
    # Last: leaves an intended difference in the rows.
    add("type-drop-used", "DELETE", f"{T}/task-type/{tid(s, 'type_used')}/", write=True)
    return reqs


_LOG_DATA = "'$.id', '$.created_at', '$.updated_at', '$.requested_at', '$.reviewed_at', '$.deleted_at'"
TASK_CHECKS = {
    "tasks": """SELECT hashtag, title, IFNULL(description, '-'), IFNULL(karma, '-'), active, approval_status,
                       IFNULL(rejection_reason, '-'), IFNULL(usage_count, '-'), IFNULL(ig_id, '-'), is_deleted,
                       IFNULL(requested_by, '-'), IFNULL(reviewed_by_admin_id, '-'), type_id, variable_karma,
                       IFNULL(bonus_karma, '-'), IFNULL(discord_link, '-'), IFNULL(level_id, '-'), status
                FROM task_list WHERE LEFT(hashtag, CHAR_LENGTH(%s)) = %s ORDER BY hashtag""",
    "task_log": f"""SELECT CAST(a.action_type AS CHAR), IFNULL(a.actor_user_id, '-'), t.hashtag, IFNULL(a.remarks, '-'),
                       IFNULL(CAST(JSON_REMOVE(a.old_data, {_LOG_DATA}) AS CHAR), '-'),
                       IFNULL(CAST(JSON_REMOVE(a.new_data, {_LOG_DATA}) AS CHAR), '-')
                FROM system_action_log a JOIN task_list t ON t.id = a.entity_id
                WHERE a.entity_name = 'task_list' AND LEFT(t.hashtag, CHAR_LENGTH(%s)) = %s ORDER BY 1, 3, 4, 5, 6""",
    "task_notes": """SELECT user_id, title, IFNULL(description, '-'), IFNULL(url, '-'), IFNULL(button, '-')
                     FROM notification WHERE user_id IN (%s, %s, %s) AND created_by IN (%s, %s, %s)
                     ORDER BY 1, 2, 3, 4""",
    "task_types": """SELECT title, is_active FROM task_type WHERE LEFT(title, CHAR_LENGTH(%s)) = %s ORDER BY 1""",
}


def task_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    fx, s = meta["fx"], meta["seed"]
    if check == "task_notes":
        ids = [fx[k][0] for k in ("lead", "cluster", "admin")]
        return sql(db, TASK_CHECKS[check], *ids, *ids)
    mark = f"PW2T{s} " if check == "task_types" else prefix(s)
    return sql(db, TASK_CHECKS[check], mark, mark)
