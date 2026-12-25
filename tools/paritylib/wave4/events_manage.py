"""Wave 4a, dashboard event writes (`events`, discovery B #10, #11, #20, #22-#25, #29, #30, #32-#35, #37, #39, #40,
#43-#51) and the reads that need the setup's rows, in the write phase.

`setup_events` adds, identically in both copies and with fixed ids (slugs `w4a<seed>-<key>`): the seed's events in
every status and review tier, created by `owner` (a verified Enabler, so admin-organised events are theirs to make),
one co-owner and three pending collaborator invites on `pub`, three event tasks on `pub` (one with a karma log), and
an unverified College link of the Campus Lead `cl` to `far` (W4-EVT-20). The approvers are `cl`, an active IG
mentor, a deactivated one (W4-EVT-25) and the owner of a verified company (`co_owner`). Every request is checked
against the seed's events, connections, interest, history, tasks, karma logs, audit rows and notifications; the
seed's last request removes all of them from both copies.
"""

from __future__ import annotations

from ..core import sql
from .common import ACTIVE, NEW, admin, adder, at, both, fixed, iso, learners, mark, slug
from .events_dash import E, ig_mentor, one, one_college_cl

KEYS = ("draft", "pub", "edit_pub", "admin_ok", "admin_rej", "feature", "mentor_ok", "mentor_off", "mentor_campus",
        "mentor_rej", "campus_ok", "campus_loose", "campus_self", "campus_rej", "company_ok", "company_self", "company_rej",
        "karma", "ended", "hidden")


def event_manage_fixtures(db: str, seed: int) -> dict:
    learner, stranger, co1, co2 = learners(db, "ev", seed, 6)[2:]
    owner = one(db, f"""SELECT u.id, u.muid FROM user u JOIN user_role_link rl ON rl.user_id = u.id AND rl.verified = 1
                        JOIN role r ON r.id = rl.role_id AND r.title = 'Enabler' WHERE {ACTIVE}
                        AND NOT EXISTS (SELECT 1 FROM user_role_link x JOIN role xr ON xr.id = x.role_id
                                        WHERE x.user_id = u.id AND xr.title IN ('Admins', 'Mentor', 'Campus Lead'))
                        GROUP BY u.id, u.muid ORDER BY u.id DESC""", seed)
    # The IG lead answers the IG invite, so the link must be held (verified, active, not revoked): with an inactive
    # one both servers refuse and the accept is never exercised.
    iglead = one(db, f"""SELECT u.id, u.muid, ig.id FROM user u JOIN user_role_link rl ON rl.user_id = u.id
                         AND rl.verified = 1 AND rl.is_active = 1 AND rl.revoked_at IS NULL
                         JOIN role r ON r.id = rl.role_id JOIN interest_group ig ON CONCAT(ig.code, ' IGLead') = r.title
                         WHERE {ACTIVE} ORDER BY u.id""", seed)
    company = one(db, """SELECT c.org_id, u.id, u.muid FROM company c JOIN user u ON u.id = c.company_user_id
                         WHERE c.status = 'verified' AND c.deleted_at IS NULL AND c.org_id IS NOT NULL ORDER BY c.id""", seed)
    cl = one_college_cl(db, seed)
    far = sql(db, """SELECT id FROM organization WHERE org_type = 'College' AND id NOT IN (%s, %s, %s)
                     ORDER BY id LIMIT 2""", cl[2], learner[2], stranger[2])
    other_company = sql(db, "SELECT org_id FROM company WHERE org_id IS NOT NULL AND org_id <> %s ORDER BY id LIMIT 1",
                        company[0])[0][0]
    return {"owner": owner, "learner": learner, "stranger": stranger, "co1": co1, "co2": co2, "admin": admin(db),
            "cl": cl, "mentor": ig_mentor(db, seed, 1), "mentor_off": ig_mentor(db, seed, 0), "iglead": iglead,
            "co_owner": company[1:], "company": company[0], "other_company": other_company, "far": far[0][0],
            "far2": far[1][0], "any_ig": sql(db, "SELECT id FROM interest_group ORDER BY id LIMIT 1")[0][0],
            "event_type": sql(db, "SELECT id FROM task_type WHERE title = 'Event'")[0][0],
            "ids": {k: fixed(seed, "ev", k) for k in KEYS + ("co1_link", "inv_ig", "inv_campus", "inv_company",
                                                              "t_edit", "t_del", "t_logged", "kal", "far_link")}}


