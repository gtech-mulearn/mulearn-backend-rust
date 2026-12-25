"""Wave 4b `co:`: companies part 1 (discovery E §3.1-§3.5, ops #1-#43) under `/api/v1/dashboard/company/`:
registration, status and profile (private and public), the Admin list, summary, detail, verify, deactivate and
reactivate, co-admins, company mentors (nominate, apply, list), jobs and their review, the view counter and
analytics, and applications. Write requests are in `companies_core_writes`.

Reads use the seed: the owner of a verified company with an active and an inactive COMPANY_MENTOR, those two
mentors, a holder of a grant whose application is still pending, the pending company's owner, the owner of a
company with jobs waiting for approval, the owner of a company with a deleted job, the Admin, learners and anonymous
callers (each public read from its own client address: Rust keeps public pages 60 s and limits each client).

`setup_co` adds, in both copies with fixed ids and names `W4B<seed> co ...`: verified companies `coacme` (seven
co-admin links in every state, an active and an inactive company mentor, members to nominate, eighteen jobs in every
status and five applications), `cobeta` (a pending invitation and a second link of a user who co-admins two
companies), `coself` (owner self-deactivation, with a co-admin, an invitation and a mentor grant) and `codeact`
(Admin deactivation and reactivation); pending `copend`, `corej`, `coadopt` (named like an existing Company org) and
`conodoc` (no document); the `Company` role (problem statements' shared id; mu_parity has none) for the verified
owners. Learners come from the `co` band (offset 700), 45 per seed, so the seeds never share one. The area's last
request removes everything the seed made, in both copies.
"""

from __future__ import annotations

from ..core import sql
from .b_common import (ACTIVE, WHEN, adder, admin, at, both, drop_cache, fixed, forget, insert, mark, member, mentor,
                       nth, org, people, role, slug)
from .b_common import company as add_company
from .common import shared

CO = "/api/v1/dashboard/company/"
ROLE = shared("role-company")  # the id `problems.setup_problems` gives the role too
PER_SEED = 45
NAMES = ("owner", "owner2", "coadmin", "invitee", "decliner", "leaver", "revokee", "cancelled", "waiting", "stringy",
         "dual", "newbie", "member", "member2", "mentor", "idle", "applier", "applicant", "applicant2", "applicant3",
         "applicant4", "applicant5", "selected", "rejected", "withdrawn", "registrant", "reg2", "reg3", "pendown",
         "rejown", "adoptown", "nodocown", "deactown", "selfown", "selfco", "selfinv", "selfm")
# key: (owner, org key or None, status, extra columns)
COMPANIES = {"coacme": ("owner", "coacme", "verified", {"industry_sector": "Software", "company_size": "11-50",
                                                        "website_link": "https://acme.parity.example"}),
             "cobeta": ("owner2", "cobeta", "verified", {}), "coself": ("selfown", "coself", "verified", {}),
             "codeact": ("deactown", "codeact", "verified", {}), "copend": ("pendown", None, "pending", {}),
             "corej": ("rejown", None, "pending", {}), "coadopt": ("adoptown", None, "pending", {}),
             "conodoc": ("nodocown", None, "pending", {"verification_document_url": None})}
ORGS = ("coacme", "cobeta", "coself", "codeact", "coadopt")  # coadopt: an org titled like the pending company
# key: (company, user, status); `dual` co-admins two companies (W4-COM-2)
LINKS = {"coadmin": ("coacme", "coadmin", "Accepted"), "invitee": ("coacme", "invitee", "Pending"),
         "decliner": ("coacme", "decliner", "Pending"), "leaver": ("coacme", "leaver", "Accepted"),
         "revokee": ("coacme", "revokee", "Accepted"), "cancelled": ("coacme", "cancelled", "Pending"),
         "waiting": ("coacme", "waiting", "Pending"), "stringy": ("cobeta", "stringy", "Pending"),
         "dual_b": ("cobeta", "dual", "Accepted"), "dual_d": ("codeact", "dual", "Accepted"),
         "selfco": ("coself", "selfco", "Accepted"), "selfinv": ("coself", "selfinv", "Pending")}
