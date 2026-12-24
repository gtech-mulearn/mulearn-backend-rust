"""Wave 2 user cases (`crates/users` and the reset trio in `identity`): the caller's account, preferences,
organisation and picture, the directory, admin user management, role and organisation verification and the
password reset.

Reads run in the read phase on fresh copies. Each seed then takes five users with no role, organisation or
interest group (`edited`, `victim`, `joiner`, `pending`, `resetter`; never shared by seeds), a Campus Lead
with a verified college and the Admin. Setup inserts, with fixed ids, the role links `pending` asks for
(Enabler, Mentor and Associate requests and a verified Lead Enabler), a pending and a verified membership of
the Campus Lead's college, and three reset tokens of `resetter` (two live, one expired). Writes both servers
make alike run first; those that leave an intended difference run last, each on rows of its own.
"""

from __future__ import annotations

import uuid

from ..core import mint, placeholders, sql
from .achievements import multipart, png
from .push import ACTIVE
from .tasks import ADMIN, ROLELESS

# The Admin's role links as the fixtures read them, NULLs as '-' (setup_users puts them back).
ADMIN_LINK = """id, role_id, verified, created_by, created_at, is_active, is_primary, IFNULL(ig_id, '-'),
                IFNULL(revoked_at, '-'), IFNULL(revoked_by, '-')"""

U = "/api/v1/dashboard/user"
NOBODY = "00000000-0000-4000-8000-00000000dead"
FAR = "2030-01-01 00:00:00"
PAST = "2026-01-01 00:00:00"
WHEN = "2026-12-01 00:00:00"
BARE = f"""{ROLELESS}
    AND NOT EXISTS (SELECT 1 FROM user_organization_link l WHERE l.user_id = u.id)
    AND NOT EXISTS (SELECT 1 FROM user_ig_link g WHERE g.user_id = u.id)"""
ROLES = ("Admins", "Student", "Enabler", "Mentor", "Associate", "Lead Enabler")
# link -> (user, role, verified)
ROLE_LINKS = {"pend_enabler": ("pending", "Enabler", 0), "pend_mentor": ("pending", "Mentor", 0),
              "pend_assoc": ("pending", "Associate", 0), "kept_lead": ("pending", "Lead Enabler", 1)}
# link -> (user, verified)
ORG_LINKS = {"pend_college": ("pending", 0), "member_college": ("resetter", 1)}
# token -> expiry
TOKENS = {"tok_a": FAR, "tok_b": FAR, "tok_old": PAST}


def uid(seed: int, name: str) -> str:
    return str(uuid.uuid5(uuid.NAMESPACE_URL, f"mulearn-parity-w2u/{seed}/{name}"))


def one(db: str, query: str, *args: str) -> list[str]:
    return sql(db, query, *args)[0]


def user_fixtures(db: str, seed: int) -> dict:
    bare = sql(db, f"SELECT u.id, u.muid FROM user u WHERE {BARE} ORDER BY u.id LIMIT 5 OFFSET {5 * (seed - 1)}")
    lead = one(db, f"""SELECT u.id, u.muid FROM user u JOIN user_role_link rl ON rl.user_id = u.id AND rl.verified = 1
                         JOIN role r ON r.id = rl.role_id AND r.title = 'Campus Lead'
                       WHERE {ACTIVE} AND EXISTS (SELECT 1 FROM user_organization_link l JOIN organization o
                         ON o.id = l.org_id WHERE l.user_id = u.id AND l.verified = 1 AND o.org_type = 'College')
                       ORDER BY u.id LIMIT 1 OFFSET {seed - 1}""")
    learner = one(db, f"""SELECT u.id, u.muid FROM user u WHERE {ACTIVE}
                            AND EXISTS (SELECT 1 FROM user_organization_link l JOIN organization o ON o.id = l.org_id
                              WHERE l.user_id = u.id AND l.verified = 1 AND o.org_type = 'College'
                              AND l.department_id IS NOT NULL)
                            AND EXISTS (SELECT 1 FROM user_ig_link g WHERE g.user_id = u.id)
                            AND EXISTS (SELECT 1 FROM wallet w WHERE w.user_id = u.id)
                          ORDER BY u.id LIMIT 1 OFFSET {500 + seed}""")
    admin = one(db, ADMIN)
    fx = dict(zip(("edited", "victim", "joiner", "pending", "resetter"), bare))
    fx.update(lead=lead, learner=learner, admin=admin)
    fx["campus"] = one(db, """SELECT l.org_id FROM user_organization_link l JOIN organization o ON o.id = l.org_id
                              WHERE l.user_id = %s AND l.verified = 1 AND o.org_type = 'College'
                              ORDER BY l.created_at DESC, l.id DESC LIMIT 1""", lead[0])[0]
    fx["college"] = one(db, "SELECT id FROM organization WHERE org_type = 'College' ORDER BY id LIMIT 1")[0]
    fx["community"] = one(db, "SELECT id FROM organization WHERE org_type = 'Community' ORDER BY id LIMIT 1")[0]
    fx["dept"] = one(db, "SELECT id FROM department ORDER BY id LIMIT 1")[0]
    fx["igs"] = [r[0] for r in sql(db, "SELECT id FROM interest_group ORDER BY id LIMIT 2")]
    fx["roles"] = {t: one(db, "SELECT id FROM role WHERE title = %s", t)[0] for t in ROLES}
    fx["admin_link"] = one(db, "SELECT id FROM user_role_link WHERE user_id = %s AND role_id = %s",
                           admin[0], fx["roles"]["Admins"])[0]
    fx["admin_links"] = sql(db, f"SELECT {ADMIN_LINK} FROM user_role_link WHERE user_id = %s ORDER BY id", admin[0])
    fx["level"] = one(db, "SELECT name FROM level ORDER BY level_order LIMIT 1")[0]
    fx["seed"] = seed
    return fx


