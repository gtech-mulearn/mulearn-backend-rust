"""Wave 4b `cx:`: companies part 2 (discovery E §3.6-§3.12, ops #44-#83) under `/api/v1/dashboard/company/`: the
talent directory and shortlist, analytics, feedback and the impact report, collaborations, IG sponsorship, event
templates, company tasks and task templates. Write requests are in `companies_more_writes`.

Reads use the seed: a verified company's owner, an active, an inactive and a pending-application COMPANY_MENTOR grant
holder (one company grant each), the pending company's owner, a Campus Lead, an IG lead, the Admin and a learner.
`setup_cx` adds, in both copies with fixed ids and names `W4B<seed> cx ...`: company `alpha` (owner, an accepted and
a pending co-admin, an active and an inactive company mentor, seven collaboration posts to answer or withdraw, three
tasks, an event and a task template, a closed job with a selected applicant and two completed company sessions for
feedback), `beta` (posts collaborations up to the cap of 5 and holds 5 pending tasks: the task cap), `gamma` (the
refused posts), a campus whose lead joined it last (Rust's lead campus is the newest College link) with a rival
Campus Lead who joined it first (W4-COM-16) and a plain member, and an `<IG> IGLead` link. IG sponsorship uses a seed
IG; the area's last request puts its sponsor columns (and those of the IG a seed company sponsors) back in both
copies and removes everything else the seed made.
"""

from __future__ import annotations

from ..core import sql
from .b_common import (ACTIVE, WHEN, adder, admin, broken, co_admin, company, fixed, forget, insert, mark, mentor,
                       nth, org, people, role, slug)

CX = "/api/v1/dashboard/company/"
LATER, EARLY = "2026-12-24 09:00:00", "2020-01-01 09:00:00"  # after and before every seed membership
LEAD_CODES = ("AI", "CLOUD", "WEB")  # IGs with an `<code> IGLead` role
NAMES = ("owner", "coadmin", "mentor", "idle", "pend", "owner2", "lead", "rival", "outsider", "fan", "learner",
         "iglead", "owner3")
# alpha's posts: key -> (collab type, status, target)
COLLABS = {"cp": ("EVENT_COHOST", "PENDING", "campus"), "cd": ("EVENT_COHOST", "PENDING", "campus"),
           "cr": ("CAMPUS_PARTNERSHIP", "PENDING", "campus"), "ci": ("IG_SPONSORSHIP", "PENDING", "ig"),
           "co": ("MENTORSHIP_EXCHANGE", "OPEN", None), "co2": ("CAMPUS_PARTNERSHIP", "OPEN", None),
           "cw": ("EVENT_COHOST", "OPEN", None)}
TASKS = {"put": "rejected", "patch": "approved", "del": "approved"}  # alpha's; beta holds CAP pending ones
CAP = 5
KEYS = ("org-alpha", "org-beta", "org-gamma", "org-campus", "college-campus", "cal-coadmin", "cal-pend", "um-mentor",
        "app-mentor", "grant-mentor-0", "role-mentor-mentor", "um-idle", "app-idle", "grant-idle-0", "role-mentor-idle",
        "uol-lead", "uol-rival", "uol-outsider", "role-lead", "role-rival", "role-iglead", "event-template",
        "task-template", "job", "application", "session-1", "session-2", "mentee-1", "mentee-2",
        *COLLABS, *(f"task-{k}" for k in TASKS), *(f"task-cap{n}" for n in range(CAP)))

COMPANIES = """SELECT c.id, u.id, u.muid, c.org_id FROM company c JOIN user u ON u.id = c.company_user_id
               WHERE c.status = 'verified' AND c.deleted_at IS NULL AND c.org_id IS NOT NULL ORDER BY c.id"""
