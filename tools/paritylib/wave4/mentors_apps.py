"""Wave 4b, mentors part 1 (`mn:`, discovery D §3.1-§3.4, ops #1-#32): the read phase, and the helpers the four
mentor modules share (callers picked from the seed, snapshots of the users' settings, the row check and the
cleanup).

Read phase: seed mentors only, never written. Per seed (`nth`) an active and a deactivated APPROVED mentor of each
tier (IG, campus, company), a PENDING applicant who holds an active grant (a seed artefact: Django grants only on
approval), a session-creating mentor, an IG lead, a Campus Lead, a Lead Enabler, a company owner, the Admin, a plain
learner (`people`, index 0) and anonymous. Every mentor picked has a `user_settings` row, so `persona/status/` (which
creates one on Django, W4-MEN-29) writes nothing. `overview/` reads drop Django's cached scope figures first
(`:1:mentor_dash_scope:<type>:<id>`, Redis db 1), so each server computes its own. The seed has no application
with an organisation, so Django's company-owner checks never match a seed application.

The cases the numbered differences change are sent too: deactivated public profiles (W4-MEN-10), grants of an
unknown application asked by a learner (W4-MEN-31), overview scopes (W4-MEN-9, -19), status organisations
(W4-MEN-20) and the two always-failing `admin/assign/` combinations (W4-MEN-1).
"""

from __future__ import annotations

from urllib.parse import quote

from ..core import sql
from .b_common import ACTIVE, NEW, admin, adder, broken, drop_cache, fixed, forget, nth, people

P = "/api/v1/dashboard/mentor/"
MASK = NEW + (r"\.response(.*\.)?(verified_at|granted_at|revoked_at|last_persona_switched_at|date|requested_at|"
              r"approved_at)",)
MENTOR = """EXISTS (SELECT 1 FROM user_role_link rl JOIN role r ON r.id = rl.role_id WHERE rl.user_id = u.id
            AND r.title = 'Mentor' AND rl.verified = 1 AND rl.is_active = 1)"""
SETTINGS = "EXISTS (SELECT 1 FROM user_settings s WHERE s.user_id = u.id)"


def quoted(ids) -> str:
    return ", ".join("'" + i.replace("'", "''") + "'" for i in ids) or "''"


def mentors(db: str, tier: str, status: str, active: int, extra: str = "") -> list[list[str]]:
    """Seed mentors of a tier and application status with a verified, active Mentor link and a settings row:
    [user id, muid, user_mentor id, application id]."""
    return sql(db, f"""SELECT u.id, u.muid, m.id, a.id FROM mentor_application a JOIN user u ON u.id = a.user_id
                       JOIN user_mentor m ON m.user_id = a.user_id
                       WHERE a.mentor_tier = %s AND a.status = %s AND m.is_active = {active} AND {ACTIVE}
                         AND {MENTOR} AND {SETTINGS} {extra} ORDER BY u.id""", tier, status)


def holders(db: str, titles: tuple) -> list[list[str]]:
    """Users with a verified, active link to one of `titles`: [id, muid]."""
    return sql(db, f"""SELECT DISTINCT u.id, u.muid FROM user u JOIN user_role_link rl ON rl.user_id = u.id
                       JOIN role r ON r.id = rl.role_id WHERE rl.verified = 1 AND rl.is_active = 1 AND {ACTIVE}
                         AND r.title IN ({quoted(titles)}) ORDER BY u.id""")


def scope_keys(db: str, user_id: str) -> list[str]:
    """Django's cache keys for every scope either server may show the user (grants and MENTOR IG links)."""
    rows = sql(db, """SELECT g.scope_type, g.scope_id FROM mentor_scope_grant g JOIN mentor_application a
                      ON a.id = g.application_id WHERE a.user_id = %s AND g.scope_id IS NOT NULL
                      UNION SELECT 'IG_MENTOR', ig_id FROM user_ig_link WHERE user_id = %s
                      AND assignment_type = 'MENTOR'""", user_id, user_id)
    return [f":1:mentor_dash_scope:{t}:{i}" for t, i in rows]