# key: (company, status, creator, expires in days or None, deleted)
JOBS = {"open": ("coacme", "Active", "owner", 30, 0), "open2": ("coacme", "Active", "owner", None, 0),
        "edit": ("coacme", "Active", "owner", 30, 0), "expired": ("coacme", "Active", "owner", -2, 0),
        "rule": ("coacme", "Active", "owner", 30, 0), "closed": ("coacme", "Closed", "owner", None, 0),
        "draft": ("coacme", "Draft", "owner", None, 0), "rejected": ("coacme", "Rejected", "owner", None, 0),
        "p1": ("coacme", "Pending Approval", "mentor", 30, 0), "p2": ("coacme", "Pending Approval", "mentor", 30, 0),
        "p3": ("coacme", "Pending Approval", "mentor", 30, 0), "p4": ("coacme", "Pending Approval", "coadmin", 30, 0),
        "mine": ("coacme", "Pending Approval", "owner", 30, 0), "needs": ("coacme", "Needs Revision", "mentor", 30, 0),
        "del": ("coacme", "Active", "owner", 30, 0), "delm": ("coacme", "Active", "owner", 30, 0),
        "gone": ("coacme", "Active", "owner", 30, 1), "bopen": ("cobeta", "Active", "owner2", 30, 0),
        "bpend": ("cobeta", "Pending Approval", "owner2", 30, 0), "status": ("coacme", "Active", "owner", 30, 0)}
# key: (job, applicant, status, rejection reason)
APPS = {"sel": ("open", "selected", "Selected", None), "rej": ("open", "rejected", "Rejected", "Not this time."),
        "pend": ("open2", "applicant3", "Pending", None), "wd": ("closed", "withdrawn", "Withdrawn", None),
        "gone": ("gone", "applicant4", "Pending", None)}

VERIFIED = """SELECT c.id, u.id, u.muid, c.slug FROM company c JOIN user u ON u.id = c.company_user_id
              WHERE c.status = 'verified' AND c.deleted_at IS NULL ORDER BY c.id"""
GRANTS = f"""SELECT u.id, u.muid, c.id, m.is_active, a.status FROM mentor_scope_grant g
             JOIN mentor_application a ON a.id = g.application_id JOIN user u ON u.id = a.user_id
             JOIN user_mentor m ON m.user_id = u.id JOIN company c ON c.org_id = g.scope_id AND c.status = 'verified'
             WHERE g.scope_type = 'COMPANY_MENTOR' AND g.is_active = 1 AND {ACTIVE}
               AND NOT EXISTS (SELECT 1 FROM company o WHERE o.company_user_id = u.id)
               AND NOT EXISTS (SELECT 1 FROM company_admin_link k WHERE k.user_id = u.id)
               AND (SELECT COUNT(*) FROM mentor_scope_grant g2 JOIN mentor_application a2 ON a2.id = g2.application_id
                    WHERE a2.user_id = u.id AND g2.scope_type = 'COMPANY_MENTOR' AND g2.is_active = 1) = 1
             ORDER BY u.id"""
JOB_ROWS = "SELECT j.id, j.status, j.company_id FROM company_jobs j WHERE j.is_deleted = {deleted} ORDER BY j.id"
OWNERS_OF = """SELECT u.id, u.muid FROM company c JOIN user u ON u.id = c.company_user_id WHERE c.status = 'verified'
               AND EXISTS (SELECT 1 FROM company_jobs j WHERE j.company_id = c.id AND {where}) ORDER BY c.id"""
DELETED = """SELECT j.id, u.id, u.muid FROM company_jobs j JOIN company c ON c.id = j.company_id
             JOIN user u ON u.id = c.company_user_id WHERE j.is_deleted = 1 AND c.status = 'verified' ORDER BY j.id"""
PLACES = """SELECT d.id, z.state_id, s.country_id FROM district d JOIN zone z ON z.id = d.zone_id
            JOIN state s ON s.id = z.state_id ORDER BY d.id"""


def pool(db: str, seed: int) -> list[list[str]]:
    """The seed's 45 learners of the `co` band: three for reads, the rest for writes."""
    return people(db, "co", 1, 2 * PER_SEED)[PER_SEED * (seed - 1): PER_SEED * seed]