GRANTS = f"""SELECT u.id, u.muid, g.scope_id, m.is_active, a.status FROM mentor_scope_grant g
             JOIN mentor_application a ON a.id = g.application_id JOIN user u ON u.id = a.user_id
             JOIN user_mentor m ON m.user_id = u.id
             JOIN company c ON c.org_id = g.scope_id AND c.status = 'verified'
             WHERE g.scope_type = 'COMPANY_MENTOR' AND g.is_active = 1 AND {ACTIVE}
               AND NOT EXISTS (SELECT 1 FROM company o WHERE o.company_user_id = u.id)
               AND (SELECT COUNT(*) FROM mentor_scope_grant g2 JOIN mentor_application a2 ON a2.id = g2.application_id
                    WHERE a2.user_id = u.id AND g2.scope_type = 'COMPANY_MENTOR' AND g2.is_active = 1) = 1
             ORDER BY u.id"""
HOLDERS = f"""SELECT u.id, u.muid FROM user_role_link rl JOIN role r ON r.id = rl.role_id JOIN user u ON u.id = rl.user_id
              WHERE rl.verified = 1 AND {ACTIVE} AND {{where}} ORDER BY u.id"""
SPONSORED = """SELECT ig.id, c.id, u.id, u.muid FROM interest_group ig JOIN company c ON c.id = ig.sponsor_company_id
               JOIN user u ON u.id = c.company_user_id WHERE ig.sponsor_status = 'approved' ORDER BY ig.id"""
FREE_IGS = """SELECT id, name FROM interest_group WHERE status = 'active' AND sponsor_company_id IS NULL
              AND code NOT IN ('AI', 'CLOUD', 'WEB') ORDER BY id"""
PUBLIC = f"""SELECT u.id FROM user u JOIN user_settings s ON s.user_id = u.id
             WHERE s.is_public = {{public}} AND {ACTIVE} ORDER BY u.id DESC LIMIT {{n}} OFFSET {{off}}"""


def cx_read_fixtures(db: str, seed: int) -> dict:
    cos = sql(db, COMPANIES)
    co = nth(cos, seed)
    grants = sql(db, GRANTS)
    ok = [g for g in grants if g[3] == "1" and g[4] == "APPROVED"]
    learner, second = people(db, "cx", seed, 2)
    sponsored = nth(sql(db, SPONSORED), seed)
    igs = [i for i in sql(db, "SELECT id, name FROM interest_group WHERE status = 'active' ORDER BY id")
           if i[1].isascii()]
    pick = lambda q, off=0: nth(sql(db, q), seed, off)[0]  # noqa: E731
    return {"owner": co[1:3], "company": co[0], "org": co[3],
            "mentor": nth([g for g in ok if g[2] == co[3]] or ok, seed)[:2],
            "idle": nth([g for g in grants if g[3] == "0" and g[4] == "APPROVED"], seed)[:2],
            "pgrant": nth([g for g in grants if g[4] == "PENDING"], seed)[:2],
            "learner": learner, "second": second, "admin": admin(db),
            "pending_owner": nth(sql(db, """SELECT u.id, u.muid FROM company c JOIN user u ON u.id = c.company_user_id
                                            WHERE c.status <> 'verified' ORDER BY c.id"""), seed),
            "iglead": nth(sql(db, HOLDERS.format(where="r.title IN ('AI IGLead', 'CLOUD IGLead', 'WEB IGLead')")),
                          seed),
            "lead": nth(sql(db, HOLDERS.format(where="r.title = 'Campus Lead'")), seed),
            "sponsor": sponsored[2:4], "sponsored_ig": sponsored[0],
            "nonsponsor": nth([c for c in cos if c[0] != sponsored[1]], seed)[1:3],
            "free_ig": nth(sql(db, FREE_IGS), seed)[0], "ig_word": nth(igs, seed)[1].split()[0],
            "ig_ids": ",".join(i[0] for i in (nth(igs, seed), nth(igs, seed, 3))),
            "college": sql(db, "SELECT title FROM organization WHERE id = %s", learner[2])[0][0],
            "campus": learner[2],
            "district": pick("""SELECT o.district_id FROM user_organization_link l JOIN organization o ON o.id = l.org_id
                                WHERE o.district_id IS NOT NULL GROUP BY o.district_id ORDER BY COUNT(*) DESC, 1"""),
            "skill": pick("SELECT id FROM skill ORDER BY id"), "achievement": pick("SELECT id FROM achievement ORDER BY id"),
            "task": pick("SELECT task_id FROM karma_activity_log GROUP BY task_id ORDER BY COUNT(*) DESC, 1 LIMIT 5"),
            "name_word": pick(f"""SELECT SUBSTRING_INDEX(u.full_name, ' ', -1) FROM user u
                                  JOIN user_settings s ON s.user_id = u.id AND s.is_public = 1
                                  WHERE {ACTIVE} AND u.full_name REGEXP '^[A-Za-z ]+$' ORDER BY u.id LIMIT 5"""),
            "domain": pick("""SELECT SUBSTRING_INDEX(u.email, '@', -1) FROM user u JOIN user_settings s ON s.user_id = u.id
                              AND s.is_public = 1 ORDER BY u.id LIMIT 5""")}