def setup_users(args, fx: dict, seed: int) -> None:
    roles, admin = fx["roles"], fx["admin"][0]
    held = sorted({r[1] for r in fx["admin_links"]} | {roles["Associate"]})
    for db in (args.dj_db, args.rs_db):
        # An earlier seed's own-roles case let Django re-make the Admin's links with new ids (W2-USR-22):
        # put back the links the Admin held before the first seed.
        sql(db, f"DELETE FROM user_role_link WHERE user_id = %s AND role_id IN ({placeholders(len(held))})",
            admin, *held)
        for row in fx["admin_links"]:
            sql(db, f"""INSERT INTO user_role_link (id, role_id, verified, created_by, created_at, is_active, is_primary,
                                                    ig_id, revoked_at, revoked_by, user_id)
                        VALUES ({placeholders(7)}, NULLIF(%s, '-'), NULLIF(%s, '-'), NULLIF(%s, '-'), %s)""",
                *row, admin)
        for key, (who, role, verified) in ROLE_LINKS.items():
            sql(db, f"""INSERT INTO user_role_link (id, user_id, role_id, verified, created_by, created_at)
                        VALUES (%s, %s, %s, {verified}, %s, %s)""", uid(seed, key), fx[who][0], roles[role],
                fx[who][0], WHEN)
        for key, (who, verified) in ORG_LINKS.items():
            sql(db, f"""INSERT INTO user_organization_link (id, user_id, org_id, verified, is_alumni, created_by,
                          created_at) VALUES (%s, %s, %s, {verified}, 0, %s, %s)""",
                uid(seed, key), fx[who][0], fx["campus"], fx[who][0], WHEN)
        for key, expiry in TOKENS.items():
            sql(db, "INSERT INTO forgot_password (id, user_id, expiry, created_at) VALUES (%s, %s, %s, %s)",
                uid(seed, key), fx["resetter"][0], expiry, WHEN)


def targets(fx: dict) -> list[str]:
    return [fx[k][0] for k in ("edited", "victim", "joiner", "pending", "resetter", "learner", "admin", "lead")]


def user_reads(fx: dict, seed: int) -> list[dict]:
    tok = {k: mint(*fx[k][:2]) for k in ("admin", "learner", "lead", "joiner")}
    reqs: list[dict] = []

    def read(name, path, who="admin", **kw):
        reqs.append({"name": f"u:{name}", "method": "GET", "path": U + path, "token": tok.get(who),
                     "meta": {"seed": seed, "users": fx}, **kw})

    learner, prefix = fx["learner"], fx["learner"][1][:4]
    read("info", "/info/", who="learner")
    read("info-admin", "/info/")
    read("preferences", "/preferences/", who="learner")
    read("org", "/organization/", who="learner")
    read("org-alias", "/organization/list/", who="learner")
    read("org-none", "/organization/", who="joiner")
    read("search", f"/search/?search={prefix}", who=None)
    read("search-role", "/search/?role=Campus%20Lead", who=None)
    read("search-org", f"/search/?org_id={fx['campus']}", who=None)
    read("search-ig", f"/search/?ig_id={fx['igs'][0]}&search={prefix[:2]}", who=None)
    read("list", "/")
    read("list-page", "/?perPage=7&pageIndex=3")
    read("list-karma-word", "/?minKarma=lots")
    read("list-karma", "/?minKarma=500&sortBy=-karma")
    read("list-level", f"/?level={fx['level'].replace(' ', '%20')}&sortBy=full_name")
    read("list-search", f"/?search={prefix}")
    read("list-igs", f"/?interestGroupIds={fx['igs'][0]},{fx['igs'][1]}&sortBy=created_at")
    read("list-learner", "/", who="learner")
    read("detail", f"/{learner[0]}/")
    read("detail-lead", f"/{fx['lead'][0]}/")
    read("detail-missing", f"/{NOBODY}/")
    read("verification", "/verification/")
    read("verification-role", "/verification/?role=Enabler")
    read("verification-sort", "/verification/?sortBy=muid&perPage=5")
    read("verification-learner", "/verification/", who="learner")
    read("verification-item", f"/verification/{NOBODY}/")
    read("org-links", "/unverified-org-links/")
    read("org-links-lead", "/unverified-org-links/", who="lead")
    read("org-links-learner", "/unverified-org-links/", who="learner")
    read("org-links-item", f"/unverified-org-links/{NOBODY}/")
    return reqs