def event_rows(fx: dict, seed: int) -> list[tuple]:
    """(key, status, organiser_type, scope, scope_org, organiser_org, organiser_ig, creator, extra columns)."""
    o, cl, college = fx["owner"][0], fx["cl"][0], fx["cl"][2]
    return [("draft", "draft", "admin", "global", None, None, None, o, {}),
            ("pub", "published", "admin", "global", None, None, None, o,
             {"registration_url": "https://mulearn.org/register", "min_karma": "0"}),
            ("edit_pub", "published", "admin", "global", None, None, None, o, {}),
            ("admin_ok", "pending_approval", "admin", "global", None, None, None, o, {}),
            ("admin_rej", "pending_approval", "admin", "global", None, None, None, o, {}),
            ("feature", "published", "admin", "global", None, None, None, o, {}),
            ("mentor_ok", "pending_mentor_approval", "global_ig", "global", None, None, fx["mentor"][2], o, {}),
            ("mentor_off", "pending_mentor_approval", "global_ig", "global", None, None, fx["mentor_off"][2], o, {}),
            ("mentor_campus", "pending_mentor_approval", "campus", "campus", college, college, None, o, {}),
            ("mentor_rej", "pending_mentor_approval", "global_ig", "global", None, None, fx["mentor"][2], o, {}),
            ("campus_ok", "pending_campus_approval", "campus", "campus", college, college, None, o, {}),
            ("campus_loose", "pending_campus_approval", "campus", "campus", fx["far"], fx["far"], None, o, {}),
            ("campus_self", "pending_campus_approval", "campus", "campus", college, college, None, cl, {}),
            ("campus_rej", "pending_campus_approval", "campus", "campus", college, college, None, o, {}),
            ("company_ok", "pending_mentor_approval", "company", "global", None, fx["company"], None, o, {}),
            ("company_self", "pending_mentor_approval", "company", "global", None, fx["company"], None,
             fx["co_owner"][0], {}),
            ("company_rej", "pending_mentor_approval", "company", "global", None, fx["company"], None, o, {}),
            ("karma", "published", "admin", "global", None, None, None, o,
             {"min_karma": "1000000000", "registration_url": "https://mulearn.org/karma-gated"}),
            ("ended", "published", "admin", "global", None, None, None, o,
             {"start_datetime": at(days=-3), "end_datetime": at(days=-2)}),
            ("hidden", "published", "campus", "campus", fx["far2"], fx["far2"], None, o, {})]


def setup_events(args, fx: dict, seed: int) -> None:
    t, ids = mark(seed), fx["ids"]
    for key, status, org_type, scope, scope_org, org_org, org_ig, creator, extra in event_rows(fx, seed):
        cols = {"id": ids[key], "name": f"{t} {key}", "title": f"{t} {key} event", "slug": f"{slug(seed)}{key}",
                "description": "parity event", "status": status, "start_datetime": at(days=10),
                "end_datetime": at(days=10, hours=3), "venue_type": "online",
                "venue_online_link": "https://meet.google.com/abc-defg-hij", "scope": scope, "scope_org_id": scope_org,
                "organiser_type": org_type, "organiser_org_id": org_org, "organiser_ig_id": org_ig,
                "event_type": "workshop", "event_scope": "coder", "created_by": creator, "updated_by": creator,
                "created_at": at(days=-1), "updated_at": at(days=-1), **extra}
        names = ", ".join(cols)
        marks = ", ".join("NULL" if v is None else "%s" for v in cols.values())
        both(args, f"INSERT INTO events ({names}) VALUES ({marks})", *[v for v in cols.values() if v is not None])
    o, pub = fx["owner"][0], ids["pub"]
    for key, kind, entity, status in (("co1_link", "co_owner", fx["co1"][0], "accepted"),
                                      ("inv_ig", "collab_ig", fx["iglead"][2], "pending"),
                                      ("inv_campus", "collab_campus", fx["cl"][2], "pending"),
                                      ("inv_company", "collab_company", fx["company"], "pending")):
        both(args, f"""INSERT INTO events_connection (id, event_id, entity_type, entity_id, invite_status, role_label,
                       created_by, updated_by, created_at, updated_at) VALUES (%s, %s, %s, %s, %s, 'Partner', %s, %s,
                       '{at(days=-1)}', '{at(days=-1)}')""", ids[key], pub, kind, entity, status, o, o)
    for key in ("t_edit", "t_del", "t_logged"):
        both(args, f"""INSERT INTO task_list (id, hashtag, title, description, karma, type_id, active, event_id,
                       approval_status, status, created_by, updated_by, created_at, updated_at)
                       VALUES (%s, %s, %s, 'parity task', 50, %s, 1, %s, 'approved', 'published', %s, %s,
                       '{at(days=-1)}', '{at(days=-1)}')""",
             ids[key], f"#{slug(seed)}{key.replace('_', '-')}", f"{t} {key}", fx["event_type"], pub, o, o)
    both(args, f"""INSERT INTO karma_activity_log (id, user_id, karma, task_id, peer_approved, appraiser_approved,
                   updated_by, updated_at, created_by, created_at) VALUES (%s, %s, 50, %s, 1, 1, %s, '{at(days=-1)}',
                   %s, '{at(days=-1)}')""", ids["kal"], fx["learner"][0], ids["t_logged"], o, o)
    both(args, f"""INSERT INTO user_organization_link (id, user_id, org_id, verified, created_by, created_at)
                   VALUES (%s, %s, %s, 0, %s, '{at(days=-1)}')""", ids["far_link"], fx["cl"][0], fx["far"], fx["cl"][0])