def cold(keys: list[str]):
    """A `before` hook that drops the given overview cache keys."""
    return lambda: drop_cache(*keys)


def snapshot(db: str, ids: list[str]) -> dict:
    """What the cleanup restores for the write users: their settings and socials rows (persona columns, LinkedIn)
    and the ids of their seed IG and organisation links."""
    u = quoted(ids)
    return {"settings": sql(db, f"""SELECT user_id, active_persona, active_role_link_id, active_ig_id,
                                    last_persona_switched_at, active_scope_type, active_scope_id,
                                    preferred_mentor_tier, updated_by, updated_at FROM user_settings
                                    WHERE user_id IN ({u})"""),
            "socials": sql(db, f"SELECT user_id, linkedin, updated_by, updated_at FROM socials WHERE user_id IN ({u})"),
            "uil": [r[0] for r in sql(db, f"SELECT id FROM user_ig_link WHERE user_id IN ({u})")],
            "uol": [r[0] for r in sql(db, f"SELECT id FROM user_organization_link WHERE user_id IN ({u})")]}


def _lit(v: str) -> str:
    return "NULL" if v == "NULL" else "'" + v.replace("\\", "\\\\").replace("'", "''") + "'"


def restore(ids: list[str], snap: dict) -> list[str]:
    """Statements that put the users' settings and socials rows back as the snapshot has them."""
    u = quoted(ids)
    cols = ("active_persona", "active_role_link_id", "active_ig_id", "last_persona_switched_at", "active_scope_type",
            "active_scope_id", "preferred_mentor_tier", "updated_by", "updated_at")
    out = [f"DELETE FROM user_settings WHERE user_id IN ({u}) AND user_id NOT IN "
           f"({quoted([r[0] for r in snap['settings']])})",
           f"DELETE FROM socials WHERE user_id IN ({u}) AND user_id NOT IN ({quoted([r[0] for r in snap['socials']])})"]
    for r in snap["settings"]:
        sets = ", ".join(f"{c} = {_lit(v)}" for c, v in zip(cols, r[1:]))
        out.append(f"UPDATE user_settings SET {sets} WHERE user_id = {_lit(r[0])}")
    for r in snap["socials"]:
        out.append(f"UPDATE socials SET linkedin = {_lit(r[1])}, updated_by = {_lit(r[2])}, updated_at = {_lit(r[3])} "
                   f"WHERE user_id = {_lit(r[0])}")
    return out


def forget_people(args, ids: list[str], snap: dict, orgs: list[str], companies: list[str] = (),
                  first: list[str] = ()) -> None:
    """Remove from both copies everything a seed's mentor setup and requests made for `ids` (the area's write
    users, who held only learner roles when picked): notices, audit rows, applications, grants, profiles, role links
    other than Student/Mulearner, IG and organisation links the snapshot does not hold, the area's companies and
    organisations; then restore their settings and socials. `first` runs before (the area's own child rows)."""
    u, o = quoted(ids), quoted(orgs)
    forget(args, *first,
           f"DELETE FROM notification WHERE user_id IN ({u}) OR created_by IN ({u}) OR actor_id IN ({u})",
           f"DELETE FROM system_action_log WHERE actor_user_id IN ({u}) OR subject_user_id IN ({u})",
           f"""DELETE g FROM mentor_scope_grant g JOIN mentor_application a ON a.id = g.application_id
               WHERE a.user_id IN ({u})""",
           f"DELETE FROM mentor_application WHERE user_id IN ({u})",
           f"DELETE FROM user_mentor WHERE user_id IN ({u})",
           f"""DELETE l FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id IN ({u})
               AND r.title NOT IN ('Student', 'Mulearner')""",
           f"DELETE FROM user_ig_link WHERE user_id IN ({u}) AND id NOT IN ({quoted(snap['uil'])})",
           f"DELETE FROM user_organization_link WHERE (user_id IN ({u}) AND id NOT IN ({quoted(snap['uol'])})) "
           f"OR org_id IN ({o})",
           f"DELETE FROM company WHERE id IN ({quoted(companies)})",
           f"DELETE FROM college WHERE org_id IN ({o})",
           f"DELETE FROM organization WHERE id IN ({o})",
           *restore(ids, snap))