def co_read_fixtures(db: str, seed: int) -> dict:
    grants, cos = sql(db, GRANTS), sql(db, VERIFIED)
    kinds = lambda cid, act: [g for g in grants if g[2] == cid and g[3] == act and g[4] == "APPROVED"]  # noqa: E731
    co = nth([c for c in cos if kinds(c[0], "1") and kinds(c[0], "0")], seed)
    jobs = sql(db, JOB_ROWS.format(deleted=0))
    mine = [j for j in jobs if j[2] == co[0]]
    verified = {c[0] for c in cos}
    pending = nth(sql(db, """SELECT c.id, c.slug, u.id, u.muid FROM company c JOIN user u ON u.id = c.company_user_id
                             WHERE c.status <> 'verified' ORDER BY c.id"""), seed)
    learner, second, third = pool(db, seed)[:3]
    gone = nth(sql(db, DELETED), seed)
    return {"owner": co[1:3], "company": co[0], "slug": co[3], "learner": learner, "second": second, "third": third,
            "mentor": nth(kinds(co[0], "1"), seed)[:2], "idle": nth(kinds(co[0], "0"), seed)[:2],
            "pgrant": nth([g for g in grants if g[4] == "PENDING"], seed)[:2], "admin": admin(db),
            "active_job": nth([j for j in mine if j[1] == "Active"], seed)[0],
            "hidden_job": nth([j for j in mine if j[1] != "Active"], seed)[0],
            "other_job": nth([j for j in jobs if j[2] != co[0] and j[2] in verified], seed)[0],
            "pending_company": pending[0], "pending_slug": pending[1], "pending_owner": pending[2:4],
            "waiting_owner": nth(sql(db, OWNERS_OF.format(where="j.status = 'Pending Approval' AND j.is_deleted = 0")),
                                 seed),
            "deleted_job": gone[0], "deleted_owner": gone[1:],
            "word": nth(("QA", "Design", "ML", "Frontend"), seed)}


def co_read_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "co:", CO, fx, seed)
    ip = iter(f"10.7{seed}.1.{n}" for n in range(1, 60))
    # Methods neither server serves on these paths (DRF and Rust both answer 405; `deactivate/` sits before
    # `<company_id>/` in Django)
    for method, path, who in (("GET", "register/", "learner"), ("PUT", "profile/", "owner"),
                              ("GET", "deactivate/", "admin"), ("DELETE", "jobs/", "owner"),
                              ("PUT", "jobs/<id>/", "owner"), ("GET", "admin-link/", "owner")):
        add(f"r 405 {method} {path}", method, path.replace("<id>", fx["active_job"]), who,
            {} if method != "GET" else None)
    for who in ("owner", "pending_owner", "learner", None):
        add(f"r status {who or 'anon'}", "GET", "status/", who)
    for who in ("owner", "mentor", "idle", "pgrant", "pending_owner", "learner", "admin"):  # idle: W4-COM-24
        add(f"r profile {who}", "GET", "profile/", who)
    pub = f"profile/public/{fx['slug']}/"
    for name, path, who in (("", pub, None), (" learner", pub, "learner"),
                            (" pending", f"profile/public/{fx['pending_slug']}/", None),
                            (" unknown", f"profile/public/{slug(seed)}nobody/", None),
                            (" jobs", f"{pub}jobs/", None), (" jobs page 2", f"{pub}jobs/?perPage=2&pageIndex=2", None),
                            (" jobs search", f"{pub}jobs/?search={fx['word']}", None),
                            (" jobs sort", f"{pub}jobs/?sortBy=-title", "learner"),
                            (" jobs pending", f"profile/public/{fx['pending_slug']}/jobs/", None),
                            (" jobs unknown", f"profile/public/{slug(seed)}nobody/jobs/", None)):
        add(f"r public{name}", "GET", path, who, client=next(ip))
    for q in ("", "?perPage=2&pageIndex=2", "?search=Company 2", "?status=verified", "?status=pending",
              "?sortBy=name", "?sortBy=-created_at", "?industry_sector=Software", "?company_size=11-50",
              f"?district_id={fixed(seed, 'co', 'no-district')}"):
        add(f"r list{q}", "GET", f"list/{q}", "admin")
    for who in ("learner", "owner"):
        add(f"r list {who}", "GET", "list/", who)
    for who in ("admin", "learner"):
        add(f"r summary {who}", "GET", "summary/", who)
    add("r detail", "GET", f"{fx['company']}/", "admin")  # W4-COM-5
    add("r detail pending", "GET", f"{fx['pending_company']}/", "admin")
    add("r detail unknown", "GET", f"{fixed(seed, 'co', 'nobody')}/", "admin")
    add("r detail owner", "GET", f"{fx['company']}/", "owner")
    job_reads(add, fx, seed, ip)
    for who in ("learner", "owner"):
        add(f"r invitations {who}", "GET", "admin-link/invitations/", who)
    for who in ("owner", "mentor", "learner"):
        add(f"r links {who}", "GET", "admin-link/list/", who)
    for who in ("owner", "mentor", "learner", "pending_owner"):
        add(f"r mentor list {who}", "GET", "mentor/list/", who)
    return reqs