def cx_read_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "cx:", CX, fx, seed)
    d = "mulearners/"
    add("r dir anon", "GET", d)
    for who in ("learner", "admin", "pending_owner", "owner", "mentor", "idle", "pgrant"):  # idle: W4-COM-24
        add(f"r dir {who}", "GET", d, who)
    queries = {"page 2": "perPage=10&pageIndex=2", "search": f"search={fx['name_word']}", "sort karma": "sortBy=-karma",
               "sort name": "sortBy=full_name&perPage=5", "karma range": "min_karma=50&max_karma=5000",
               "level": f"level={seed + 1}", "college": f"college={fx['college']}",
               "department": f"department=Department {seed}", "graduation": f"graduation_year={2024 + 2 * seed}",
               "ig": f"ig={fx['ig_word']}", "skill": f"skill={fx['skill']}",
               "achievement": f"achievement={fx['achievement']}", "task": f"task={fx['task']}",
               "combined": f"college={fx['college']}&min_karma=10&sortBy=-created_at&perPage=5",
               "bad karma": "max_karma=lots",  # W4-COM-7
               "email search": f"search={fx['domain']}"}  # W4-COM-25
    for name, q in queries.items():
        add(f"r dir {name}", "GET", f"{d}?{q}", "owner")
    s = f"{d}shortlist/"
    for who in ("owner", "mentor", "learner"):
        add(f"r shortlist {who}", "GET", s, who)
    u = fx["learner"][0]
    broken(add, (("DELETE", s, "mulearners/shortlist/"), ("GET", f"{s}{u}/", "mulearners/shortlist/<user_id>/"),
                 ("POST", f"{s}{u}/", "mulearners/shortlist/<user_id>/")), "owner")  # W4-COM-1
    analytics_reads(add, fx, seed)
    f = "feedback/list/"
    add("r feedback", "GET", f, "owner")
    add("r feedback filter", "GET", f"{f}?interaction_type=SESSION&sortBy=-rating", "mentor")
    add("r feedback page 2", "GET", f"{f}?perPage=5&pageIndex=2&search=good", "owner")
    add("r feedback learner", "GET", f, "learner")
    for who in ("owner", "idle", "learner"):
        add(f"r impact {who}", "GET", "impact-report/", who)
    c = "collaborations/"
    for who in ("owner", "mentor", "learner"):
        add(f"r collabs {who}", "GET", c, who)
    add("r collabs page 2", "GET", f"{c}?perPage=5&pageIndex=2&sortBy=-created_at&search=a", "owner")
    add("r discover", "GET", f"{c}discover/", "learner")
    add("r discover filter", "GET", f"{c}discover/?collab_type=EVENT_COHOST&search=Company&sortBy=-created_at", "second")
    add("r discover anon", "GET", f"{c}discover/")
    for who in ("lead", "iglead", "learner"):
        add(f"r incoming {who}", "GET", f"{c}incoming/", who)
    g = "ig-sponsorship/"
    for who in ("admin", "owner", "learner"):
        add(f"r sponsor pending {who}", "GET", f"{g}pending/", who)
    for name, ig, who in (("sponsor", fx["sponsored_ig"], "sponsor"), ("not sponsor", fx["sponsored_ig"], "nonsponsor"),
                          ("unsponsored", fx["free_ig"], "sponsor"), ("mentor", fx["sponsored_ig"], "mentor")):
        add(f"r metrics {name}", "GET", f"{g}{ig}/metrics/", who)
    for who in ("owner", "mentor", "learner"):
        add(f"r event templates {who}", "GET", "events/templates/", who)
    add("r tasks", "GET", "tasks/", "owner")
    add("r tasks filter", "GET", "tasks/?approval_status=pending", "mentor")
    add("r tasks search", "GET", "tasks/?search=a&sortBy=-created_at&perPage=5&pageIndex=2", "owner")
    for who in ("idle", "learner"):
        add(f"r tasks {who}", "GET", "tasks/", who)
    add("r task unknown", "GET", f"tasks/{fixed(seed, 'cx', 'no-task')}/", "owner")
    for who in ("owner", "learner"):
        add(f"r task templates {who}", "GET", "tasks/templates/", who)
    return reqs