PEOPLE_ROWS = """SELECT 'app', a.user_id, CONCAT_WS('|', a.mentor_tier, IFNULL(a.org_id, '-'), a.status,
                        IFNULL(a.verification_note, '-'), IFNULL(a.preferred_ig_ids, '-'),
                        IFNULL(a.verified_by_id, '-'), IF(a.nomination_expires_at IS NULL, '-', 'expires'))
                 FROM mentor_application a WHERE a.user_id IN ({u})
                 UNION ALL SELECT 'grant', a.user_id, CONCAT_WS('|', a.mentor_tier, g.scope_type,
                        IFNULL(g.scope_id, '-'), g.is_active, g.granted_by, IFNULL(g.revoked_by, '-'))
                 FROM mentor_scope_grant g JOIN mentor_application a ON a.id = g.application_id WHERE a.user_id IN ({u})
                 UNION ALL SELECT 'um', m.user_id, CONCAT_WS('|', IFNULL(m.about, '-'), IFNULL(m.expertise, '-'),
                        IFNULL(m.hours, '-'), m.mentor_tier, m.status, m.is_active) FROM user_mentor m
                 WHERE m.user_id IN ({u})
                 UNION ALL SELECT 'role', l.user_id, CONCAT_WS('|', r.title, l.verified, l.is_active)
                 FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id IN ({u})
                 UNION ALL SELECT 'uil', l.user_id, CONCAT_WS('|', l.ig_id, l.assignment_type, l.is_active)
                 FROM user_ig_link l WHERE l.user_id IN ({u})
                 UNION ALL SELECT 'uol', l.user_id, CONCAT_WS('|', l.org_id, l.verified) FROM user_organization_link l
                 WHERE l.user_id IN ({u})
                 UNION ALL SELECT 'set', s.user_id, CONCAT_WS('|', s.active_persona, IFNULL(s.active_scope_type, '-'),
                        IFNULL(s.active_scope_id, '-'), IF(s.last_persona_switched_at IS NULL, '-', 'switched'))
                 FROM user_settings s WHERE s.user_id IN ({u})
                 UNION ALL SELECT 'soc', s.user_id, IFNULL(s.linkedin, '-') FROM socials s WHERE s.user_id IN ({u})
                 UNION ALL SELECT 'sal', x.actor_user_id, CONCAT_WS('|', x.action_type, IFNULL(x.subject_user_id, '-'),
                        x.entity_name, IFNULL(x.ig_id, '-')) FROM system_action_log x
                 WHERE x.actor_user_id IN ({u}) OR x.subject_user_id IN ({u})
                 UNION ALL SELECT 'note', n.user_id, CONCAT_WS('|', n.title, LEFT(n.description, 80), n.created_by)
                 FROM notification n WHERE n.user_id IN ({u}) OR n.created_by IN ({u})"""


def people_rows(db: str, ids: list[str], more: str = "") -> list[list[str]]:
    """The mentor rows of `ids` in one query (`more`: further UNION ALL parts of the area)."""
    return sql(db, (PEOPLE_ROWS + more + " ORDER BY 1, 2, 3").format(u=quoted(ids)))


# ---------------------------------------------------------------------------------------------- mn read phase

LIST_QS = ("", "?perPage=10&pageIndex=2", "?status=PENDING", "?status=APPROVED", "?mentor_tier=IG_MENTOR",
           "?mentor_tier=COMPANY_MENTOR&status=PENDING", "?search=zzqx", "?sortBy=created_at", "?sortBy=-created_at",
           "?sortBy=status", "?sortBy=user_full_name")