def job_reads(add, fx: dict, seed: int, ip) -> None:
    for name, q, who in (("", "", "owner"), (" page 2", "?perPage=3&pageIndex=2", "owner"),  # W4-COM-22
                         (" search", f"?search={fx['word']}", "owner"), (" sort", "?sortBy=title", "owner"),
                         (" newest", "?sortBy=-created_at&perPage=5", "owner"), (" mentor", "", "mentor"),
                         (" idle", "", "idle"), (" pgrant", "", "pgrant"), (" learner", "", "learner"),
                         (" admin", "", "admin")):
        add(f"r jobs{name}", "GET", f"jobs/{q}", who)
    for who in ("waiting_owner", "owner", "mentor", "learner"):
        add(f"r pending jobs {who}", "GET", "jobs/pending/", who)
    add("r pending jobs search", "GET", "jobs/pending/?search=role&sortBy=title", "waiting_owner")
    j = lambda k: f"jobs/{fx[k]}/"  # noqa: E731
    for name, key, who in (("", "active_job", "owner"), (" other status", "hidden_job", "owner"),
                           (" mentor", "active_job", "mentor"), (" mentor hidden", "hidden_job", "mentor"),  # W4-COM-24
                           (" idle", "active_job", "idle"), (" other company", "other_job", "owner"),
                           (" learner", "active_job", "learner")):
        add(f"r job{name}", "GET", j(key), who)
    add("r job unknown", "GET", f"jobs/{fixed(seed, 'co', 'no-job')}/", "owner")
    for who in ("owner", "mentor", "idle", "learner"):
        add(f"r analytics {who}", "GET", f"{j('active_job')}analytics/", who)
    add("r analytics unknown", "GET", f"jobs/{fixed(seed, 'co', 'no-job')}/analytics/", "owner")
    for name, path, who in (("", "applications/", "owner"), (" first mount", "apply/", "owner"),
                            (" filtered", "applications/?search=Pending&sortBy=-applied_at", "owner"),
                            (" mentor", "applications/", "mentor"),  # W4-COM-24
                            (" learner", "applications/", "learner")):
        add(f"r applicants{name}", "GET", j("active_job") + path, who)
    add("r applicants deleted job", "GET", f"{j('deleted_job')}applications/", "deleted_owner")  # W4-COM-8
    add("r my applications", "GET", "applications/me/", "learner")
    add("r my applications page 2", "GET", "applications/me/?perPage=5&pageIndex=2&sortBy=status", "second")
    add("r my applications anon", "GET", "applications/me/")
    for name, q, who in (("", "", None), (" learner", "", "learner"), (" page 2", "?perPage=5&pageIndex=2", None),
                         (" search", f"?search={fx['word']}", "third")):
        add(f"r jobs all{name}", "GET", f"jobs/all/{q}", who, client=next(ip))


def co_write_fixtures(db: str, seed: int) -> dict:
    users = dict(zip(NAMES, pool(db, seed)[3:]))
    place = nth(sql(db, PLACES), seed)
    other_state = nth(sql(db, "SELECT id FROM state WHERE id <> %s ORDER BY id", place[1]), seed)[0]
    return {**users, "admin": admin(db), "users": [u[0] for u in users.values()],
            "district": place[0], "state": place[1], "country": place[2], "other_state": other_state,
            "companies": {k: fixed(seed, "co", f"company-{k}") for k in COMPANIES},
            "slugs": {k: f"{slug(seed)}co-{k}" for k in COMPANIES},
            "orgs": {k: fixed(seed, "co", f"org-{k}") for k in ORGS},
            "links": {k: fixed(seed, "co", f"link-{k}") for k in LINKS},
            "jobs": {k: fixed(seed, "co", f"job-{k}") for k in JOBS},
            "apps": {k: fixed(seed, "co", f"app-{k}") for k in APPS}}