def analytics_reads(add, fx: dict, seed: int) -> None:
    talent = (f"karma_min=10&karma_max=100000&level_order_min=2&interested_in_work=true&interested_in_gig_work=1"
              f"&ig_ids={fx['ig_ids']}&district_id={fx['district']}")
    h = "home-summary/"
    for name, q, who in (("", "", "owner"), (" 7d", "?period=7d", "owner"), (" 90d", "?period=90d", "mentor"),
                         (" bad period", "?period=1y", "owner"),  # W4-COM-15: echoed
                         (" talent", f"?{talent}", "owner"), (" bad karma", "?karma_min=lots", "owner"),  # W4-COM-7
                         (" idle", "", "idle"), (" learner", "", "learner"), (" anon", "", None)):
        add(f"r home{name}", "GET", h + q, who)
    for name, path in (("gigs", "analytics/gigs/"), ("task stats", "analytics/tasks/"), ("campus", "analytics/campus/"),
                       ("talent", "talent-pool/analytics/"), ("insights", "talent-pool/insights/")):
        add(f"r {name}", "GET", path, "owner")
        add(f"r {name} learner", "GET", path, "learner")
    add("r gigs anon", "GET", "analytics/gigs/")
    add("r talent filters", "GET", f"talent-pool/analytics/?{talent}", "mentor")
    add("r talent bad level", "GET", "talent-pool/analytics/?level_order_min=high", "owner")
    add("r insights filters", "GET", f"talent-pool/insights/?{talent}", "owner")
    add("r insights csv", "GET", "talent-pool/insights/?export=csv", "owner")
    t = "analytics/campus/trend/"
    for name, q, who in (("no campus", "", "owner"), ("unknown", f"?campus_id={fixed(seed, 'cx', 'nowhere')}", "owner"),
                         ("company org", f"?campus_id={fx['org']}", "owner"), ("", f"?campus_id={fx['campus']}", "owner"),
                         ("2", f"?campus_id={fx['campus']}&quarters=2", "mentor"),
                         ("50", f"?campus_id={fx['campus']}&quarters=50", "owner"),  # W4-COM-7: 1..20
                         ("bad quarters", f"?campus_id={fx['campus']}&quarters=many", "owner"),
                         ("learner", f"?campus_id={fx['campus']}", "learner")):
        add(f"r trend {name}".rstrip(), "GET", t + q, who)