def mn_read_fixtures(db: str, seed: int) -> dict:
    fx = {"admin": admin(db), "learner": people(db, "mn", seed, 1)[0]}
    for key, tier, status, active in (("ig_on", "IG_MENTOR", "APPROVED", 1), ("ig_off", "IG_MENTOR", "APPROVED", 0),
                                      ("ca_on", "CAMPUS_MENTOR", "APPROVED", 1),
                                      ("ca_off", "CAMPUS_MENTOR", "APPROVED", 0),
                                      ("co_on", "COMPANY_MENTOR", "APPROVED", 1),
                                      ("co_off", "COMPANY_MENTOR", "APPROVED", 0)):
        fx[key] = nth(mentors(db, tier, status, active), seed)
    fx["pend"] = nth(mentors(db, "IG_MENTOR", "PENDING", 1, """AND EXISTS (SELECT 1 FROM mentor_scope_grant g
                     WHERE g.application_id = a.id AND g.is_active = 1)"""), seed)
    fx["sess"] = nth(sql(db, f"""SELECT u.id, u.muid, m.id FROM user u JOIN user_mentor m ON m.user_id = u.id
                                 WHERE m.is_active = 1 AND {ACTIVE} AND {MENTOR} AND {SETTINGS}
                                   AND EXISTS (SELECT 1 FROM mentorship_session s WHERE s.created_by = u.id
                                   AND s.is_deleted = 0) ORDER BY u.id"""), seed, 3)
    fx["lead"] = nth(holders(db, ("AI IGLead", "CLOUD IGLead", "WEB IGLead")), seed)
    fx["campus_lead"] = nth(holders(db, ("Campus Lead",)), seed)
    fx["enabler"] = nth(holders(db, ("Lead Enabler",)), seed)
    fx["owner"] = nth(sql(db, f"""SELECT u.id, u.muid FROM company c JOIN user u ON u.id = c.company_user_id
                                  WHERE c.status = 'verified' AND {ACTIVE} ORDER BY c.id"""), seed)
    fx["word"] = quote(sql(db, "SELECT full_name FROM user WHERE id = %s", fx["ig_on"][0])[0][0].split()[0])
    fx["keys"] = {k: scope_keys(db, fx[k][0]) for k in ("ig_on", "ca_on", "co_on", "pend", "sess", "learner")}
    return fx