def event_manage_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "ev:", E, fx, seed, check=("ev",))
    t, i = mark(seed), fx["ids"]
    pub, m = i["pub"], f"manage/{i['pub']}/"
    body = {"title": f"{t} created event", "description": "parity", "start_datetime": iso(days=20),
            "end_datetime": iso(days=20, hours=2), "venue_type": "online",
            "venue_online_link": "https://meet.google.com/abc-defg-hij", "scope": "global", "organiser_type": "admin",
            "event_scope": "coder", "event_type": "workshop"}
    add("w create", "POST", "manage/", "owner", body, mask=NEW)
    add("w create featured", "POST", "manage/", "owner", {**body, "title": f"{t} featured event", "is_featured": True},
        mask=NEW)
    add("w create as ig", "POST", "manage/", "owner", {**body, "title": f"{t} ig claim event",
                                                       "organiser_type": "global_ig", "organiser_ig": fx["any_ig"]},
        mask=NEW)
    add("w create bad dates", "POST", "manage/", "owner", {**body, "end_datetime": iso(days=19)})
    add("w create no event_scope", "POST", "manage/", "owner", {k: v for k, v in body.items() if k != "event_scope"})
    add("w create bad link", "POST", "manage/", "owner", {**body, "registration_url": "javascript:alert(1)"})
    add("w create learner", "POST", "manage/", "learner", body)
    add("w manage owner", "GET", "manage/", "owner")
    d = f"manage/{i['draft']}/"
    add("w manage-detail draft", "GET", d, "owner")
    add("w put draft", "PUT", d, "owner", {**body, "title": f"{t} draft edited"}, mask=NEW)
    add("w patch draft", "PATCH", d, "owner", {"description": "patched"}, mask=NEW)
    add("w patch featured", "PATCH", d, "owner", {"is_featured": True}, mask=NEW)
    add("w patch bad dates", "PATCH", d, "owner", {"end_datetime": iso(days=1)})
    add("w patch stranger", "PATCH", d, "stranger", {"title": "hijack"})
    add("w publish draft", "POST", f"{d}publish/", "owner")
    add("w publish again", "POST", f"{d}publish/", "owner")
    add("w publish published", "POST", f"{m}publish/", "owner")
    add("w patch published title", "PATCH", f"manage/{i['edit_pub']}/", "owner", {"title": f"{t} retitled event"},
        mask=NEW)

    add("w detail pub learner", "GET", f"{pub}/", "learner")
    add("w detail karma learner", "GET", f"{i['karma']}/", "learner")
    add("w detail campus_ok cl", "GET", f"{i['campus_ok']}/", "cl")
    for key, who, again in (("pub", "learner", ""), ("pub", "learner", " again"), ("karma", "learner", ""),
                            ("ended", "learner", ""), ("hidden", "learner", ""), ("draft", "stranger", "")):
        add(f"w interest {key} {who}{again}", "POST", f"{i[key]}/interest/", who)
    add("w uninterest pub", "DELETE", f"{pub}/interest/", "learner")
    add("w uninterest pub again", "DELETE", f"{pub}/interest/", "learner")
    add("w uninterest feature", "DELETE", f"{i['feature']}/interest/", "stranger")

    add("w co-owners", "GET", f"{m}co-owners/", "owner")
    for name, who, user in (("add", "owner", fx["co2"][0]), ("again", "owner", fx["co2"][0]),
                            ("creator", "owner", fx["owner"][0]), ("unknown", "owner", fixed(seed, "ev", "nobody")),
                            ("stranger", "stranger", fx["stranger"][0])):
        add(f"w co-owner {name}", "POST", f"{m}co-owners/", who, {"user_id": user}, mask=NEW)
    add("w co-owner remove", "DELETE", f"{m}co-owners/{i['co1_link']}/", "owner")
    add("w co-owner remove unknown", "DELETE", f"{m}co-owners/{fixed(seed, 'ev', 'nope')}/", "owner")

    c = f"{m}collaborators/"
    add("w collaborators", "GET", c, "owner")
    for name, kind, entity, label in (("campus", "collab_campus", fx["learner"][2], "Venue"),
                                      ("campus again", "collab_campus", fx["learner"][2], "Venue"),
                                      ("unknown entity", "collab_ig", fixed(seed, "ev", "no-ig"), "Host"),
                                      ("long label", "collab_company", fx["other_company"], "x" * 150),
                                      ("bad type", "collab_partner", fx["learner"][2], "Host")):
        add(f"w collab {name}", "POST", c, "owner", {"entity_type": kind, "entity_id": entity, "role_label": label},
            mask=NEW)
    add("w collab stranger", "POST", c, "stranger", {"entity_type": "collab_ig", "entity_id": fx["any_ig"]})
    add("w my-invites cl", "GET", "my-invites/", "cl")
    add("w my-invites iglead", "GET", "my-invites/", "iglead")
    add("w collab accept stranger", "POST", f"{c}{i['inv_ig']}/accept/", "stranger")
    add("w collab accept iglead", "POST", f"{c}{i['inv_ig']}/accept/", "iglead", mask=NEW)
    add("w collab reject long", "POST", f"{c}{i['inv_campus']}/reject/", "cl", {"reason": "y" * 600})
    add("w collab reject", "POST", f"{c}{i['inv_campus']}/reject/", "cl", {"reason": "busy that week"}, mask=NEW)
    add("w collab remove", "DELETE", f"{c}{i['inv_company']}/", "owner")

    tk = f"{m}tasks/"
    task = {"hashtag": f"#{slug(seed)}new-task", "title": f"{t} new task", "description": "event task", "karma": 20,
            "type": fx["event_type"]}
    add("w tasks", "GET", tk, "owner")
    add("w tasks meta", "GET", f"{tk}meta/", "owner")
    add("w task create", "POST", tk, "owner", task, mask=NEW)
    add("w task create dup hashtag", "POST", tk, "owner", {**task, "title": f"{t} dup task"}, mask=NEW)
    add("w task create stranger", "POST", tk, "stranger", {**task, "hashtag": f"#{slug(seed)}x"})
    add("w task detail", "GET", f"{tk}{i['t_edit']}/", "owner")
    add("w task patch karma", "PATCH", f"{tk}{i['t_edit']}/", "owner", {"karma": 99})
    add("w task delete", "DELETE", f"{tk}{i['t_del']}/", "owner")
    add("w task delete logged", "DELETE", f"{tk}{i['t_logged']}/", "owner")
    add("w analytics", "GET", f"{m}analytics/", "owner")

    for name, who, path, data in (("admin approve", "admin", f"admin/{i['admin_ok']}/approve/", None),
                                  ("admin approve again", "admin", f"admin/{i['admin_ok']}/approve/", None),
                                  ("admin approve learner", "learner", f"admin/{i['admin_rej']}/approve/", None),
                                  ("admin reject", "admin", f"admin/{i['admin_rej']}/reject/", {"reason": "no"}),
                                  ("feature on", "admin", f"admin/{i['feature']}/feature/", {"is_featured": True}),
                                  ("feature string false", "admin", f"admin/{i['feature']}/feature/",
                                   {"is_featured": "false"}),
                                  ("feature toggle", "admin", f"admin/{i['feature']}/feature/", {}),
                                  ("mentor approve", "mentor", f"mentor/{i['mentor_ok']}/approve/", None),
                                  ("mentor approve deactivated", "mentor_off", f"mentor/{i['mentor_off']}/approve/", None),
                                  ("mentor reject", "mentor", f"mentor/{i['mentor_rej']}/reject/",
                                   {"reason": "not this term"}),
                                  ("mentor reject campus", "mentor", f"mentor/{i['mentor_campus']}/reject/",
                                   {"reason": "not mine"}),
                                  ("mentor approve learner", "learner", f"mentor/{i['mentor_off']}/approve/", None),
                                  ("campus approve", "cl", f"campus/{i['campus_ok']}/approve/", None),
                                  ("campus approve unverified", "cl", f"campus/{i['campus_loose']}/approve/", None),
                                  ("campus approve self", "cl", f"campus/{i['campus_self']}/approve/", None),
                                  ("campus reject", "cl", f"campus/{i['campus_rej']}/reject/", {"reason": "clash"}),
                                  ("campus approve learner", "learner", f"campus/{i['campus_rej']}/approve/", None),
                                  ("company approve", "co_owner", f"company/{i['company_ok']}/approve/", None),
                                  ("company approve self", "co_owner", f"company/{i['company_self']}/approve/", None),
                                  ("company reject", "co_owner", f"company/{i['company_rej']}/reject/", {"reason": "x"}),
                                  ("company approve stranger", "stranger", f"company/{i['company_rej']}/approve/", None)):
        add(f"w {name}", "POST" if "feature" not in name else "PATCH", path, who, data)
    add("w cancel", "DELETE", m, "owner")
    add("w cancel again", "DELETE", m, "owner")
    add("w cancel stranger", "DELETE", f"manage/{i['feature']}/", "stranger")
    reqs[-1]["after"] = lambda args: forget_events(args, fx, seed)
    return reqs