def cx_write_fixtures(db: str, seed: int) -> dict:
    p = people(db, "cx", seed, 2 + len(NAMES))[2:]
    code = nth(LEAD_CODES, seed)
    free, sponsored = nth(sql(db, FREE_IGS), seed), nth(sql(db, SPONSORED), seed)
    ids = {k: fixed(seed, "cx", k) for k in KEYS}
    return {**dict(zip(NAMES, p)), "admin": admin(db), "ig_code": code, "ig": free[0], "taken_ig": sponsored[0],
            "lead_ig": sql(db, "SELECT id FROM interest_group WHERE code = %s", code)[0][0],
            "snap": sql(db, """SELECT id, sponsor_company_id, sponsor_status, updated_by, updated_at FROM interest_group
                               WHERE id IN (%s, %s)""", free[0], sponsored[0]),
            "public": [r[0] for r in sql(db, PUBLIC.format(public=1, n=4, off=4 * seed))],
            "private": sql(db, PUBLIC.format(public=0, n=1, off=seed))[0][0],
            "general": sql(db, "SELECT id FROM task_type WHERE title = 'General'")[0][0],
            "event_type": sql(db, "SELECT id FROM task_type WHERE title = 'Event'")[0][0], "ids": ids,
            "companies": {k: fixed(seed, "cx", f"company-{k}") for k in ("alpha", "beta", "gamma")},
            "campus": ids["org-campus"]}


def setup_cx(args, fx: dict, seed: int) -> None:
    s, by, own, ids = seed, fx["admin"][0], fx["owner"][0], fx["ids"]
    orgs = {k: org(args, s, "cx", k, "College" if k == "campus" else "Company", by)["id"]
            for k in ("alpha", "beta", "gamma", "campus")}
    cos = {k: company(args, s, "cx", k, fx[w][0], orgs[k])["id"]
           for k, w in (("alpha", "owner"), ("beta", "owner2"), ("gamma", "owner3"))}
    co_admin(args, s, "cx", "coadmin", cos["alpha"], fx["coadmin"][0], own)
    co_admin(args, s, "cx", "pend", cos["alpha"], fx["pend"][0], own, status="Pending")
    mentor(args, s, "cx", "mentor", fx["mentor"][0], "COMPANY_MENTOR", by, scope=orgs["alpha"])
    mentor(args, s, "cx", "idle", fx["idle"][0], "COMPANY_MENTOR", by, scope=orgs["alpha"], active=0)
    for key, when in (("lead", LATER), ("rival", EARLY), ("outsider", WHEN)):
        insert(args, "user_organization_link", {"id": ids[f"uol-{key}"], "user_id": fx[key][0], "org_id": orgs["campus"],
                                                "verified": 1, "created_by": fx[key][0], "created_at": when})
    role(args, s, "cx", "lead", fx["lead"][0], "Campus Lead")
    role(args, s, "cx", "rival", fx["rival"][0], "Campus Lead")
    role(args, s, "cx", "iglead", fx["iglead"][0], f"{fx['ig_code']} IGLead")
    targets = {"campus": ("CAMPUS", orgs["campus"]), "ig": ("IG", fx["lead_ig"]), None: (None, None)}
    for key, (kind, status, target) in COLLABS.items():
        tt, tid = targets[target]
        insert(args, "company_collaboration", {"id": ids[key], "company_id": cos["alpha"], "collab_type": kind,
                                               "title": f"{mark(s)} cx {key} post", "description": "A parity post.",
                                               "target_type": tt, "target_org_id": tid, "status": status,
                                               "created_by": own, "updated_by": own, "created_at": WHEN,
                                               "updated_at": WHEN})
    tasks = [(k, cos["alpha"], st, own) for k, st in TASKS.items()]
    tasks += [(f"cap{n}", cos["beta"], "pending", fx["owner2"][0]) for n in range(CAP)]
    for key, cid, status, who in tasks:
        insert(args, "task_list", {"id": ids[f"task-{key}"], "hashtag": f"#{slug(s)}cx-{key}", "karma": 20,
                                   "title": f"{mark(s)} cx task {key}", "description": "A parity company task.",
                                   "type_id": fx["general"], "active": int(status == "approved"),
                                   "approval_status": status, "requested_by": who, "requested_at": WHEN,
                                   "submitted_by_company_id": cid, "created_by": who, "updated_by": who,
                                   "created_at": WHEN, "updated_at": WHEN})
    insert(args, "company_event_template", {"id": ids["event-template"], "company_id": cos["alpha"],
                                            "title": f"{mark(s)} cx event template", "event_type": "workshop",
                                            "default_duration_minutes": 60, "created_by": own, "created_at": WHEN,
                                            "updated_at": WHEN})
    insert(args, "company_task_template", {"id": ids["task-template"], "company_id": cos["alpha"],
                                           "title": f"{mark(s)} cx task template", "hashtag_prefix": f"#{slug(s)}cx-t",
                                           "karma": 30, "type_id": fx["general"], "created_by": own,
                                           "created_at": WHEN, "updated_at": WHEN})
    insert(args, "company_jobs", {"id": ids["job"], "company_id": cos["alpha"], "title": f"{mark(s)} cx closed job",
                                  "job_type": "Full-Time", "status": "Closed", "is_deleted": 0, "created_by": own,
                                  "created_at": WHEN, "updated_at": WHEN})
    insert(args, "user_job_application", {"id": ids["application"], "job_id": ids["job"], "user_id": fx["fan"][0],
                                          "status": "Selected", "applied_at": WHEN, "updated_at": WHEN})
    for n in (1, 2):
        insert(args, "mentorship_session", {"id": ids[f"session-{n}"], "entity_id": orgs["alpha"],
                                            "title": f"{mark(s)} cx session {n}", "starts_at": "2026-12-01 10:00:00",
                                            "ends_at": "2026-12-01 11:00:00", "status": "COMPLETED",
                                            "session_type": "company_session", "is_deleted": 0,
                                            "created_by": fx["mentor"][0], "created_at": WHEN,
                                            "updated_by": fx["mentor"][0], "updated_at": WHEN})
        insert(args, "mentorship_session_user_link", {"id": ids[f"mentee-{n}"], "session_id": ids[f"session-{n}"],
                                                      "user_id": fx["fan"][0], "participant_role": "MENTEE",
                                                      "created_at": WHEN})