def setup_co(args, fx: dict, seed: int) -> None:
    s, by = seed, fx["admin"][0]
    both(args, f"""INSERT IGNORE INTO role (id, title, description, updated_by, updated_at, created_by, created_at)
                   VALUES (%s, 'Company', 'parity: the role mu_parity lacks', %s, '{WHEN}', %s, '{WHEN}')""",
         ROLE, by, by)
    orgs = {k: org(args, s, "co", k, "Company", by)["id"] for k in ORGS}
    for n, (key, (who, org_key, status, extra)) in enumerate(COMPANIES.items()):
        add_company(args, s, "co", key, fx[who][0], orgs.get(org_key), status,
                    verification_requested_at=f"2026-12-05 08:{n:02d}:00", **extra)
        if status == "verified":
            role(args, s, "co", f"company-{key}", fx[who][0], "Company")
    own = {k: fx[v[0]][0] for k, v in COMPANIES.items()}
    for n, (key, (co, who, status)) in enumerate(LINKS.items()):
        when = f"2026-12-04 09:{n:02d}:00"
        insert(args, "company_admin_link", {
            "id": fx["links"][key], "company_id": fx["companies"][co], "user_id": fx[who][0], "role": "co_admin",
            "status": status, "invited_by_id": own[co], "invited_at": when,
            "responded_at": f"2026-12-04 10:{n:02d}:00" if status != "Pending" else None, "created_by": own[co],
            "updated_by": own[co], "created_at": when, "updated_at": when})
    for n, (key, scope, active) in enumerate((("mentor", "coacme", 1), ("idle", "coacme", 0), ("selfm", "coself", 1))):
        mentor(args, s, "co", key, fx[key][0], "COMPANY_MENTOR", by, scope=orgs[scope], active=active,
               created=f"2026-12-0{n + 1} 09:00:00")
    for key, who, org_key, ok in (("member", "member", "coacme", 0), ("member2", "member2", "coacme", 1),
                                  ("mentor", "mentor", "coacme", 1), ("adoptee", "newbie", "coadopt", 1)):
        member(args, s, "co", key, fx[who][0], orgs[org_key], verified=ok)
    for n, (key, (co, status, who, days, gone)) in enumerate(JOBS.items()):
        when = f"2026-12-05 09:{n:02d}:00"
        insert(args, "company_jobs", {
            "id": fx["jobs"][key], "company_id": fx["companies"][co], "title": f"{mark(s)} co job {key}",
            "experience": "0-2", "job_description": "Build and test parity tools.", "location": "Kochi",
            "salary_range": "4-6 LPA", "job_type": "Full-Time" if n % 2 else "Internship", "status": status,
            "is_deleted": gone, "total_views": n, "created_by": fx[who][0], "updated_by": fx[who][0],
            "rejection_reason": "Add a salary range." if status == "Needs Revision" else None,
            "expires_at": at(days=days) if days is not None else None, "created_at": when, "updated_at": when})
    insert(args, "company_job_rules", {"id": fixed(s, "co", "rule-karma"), "job_id": fx["jobs"]["rule"],
                                       "rule_type": "min_karma", "rule_value": "99999999", "created_at": WHEN,
                                       "updated_at": WHEN})
    for n, (key, (job, who, status, reason)) in enumerate(APPS.items()):
        when = f"2026-12-06 09:{n:02d}:00"
        insert(args, "user_job_application", {
            "id": fx["apps"][key], "job_id": fx["jobs"][job], "user_id": fx[who][0],
            "resume_link": f"https://cv.parity.example/{slug(s)}{key}.pdf",
            "cover_letter": f"{mark(s)} co letter {key}",
            "status": status, "rejection_reason": reason, "applied_at": when, "updated_at": when})


def quoted(values) -> str:
    return ", ".join(f"'{v}'" for v in values)