def user_writes(fx: dict, seed: int) -> list[dict]:
    s, roles = seed, fx["roles"]
    tok = {k: mint(*fx[k][:2]) for k in ("admin", "learner", "lead", "joiner")}
    reqs: list[dict] = []
    edited, pending, resetter = fx["edited"][0], fx["pending"][0], fx["resetter"]

    def add(name, method, path, who="admin", body=None, check=("u_columns", "u_roles", "u_orgs", "u_igs", "u_audit",
                                                                "u_tokens", "u_proof"), **kw):
        sent = {} if body is None else {"body": body}
        reqs.append({"name": f"u:{name}", "method": method, "path": U + path, "token": tok.get(who),
                     "meta": {"seed": s, "users": fx}, "check": check, **sent, **kw})

    # Self-service.
    add("prefs-set", "PATCH", "/preferences/", who="learner", body={"interested_in_work": True,
                                                                    "interested_in_gig_work": "yes"})
    add("prefs-empty", "PATCH", "/preferences/", who="learner", body={})
    add("org-post-community", "POST", "/organization/", who="joiner", body={"organization": fx["community"]})
    add("org-post-college", "POST", "/organization/", who="joiner",
        body={"organization": fx["college"], "department": fx["dept"], "graduation_year": "2027"})
    add("org-after", "GET", "/organization/", who="joiner")
    add("org-post-empty", "POST", "/organization/", who="joiner", body={})
    add("picture-sync", "PATCH", "/profile/update/", who="joiner")
    add("picture", "POST", "/profile/update/", who="joiner",
        **multipart({"user_id": fx["edited"][0]}, {"profile": ("me.png", "image/png", png())}))
    # Admin edits that both servers make alike.
    add("edit-name", "PATCH", f"/{edited}/", body={"full_name": "Parity Edited"})
    add("edit-igs", "PATCH", f"/{edited}/", body={"interest_groups": fx["igs"]})
    add("edit-missing", "PATCH", f"/{NOBODY}/", body={"full_name": "x"})
    add("detail-edited", "GET", f"/{edited}/")
    # Role verification.
    add("verify", "PATCH", f"/verification/{uid(s, 'pend_enabler')}/", body={"verified": True})
    add("verify-own", "PATCH", f"/verification/{fx['admin_link']}/", body={"verified": True})
    add("verify-word", "PATCH", f"/verification/{uid(s, 'pend_enabler')}/", body={"verified": "x"})
    add("unverify", "PATCH", f"/verification/{uid(s, 'pend_enabler')}/", body={"verified": False})
    # Organisation verification.
    add("org-verify", "PATCH", f"/unverified-org-links/{uid(s, 'pend_college')}/", who="lead", body={"verified": True})
    add("org-verify-word", "PATCH", f"/unverified-org-links/{uid(s, 'pend_college')}/", who="lead",
        body={"verified": "yes"})
    add("org-verify-learner", "PATCH", f"/unverified-org-links/{uid(s, 'pend_college')}/", who="learner",
        body={"verified": True})
    # Password reset.
    add("forgot", "POST", "/forgot-password/", who=None, body={"emailOrMuid": resetter[1]})
    add("forgot-unknown", "POST", "/forgot-password/", who=None, body={"emailOrMuid": "parity-nobody@mulearn"})
    add("forgot-empty", "POST", "/forgot-password/", who=None, body={})
    add("token", "POST", f"/reset-password/verify-token/{uid(s, 'tok_a')}/", who=None)
    add("token-old", "POST", f"/reset-password/verify-token/{uid(s, 'tok_old')}/", who=None)
    add("token-missing", "POST", f"/reset-password/verify-token/{NOBODY}/", who=None)
    # Last: writes that leave an intended difference, each on rows of its own.
    add("verify-mentor", "PATCH", f"/verification/{uid(s, 'pend_mentor')}/", body={"verified": True})
    add("verify-missing", "PATCH", f"/verification/{NOBODY}/", body={"verified": True})
    add("remove", "DELETE", f"/verification/{uid(s, 'pend_assoc')}/")
    add("org-unverify-lead", "PATCH", f"/unverified-org-links/{uid(s, 'member_college')}/", who="lead",
        body={"verified": False})
    add("edit-email", "PATCH", f"/{edited}/", body={"email": f"parity-edited-{s}@example.test"})
    add("edit-orgs", "PATCH", f"/{edited}/", body={"organizations": [fx["college"], fx["community"]],
                                                    "department": fx["dept"], "graduation_year": "2026"})
    add("edit-dept-null", "PATCH", f"/{edited}/", body={"department": None})
    add("edit-bad-role", "PATCH", f"/{edited}/", body={"roles": ["no-such-role"]})
    add("edit-long-year", "PATCH", f"/{edited}/", body={"graduation_year": "12345678901"})
    add("edit-roles", "PATCH", f"/{pending}/", body={"roles": [roles["Enabler"], roles["Lead Enabler"]]})
    add("org-post-long-year", "POST", "/organization/", who="joiner",
        body={"organization": fx["college"], "graduation_year": "12345678901"})
    add("org-post-community-again", "POST", "/organization/", who="joiner", body={"organization": fx["community"]})
    add("reset-short", "POST", f"/reset-password/{uid(s, 'tok_a')}/", who=None, body={"password": "short"})
    add("reset", "POST", f"/reset-password/{uid(s, 'tok_b')}/", who=None, body={"password": "parity-pass-1"})
    add("reset-again", "POST", f"/reset-password/{uid(s, 'tok_b')}/", who=None, body={"password": "parity-pass-1"})
    add("delete", "DELETE", f"/{fx['victim'][0]}/")
    add("delete-missing", "DELETE", f"/{NOBODY}/")
    add("edit-own-roles", "PATCH", f"/{fx['admin'][0]}/",
        body={"roles": [roles["Admins"], roles["Student"], roles["Associate"]]})
    return reqs