ROWS = """SELECT 'shortlist', company_id, user_id, COALESCE(note, '-'), created_by FROM company_talent_shortlist
            WHERE company_id IN ({cos})
          UNION ALL SELECT 'feedback', company_id, CONCAT_WS('/', interaction_type, entity_id, rating),
            LEFT(COALESCE(comment, '-'), 40), submitted_by FROM company_feedback WHERE company_id IN ({cos})
          UNION ALL SELECT 'collab', company_id, CONCAT_WS('/', collab_type, status, COALESCE(target_type, '-'),
            COALESCE(target_org_id, '-')), LEFT(title, 60), CONCAT_WS('/', COALESCE(responded_by, '-'),
            COALESCE(rejection_reason, '-'), created_by, updated_by) FROM company_collaboration WHERE company_id IN ({cos})
          UNION ALL SELECT 'event template', company_id, CONCAT_WS('/', COALESCE(event_type, '-'),
            COALESCE(default_duration_minutes, '-'), LEFT(COALESCE(description, '-'), 30)), LEFT(title, 60), created_by
            FROM company_event_template WHERE company_id IN ({cos})
          UNION ALL SELECT 'task template', company_id, CONCAT_WS('/', COALESCE(hashtag_prefix, '-'),
            COALESCE(karma, '-'), COALESCE(type_id, '-')), LEFT(title, 60), created_by FROM company_task_template
            WHERE company_id IN ({cos})
          UNION ALL SELECT 'task', COALESCE(submitted_by_company_id, '-'), CONCAT_WS('/', hashtag, karma, usage_count,
            approval_status, active, is_deleted, COALESCE(deleted_by, '-'), COALESCE(rejection_reason, '-'),
            COALESCE(level_id, '-'), type_id, COALESCE(ig_id, '-')), title, CONCAT_WS('/', COALESCE(requested_by, '-'),
            updated_by, LEFT(COALESCE(description, '-'), 30)) FROM task_list
            WHERE submitted_by_company_id IN ({cos}) OR hashtag LIKE '{tag}%'
          UNION ALL SELECT 'company', id, COALESCE(publish_impact_report, '-'), COALESCE(updated_by, '-'), status
            FROM company WHERE id IN ({cos})
          UNION ALL SELECT 'ig', id, COALESCE(sponsor_company_id, '-'), COALESCE(sponsor_status, '-'), updated_by
            FROM interest_group WHERE id IN ({igs})
          UNION ALL SELECT 'notification', user_id, title, LEFT(description, 80), COALESCE(entity_type, '-')
            FROM notification WHERE description LIKE '%{mark} cx %' OR (user_id = '{owner}' AND title LIKE 'IG Sponsorship %')
          ORDER BY 1, 2, 3, 4, 5"""