def scope(fx: dict, seed: int) -> dict:
    """The SQL lists every rows query and the cleanup share."""
    users = quoted(fx["users"])
    cos = f"SELECT id FROM company WHERE company_user_id IN ({users})"
    return {"users": users, "cos": cos, "orgs": quoted(fx["orgs"].values()), "mark": f"{mark(seed)} co ",
            "jobs": f"SELECT id FROM company_jobs WHERE company_id IN ({cos})",
            "titled": f"SELECT id FROM organization WHERE title LIKE '{mark(seed)} co %'",
            "apps": f"SELECT id FROM mentor_application WHERE user_id IN ({users})",
            "notes": f"""user_id IN ({users}) OR created_by IN ({users}) OR actor_id IN ({users})
                         OR description LIKE '%{mark(seed)} co %'""",
            "audit": f"""actor_user_id IN ({users}) OR subject_user_id IN ({users}) OR entity_id IN ({cos})"""}


MAPPED = "CASE WHEN {col} IS NULL THEN 'none' WHEN {col} IN ({orgs}) THEN {col} ELSE 'new' END"
ROWS = """SELECT 'company', c.name, CONCAT_WS('/', c.slug, c.status, {org}, COALESCE(c.rejection_reason, '-'),
            c.deleted_at IS NULL, COALESCE(c.deleted_by, '-'), COALESCE(c.verified_by, '-'), c.verified_at IS NULL,
            COALESCE(c.industry_sector, '-'), COALESCE(c.company_size, '-'), LEFT(COALESCE(c.website_link, '-'), 40),
            LEFT(COALESCE(c.logo, '-'), 40), COALESCE(c.legal_name, '-'), LEFT(c.description, 40),
            COALESCE(c.short_pitch, '-'), COALESCE(CAST(c.tech_stack AS CHAR), '-'), COALESCE(c.district_id, '-')),
            c.company_user_id, COALESCE(c.updated_by, '-') FROM company c WHERE c.company_user_id IN ({users})
          UNION ALL SELECT 'org', o.title, o.org_type, {oid}, IF(o.id IN ({orgs}), o.code, 'new')
            FROM organization o WHERE o.id IN ({titled}) OR o.id IN ({orgs})
          UNION ALL SELECT 'member', l.user_id, {lorg}, l.verified, '-' FROM user_organization_link l
            WHERE l.org_id IN ({titled}) OR l.org_id IN ({orgs})
          UNION ALL SELECT 'link', c.name, k.user_id, k.status, CONCAT_WS('/', COALESCE(k.invited_by_id, '-'),
            COALESCE(k.revoked_by_id, '-'), k.responded_at IS NULL, k.revoked_at IS NULL, k.updated_by)
            FROM company_admin_link k JOIN company c ON c.id = k.company_id WHERE c.id IN ({cos})
          UNION ALL SELECT 'job', j.title, CONCAT_WS('/', j.status, j.job_type, j.is_deleted, j.total_views,
            COALESCE(j.rejection_reason, '-'), COALESCE(j.approved_by, '-'), j.approved_at IS NULL,
            COALESCE(j.duration_value, '-'), COALESCE(j.duration_unit, '-'), COALESCE(j.hourly_rate, '-'),
            COALESCE(j.certificate_provided, '-'), COALESCE(j.stipend, '-'), j.expires_at IS NULL, j.location),
            CONCAT_WS('/', COALESCE(j.created_by, '-'), COALESCE(j.updated_by, '-')),
            COALESCE((SELECT GROUP_CONCAT(CONCAT(r.rule_type, '=', r.rule_value) ORDER BY r.rule_type, r.rule_value)
                      FROM company_job_rules r WHERE r.job_id = j.id), '-') FROM company_jobs j WHERE j.id IN ({jobs})
          UNION ALL SELECT 'application', j.title, a.user_id,
            CONCAT_WS('/', a.status, COALESCE(a.rejection_reason, '-')),
            CONCAT_WS('/', LEFT(COALESCE(a.resume_link, '-'), 60), LEFT(COALESCE(a.cover_letter, '-'), 40))
            FROM user_job_application a JOIN company_jobs j ON j.id = a.job_id
            WHERE a.job_id IN ({jobs}) OR a.user_id IN ({users})
          UNION ALL SELECT 'mentor', m.user_id, CONCAT_WS('/', m.mentor_tier, m.status, m.is_active),
            CONCAT_WS('/', LEFT(COALESCE(m.about, '-'), 40), COALESCE(m.expertise, '-')), COALESCE(m.hours, '-')
            FROM user_mentor m WHERE m.user_id IN ({users})
          UNION ALL SELECT 'mentor application', a.user_id, CONCAT_WS('/', a.mentor_tier, {aorg}, a.status),
            LEFT(COALESCE(a.reason, '-'), 60), CONCAT_WS('/', COALESCE(a.verified_by_id, '-'), a.verified_at IS NULL)
            FROM mentor_application a WHERE a.user_id IN ({users})
          UNION ALL SELECT 'grant', a.user_id, CONCAT_WS('/', g.scope_type, {gorg}, g.is_active),
            COALESCE(g.revoked_by, '-'), g.granted_by FROM mentor_scope_grant g
            JOIN mentor_application a ON a.id = g.application_id WHERE a.user_id IN ({users})
          UNION ALL SELECT 'role', l.user_id, r.title, l.verified, l.is_active FROM user_role_link l
            JOIN role r ON r.id = l.role_id WHERE l.user_id IN ({users}) AND r.title IN ('Company', 'Mentor')
          UNION ALL SELECT 'notification', user_id, title, LEFT(description, 100), COALESCE(entity_type, '-')
            FROM notification WHERE {notes}
          UNION ALL SELECT 'audit', action_type, actor_user_id, COALESCE(subject_user_id, '-'),
            CONCAT_WS('/', entity_name, LEFT(COALESCE(remarks, '-'), 80)) FROM system_action_log WHERE {audit}
          ORDER BY 1, 2, 3, 4, 5"""