def forget_events(args, fx: dict, seed: int) -> None:
    """The seed's events and everything hanging off them, gone from both copies."""
    evs = f"SELECT id FROM events WHERE slug LIKE '{slug(seed)}%'"
    tasks = f"SELECT id FROM task_list WHERE event_id IN ({evs}) OR hashtag LIKE '#{slug(seed)}%'"
    for db in (args.dj_db, args.rs_db):
        sql(db, f"DELETE FROM karma_activity_log WHERE task_id IN ({tasks})")
        sql(db, f"DELETE FROM task_list WHERE id IN (SELECT id FROM ({tasks}) x)")
        for table in ("events_connection", "events_interest", "events_log"):
            sql(db, f"DELETE FROM {table} WHERE event_id IN ({evs})")
        for table in ("system_action_log", "notification", "broadcast_notification"):
            sql(db, f"DELETE FROM {table} WHERE entity_id IN ({evs})")
        sql(db, f"DELETE FROM events WHERE slug LIKE '{slug(seed)}%'")
        sql(db, "DELETE FROM user_organization_link WHERE id = %s", fx["ids"]["far_link"])


ROWS = """SELECT 'ev', e.slug, CONCAT_WS('|', e.status, e.is_featured, e.title, e.interest_count,
                 IF(e.deleted_at IS NULL, 'live', 'deleted'), IFNULL(e.description, '-'), IFNULL(e.category_id, '-'))
          FROM events e WHERE e.slug LIKE %s
          UNION ALL SELECT 'ec', e.slug, CONCAT_WS('|', c.entity_type, c.entity_id, IFNULL(c.invite_status, '-'),
                 IFNULL(c.role_label, '-'), IFNULL(c.rejection_reason, '-'), IF(c.responded_at IS NULL, '-', 'responded'))
          FROM events_connection c JOIN events e ON e.id = c.event_id WHERE e.slug LIKE %s
          UNION ALL SELECT 'ei', e.slug, i.user_id FROM events_interest i JOIN events e ON e.id = i.event_id
          WHERE e.slug LIKE %s
          UNION ALL SELECT 'el', e.slug, CAST(l.changed_fields AS CHAR) FROM events_log l JOIN events e ON e.id = l.event_id
          WHERE e.slug LIKE %s
          UNION ALL SELECT 'tl', t.hashtag, CONCAT_WS('|', t.title, IFNULL(t.karma, '-'), t.approval_status, t.active,
                 t.is_deleted, (SELECT COUNT(*) FROM karma_activity_log k WHERE k.task_id = t.id))
          FROM task_list t WHERE t.hashtag LIKE %s
          UNION ALL SELECT 'sal', e.slug, CONCAT_WS('|', s.action_type, s.actor_user_id, IFNULL(s.subject_user_id, '-'),
                 IFNULL(s.ig_id, '-'), s.entity_name, IFNULL(CAST(s.old_data AS CHAR), '-'),
                 IFNULL(CAST(s.new_data AS CHAR), '-'), IFNULL(s.remarks, '-')) FROM system_action_log s
          JOIN events e ON e.id = s.entity_id WHERE e.slug LIKE %s
          UNION ALL SELECT 'nt', e.slug, CONCAT_WS('|', n.user_id, n.type) FROM notification n
          JOIN events e ON e.id = n.entity_id WHERE e.slug LIKE %s
          UNION ALL SELECT 'bn', e.slug, CONCAT_WS('|', b.target_type, IFNULL(b.target_id, '-'), IFNULL(b.notif_type, '-'))
          FROM broadcast_notification b JOIN events e ON e.id = b.entity_id WHERE e.slug LIKE %s
          ORDER BY 1, 2, 3"""


def event_manage_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    like = f"{slug(meta['seed'])}%"
    return sql(db, ROWS, like, like, like, like, f"#{like}", like, like, like)