USER_CHECKS = {
    "u_columns": """SELECT id, full_name, email, IFNULL(mobile, '-'), IFNULL(gender, '-'), IFNULL(dob, '-'),
                           IFNULL(discord_id, '-'), IFNULL(district_id, '-'), interested_in_work, interested_in_gig_work,
                           IF(suspended_at IS NULL, '-', 'set'), IF(deleted_at IS NULL, '-', 'set'),
                           IFNULL(SUBSTRING_INDEX(password, '$', 1), '-')
                    FROM user WHERE id IN ({ids}) ORDER BY id""",
    "u_roles": """SELECT l.user_id, r.title, l.verified, l.is_active FROM user_role_link l JOIN role r ON r.id = l.role_id
                  WHERE l.user_id IN ({ids}) ORDER BY 1, 2, 3""",
    "u_orgs": """SELECT user_id, org_id, IFNULL(department_id, '-'), IFNULL(graduation_year, '-'), verified,
                        IFNULL(is_alumni, '-') FROM user_organization_link WHERE user_id IN ({ids}) ORDER BY 1, 2, 3, 4""",
    "u_igs": """SELECT user_id, ig_id, assignment_type FROM user_ig_link WHERE user_id IN ({ids}) ORDER BY 1, 2, 3""",
    "u_audit": """SELECT action_type, actor_user_id, IFNULL(entity_name, '-'), IFNULL(entity_id, '-')
                  FROM system_action_log WHERE action_type IN ('USER_UPDATE', 'USER_DELETE', 'USER_EXPORT',
                    'ROLE_LINK_VERIFY', 'ROLE_LINK_DELETE', 'ORG_LINK_VERIFY') ORDER BY 1, 2, 3, 4""",
    "u_tokens": """SELECT user_id, IF(id IN ({tokens}), id, 'new'), IF(expiry > UTC_TIMESTAMP(), 'live', 'expired')
                   FROM forgot_password WHERE user_id IN ({ids}) ORDER BY 1, 2, 3""",
    "u_proof": """SELECT id, IFNULL(email_verified_via, '-'), IF(email_verified_at IS NULL, '-', 'set')
                  FROM user WHERE id IN ({ids}) ORDER BY id""",
}


def user_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    fx = meta["users"]
    ids = targets(fx)
    tokens = [uid(fx["seed"], k) for k in TOKENS]
    query = USER_CHECKS[check].format(ids=placeholders(len(ids)), tokens=placeholders(len(tokens)))
    args = (tokens + ids) if check == "u_tokens" else ([] if check == "u_audit" else ids)
    return sql(db, query, *args)