def co_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    sc = scope(meta["fx"], meta["seed"])
    return sql(db, ROWS.format(**sc, org=MAPPED.format(col="c.org_id", orgs=sc["orgs"]),
                               oid=MAPPED.format(col="o.id", orgs=sc["orgs"]),
                               lorg=MAPPED.format(col="l.org_id", orgs=sc["orgs"]),
                               aorg=MAPPED.format(col="a.org_id", orgs=sc["orgs"]),
                               gorg=MAPPED.format(col="g.scope_id", orgs=sc["orgs"])))


def view_keys(fx: dict, seed: int) -> list[str]:
    """Every view-dedupe key the seed's requests can leave in the shared Django cache."""
    addrs = [f"10.7{seed}.2.{n}" for n in range(1, 6)] + [f"198.51.100.{seed}", f"198.51.100.{seed + 100}"]
    return [f":1:job_view_dedup:{fx['jobs'][k]}:{a}" for k in ("open", "expired", "rejected") for a in addrs]


def forget_co(args, fx: dict, seed: int) -> None:
    """Removes what the seed's setup and requests made, in both copies; the role goes when no link holds it."""
    sc = scope(fx, seed)
    forget(args,
           f"DELETE FROM notification WHERE {sc['notes']}",
           f"DELETE FROM system_action_log WHERE {sc['audit']}",
           f"DELETE FROM user_job_application WHERE job_id IN ({sc['jobs']}) OR user_id IN ({sc['users']})",
           f"DELETE FROM company_job_rules WHERE job_id IN ({sc['jobs']})",
           f"DELETE FROM company_jobs WHERE company_id IN ({sc['cos']})",
           f"DELETE FROM company_admin_link WHERE company_id IN ({sc['cos']}) OR user_id IN ({sc['users']})",
           f"DELETE FROM mentor_scope_grant WHERE application_id IN ({sc['apps']})",
           f"DELETE FROM mentor_application WHERE user_id IN ({sc['users']})",
           f"DELETE FROM user_mentor WHERE user_id IN ({sc['users']})",
           f"""DELETE FROM user_role_link WHERE user_id IN ({sc['users']})
               AND role_id IN (SELECT id FROM role WHERE title IN ('Company', 'Mentor'))""",
           f"DELETE FROM company WHERE company_user_id IN ({sc['users']})",
           f"DELETE FROM user_organization_link WHERE org_id IN ({sc['titled']}) OR org_id IN ({sc['orgs']})",
           f"DELETE FROM organization WHERE id IN ({sc['orgs']})",
           f"DELETE FROM organization WHERE title LIKE '{mark(seed)} co %' AND org_type = 'Company'",
           f"""DELETE FROM role WHERE id = '{ROLE}'
               AND NOT EXISTS (SELECT 1 FROM user_role_link WHERE role_id = '{ROLE}')""")
    drop_cache(*view_keys(fx, seed))