def mn_read_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "mn:", P, fx, seed)
    nope = fixed(seed, "mn", "nope")
    app = {k: fx[k][3] for k in ("ig_on", "ig_off", "ca_on", "co_on", "co_off", "pend")}
    um = {k: fx[k][2] for k in ("ig_on", "ig_off", "ca_on", "co_off", "pend")}
    # 3.1 applications
    add("register none", "GET", "register/", "learner")
    add("register newest", "GET", "register/", "pend")
    add("register own", "GET", f"register/?id={app['ig_on']}", "ig_on")
    add("register other's", "GET", f"register/?id={app['co_on']}", "ig_on")
    add("register unknown", "GET", f"register/?id={nope}", "ig_on")
    add("register anon", "GET", "register/", None)
    for who in ("ig_on", "co_off", "ca_on", "pend", "learner"):
        add(f"status {who}", "GET", "status/", who)
    add("preferred-igs own", "GET", f"{app['ig_on']}/preferred-igs/", "ig_on")
    add("preferred-igs pending", "GET", f"{app['pend']}/preferred-igs/", "pend")
    add("preferred-igs other's", "GET", f"{app['co_on']}/preferred-igs/", "ig_on")
    add("preferred-igs learner", "GET", f"{app['ig_on']}/preferred-igs/", "learner")
    # 3.2 admin review and grants
    for q in LIST_QS + (f"?search={fx['word']}",):
        add(f"list{q}", "GET", f"list/{q}", "admin")
    add("list learner", "GET", "list/", "learner")
    add("list anon", "GET", "list/", None)
    for q in ("", "?perPage=10&pageIndex=2", "?mentor_tier=CAMPUS_MENTOR", "?low_rating=true",
              "?low_rating=true&mentor_tier=IG_MENTOR", f"?search={fx['word']}"):
        add(f"roster{q}", "GET", f"roster/{q}", "admin")
    add("roster learner", "GET", "roster/", "learner")
    for q in ("", "?perPage=5&pageIndex=2", f"?search={fx['word']}", "?sortBy=-created_at"):
        add(f"change-requests{q}", "GET", f"change-requests/{q}", "admin")
    add("change-requests learner", "GET", "change-requests/", "learner")
    for key in ("ig_on", "pend", "co_off"):
        add(f"detail {key}", "GET", f"detail/{app[key]}/", "admin")
    add("detail unknown", "GET", f"detail/{nope}/", "admin")
    add("detail learner", "GET", f"detail/{app['ig_on']}/", "learner")
    for key in ("co_on", "ig_on", "pend"):
        add(f"grants {key}", "GET", f"{app[key]}/grants/", "admin")
    add("grants unknown", "GET", f"{nope}/grants/", "admin")
    add("grants learner", "GET", f"{app['co_on']}/grants/", "learner")
    add("grants unknown learner", "GET", f"{nope}/grants/", "learner")
    add("grants owner", "GET", f"{app['co_on']}/grants/", "owner")
    add("grants self", "GET", f"{app['co_on']}/grants/", "co_on")
    # 3.3 deactivated list. Every deactivated seed profile has the same `updated_at`, and Django's default order is
    # `-updated_at` alone, so its page of a tie is undefined; with `sortBy` Django adds the pk, as Rust's `m.id` does.
    # The default order is sent on a search that finds one row.
    for q in (f"?search={fx['ig_off'][1]}", "?sortBy=updated_at", "?sortBy=-updated_at",
              "?sortBy=-updated_at&perPage=5&pageIndex=2"):
        add(f"deactivated{q}", "GET", f"admin/deactivated/{q}", "admin")
    add("deactivated learner", "GET", "admin/deactivated/", "learner")
    # 3.4 profile, analytics, activity, overview, persona, public
    for who in ("ig_on", "ig_off", "co_on", "pend", "learner"):
        add(f"profile {who}", "GET", "profile/", who)
    for who in ("ig_on", "ca_on", "co_off", "learner"):
        add(f"completion {who}", "GET", "profile/completion/", who)
    for who in ("sess", "ig_on", "learner"):
        add(f"analytics {who}", "GET", "analytics/personal/", who)
    for q in ("", "?perPage=2&pageIndex=2", "?search=SESSION", "?sortBy=date", "?sortBy=-date"):
        add(f"activity{q}", "GET", f"activity/{q}", "sess")
    for who in ("campus_lead", "enabler", "learner"):
        add(f"activity {who}", "GET", "activity/", who)
    for who in ("ig_on", "ca_on", "co_on", "pend", "sess", "learner"):
        add(f"overview {who}", "GET", "overview/", who, before=cold(fx["keys"][who]))
    add("overview anon", "GET", "overview/", None)
    for who in ("ig_on", "pend", "ig_off", "co_on", "learner"):
        add(f"persona current {who}", "GET", "persona/current/", who)
    for who in ("ig_on", "co_on", "learner"):
        add(f"persona status {who}", "GET", "persona/status/", who)
    for key in ("ig_on", "ig_off", "ca_on", "co_off", "pend"):
        add(f"public profile {key}", "GET", f"public/profile/{um[key]}/", "learner")
        add(f"public availability {key}", "GET", f"public/availability/{um[key]}/", "learner")
    add("public profile unknown", "GET", f"public/profile/{nope}/", "learner")
    add("public availability unknown", "GET", f"public/availability/{nope}/", "learner")
    add("public profile anon", "GET", f"public/profile/{um['ig_on']}/", None)
    broken(add, (("DELETE", "admin/assign/", "admin/assign/"),
                 ("POST", f"admin/assign/{fx['ig_on'][1]}/", "admin/assign/<muid>/")), "admin")
    return reqs