def quoted(values) -> str:
    return ", ".join(f"'{v}'" for v in values)


def cx_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    fx, s = meta["fx"], meta["seed"]
    return sql(db, ROWS.format(cos=quoted(fx["companies"].values()), igs=quoted((fx["ig"], fx["taken_ig"])),
                               tag=f"#{slug(s)}cx-", mark=mark(s), owner=fx["owner"][0]))


def forget_cx(args, fx: dict, seed: int) -> None:
    """Puts the two IGs' sponsor columns back and removes everything the seed's cx setup and requests made."""
    cos, ids = quoted(fx["companies"].values()), quoted(fx["ids"].values())
    users = quoted(fx[k][0] for k in NAMES)
    tasks = f"submitted_by_company_id IN ({cos}) OR hashtag LIKE '#{slug(seed)}cx-%'"
    q = lambda v: "NULL" if v == "NULL" else f"'{v}'"  # noqa: E731
    restore = [f"""UPDATE interest_group SET sponsor_company_id = {q(c)}, sponsor_status = {q(st)}, updated_by = {q(by)},
                   updated_at = {q(when)} WHERE id = '{ig}'""" for ig, c, st, by, when in fx["snap"]]
    forget(args, *restore,
           f"""DELETE FROM notification WHERE description LIKE '%{mark(seed)} cx %'
               OR (user_id = '{fx["owner"][0]}' AND title LIKE 'IG Sponsorship %')""",
           f"DELETE FROM system_action_log WHERE entity_id IN ({cos}) OR entity_id IN ({ids}) OR actor_user_id IN ({users})",
           f"DELETE FROM task_skill_link WHERE task_id IN (SELECT id FROM task_list WHERE {tasks})",
           f"DELETE FROM task_list WHERE {tasks}",
           *(f"DELETE FROM {t} WHERE company_id IN ({cos})" for t in (
               "company_talent_shortlist", "company_feedback", "company_collaboration", "company_event_template",
               "company_task_template")),
           f"DELETE FROM user_job_application WHERE job_id IN (SELECT id FROM company_jobs WHERE company_id IN ({cos}))",
           f"DELETE FROM company_jobs WHERE company_id IN ({cos})",
           f"DELETE FROM mentorship_session_user_link WHERE session_id IN ({ids})",
           f"DELETE FROM mentorship_session WHERE id IN ({ids})",
           f"DELETE FROM company_admin_link WHERE company_id IN ({cos})",
           *(f"DELETE FROM {t} WHERE id IN ({ids})" for t in (
               "mentor_scope_grant", "mentor_application", "user_mentor", "user_role_link", "user_organization_link")),
           f"DELETE FROM company WHERE id IN ({cos})",
           f"DELETE FROM college WHERE id IN ({ids})",
           f"DELETE FROM organization WHERE id IN ({ids})")
