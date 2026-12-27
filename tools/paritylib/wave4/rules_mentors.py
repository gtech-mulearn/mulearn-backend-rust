"""INTENDED rules for wave 4b's `mn:` requests (mentors part 1).

Each rule explains the WHOLE request and checks the data behind the answer (docs/adr/0009); the code is the bug
number (`D-Q2` is discovery D section 8 Q2, taken in BLUEPRINT section 6). The write users' rows are gone at replay
(`mentors_apps.forget_people`), so write rules check the answers, the `mn` row deltas and the fixtures; the seed's
own rows (users, groups, Admins, seed mentors) are read in the copies. Admins and IG leads a notice reaches are the
held links (W4-MEN-32): the seed's own and the area's `boss`/`lead` must get it, other areas' setup Admins may.
- `W4-MEN-1` the 405s Django answers with a 500.
- `W4-MEN-31` an unknown application id for a caller who is no Admin: Rust's 403 (not authorised) before the 404.
- `W4-MEN-20` an application without an organisation shows none (Django: a Company link's title of the user).
- `W4-MEN-19` the IG overview counts KAL rows no appraiser decided (Django: `mentor_review_status = 'PENDING'`): the
  scopes and that count are recomputed with Rust's SQL (crates/mentors/src/overview.rs); the other counts matched.
- `W4-MEN-9` the overview scopes are active grants on approved applications (Rust's answer recomputed); Django
  refused mentors whose approved applications have no organisation, and counted MENTOR IG links of a pending
  applicant, or of a mentor whose IG grant names another group (Django's scopes recomputed). A persona switch into
  a scope of a pending application is refused.
- `W4-MEN-10` a deactivated profile is not public (404); after the revoke Rust still answers 404 first.
- `W4-MEN-26` the persona after a revoke of its scope is learner; `W4-MEN-2-26` the fallback persona is the one
  scope Rust holds.
- `W4-MEN-2-12-20` the many-applications status list after the cascades, in Rust's order.
- `W4-MEN-8` (by number only).
The write rules are in `rules_mentors_writes` (the 400-line limit):
- `W4-MEN-33` a LinkedIn link over 60 characters is a 400 (Django: 500); nothing changes.
- `W4-MEN-36` notices are cut to the column widths (notify README), so they are written: Rust's rows are Django's
  plus the notices (and the company tier's MENTOR_APP_SUBMITTED, lost after Django's failed notice).
  `W4-MEN-36-D-Q2` an IG lead's approval, which Django silently rolled back, is made and synced.
- `W4-MEN-22` the rejected applicant's resubmission (Django: 500) and its cascade: Rust's reject sees PENDING.
- `W4-MEN-36` `w reject` after a resubmission both made (the applicant had a socials row): Django answered 200 but its
  over-long notice button rolled the rejection back; Rust rejects (`rejects`, shared with W4-MEN-22).
- `W4-MEN-12` change-company refuses a College organisation and a non-company tier; Django filed an application.
- `W4-MEN-9` the persona switch into the pending application's campus is refused.
- `W4-MEN-26` a persona switch stamps `last_persona_switched_at` and writes PERSONA_SWITCH.
- `W4-MEN-4-D-Q2` a revoke writes MENTOR_REVOKE per revoked application (BLUEPRINT C4-2) and syncs Discord; the
  revoke of the persona's scope resets it to learner (W4-MEN-26).
- `D-Q2` an assignment, and a company owner's approval, syncs each user's Discord roles; rows match.
- `W4-MEN-3`, `W4-MEN-2`, `W4-MEN-8-D-Q2` (by number only).
The `mx:` rules (mentors part 2) are in `rules_mentors_more`.
"""

from __future__ import annotations

import re

from ..core import sql
from .b_common import fixed, mark
from .mentors_apps import quoted
from .rules_answers import NOT_ALLOWED, body, django_failed, envelope_only, ok, says, unchanged
from .rules_mentors_more import RULES as MORE_RULES
from .rules_mentors_writes import (HELD, NOT_AUTH, NOT_FOUND, NOT_SCOPED, UPDATED, WRITE_RULES, fx, ig_name, name_of,
                                   nm, one, paths, refused, rejects, same_plus, sal)


SESSIONS = """(SELECT COUNT(*) FROM mentorship_session s WHERE s.entity_id = {i} AND s.session_type = '{t}'
    AND s.starts_at > UTC_TIMESTAMP(6) AND s.is_deleted = 0 AND s.status NOT IN ('CANCELLED', 'REJECTED')),
    (SELECT COUNT(*) FROM mentorship_session s WHERE s.entity_id = {i} AND s.session_type = '{t}'
    AND s.status = 'COMPLETED' AND s.is_deleted = 0)"""
MONTH = "UTC_TIMESTAMP(6) - INTERVAL 30 DAY"
LINKED = "(SELECT COUNT(*) FROM user_organization_link l WHERE l.org_id = {i} AND l.verified = 1)"
ACTIVE = """(SELECT COUNT(*) FROM user_organization_link l JOIN wallet w ON w.user_id = l.user_id
    WHERE l.org_id = {i} AND l.verified = 1 AND w.karma_last_updated_at >= {m})"""
KAL = "(SELECT COUNT(*) FROM karma_activity_log k JOIN task_list t ON t.id = k.task_id WHERE t.{c} = {i} AND {w})"
# overview.rs CAMPUS, COMPANY and IG, in column order, then the sessions.
COUNTS = {
    "CAMPUS_MENTOR": ("CAMPUS_SESSION", f"""{LINKED}, {ACTIVE}, (SELECT COUNT(*) FROM learning_circle c
        WHERE c.org_id = {{i}}), (SELECT COUNT(*) FROM karma_activity_log k WHERE k.appraiser_approved IS NULL AND
        EXISTS (SELECT 1 FROM user_organization_link l WHERE l.user_id = k.user_id AND l.org_id = {{i}}
        AND l.verified = 1)), (SELECT COUNT(*) FROM task_list t WHERE t.org_id = {{i}} AND t.active = 1)"""),
    "COMPANY_MENTOR": ("COMPANY_SESSION", f"""{LINKED}, {ACTIVE}, (SELECT COUNT(*) FROM task_list t
        WHERE t.org_id = {{i}} AND t.active = 1), {KAL.format(c="org_id", i="{i}", w="k.appraiser_approved IS NULL")},
        {KAL.format(c="org_id", i="{i}", w="k.appraiser_approved IS NOT NULL")},
        (SELECT COUNT(*) FROM ig_opportunity o WHERE o.org_id = {{i}} AND o.status = 'PUBLISHED')"""),
    "IG_MENTOR": ("IG_SESSION", f"""(SELECT COUNT(*) FROM user_ig_link l WHERE l.ig_id = {{i}}
        AND l.assignment_type = 'LEARNER' AND l.is_active = 1), (SELECT COUNT(*) FROM user_ig_link l JOIN wallet w
        ON w.user_id = l.user_id WHERE l.ig_id = {{i}} AND l.assignment_type = 'LEARNER' AND l.is_active = 1
        AND w.karma_last_updated_at >= {{m}}), (SELECT COUNT(*) FROM learning_circle c WHERE c.ig_id = {{i}}),
        (SELECT COUNT(*) FROM ig_opportunity o WHERE o.ig_id = {{i}} AND o.status = 'PUBLISHED'),
        (SELECT COUNT(*) FROM task_list t WHERE t.ig_id = {{i}} AND t.active = 1),
        {KAL.format(c="ig_id", i="{i}", w="k.appraiser_approved IS NULL")}"""),
}


def metrics(db: str, tier: str, sid: str) -> dict:
    """overview::compute for one scope."""
    stype, head = COUNTS[tier]
    q = "SELECT " + head + ", " + SESSIONS
    v = [int(x) for x in sql(db, q.format(i=quoted([sid]), t=stype, m=MONTH))[0]]
    if tier == "CAMPUS_MENTOR":
        return {"total_learners": v[0], "active_learners": v[1], "inactive_learners": v[0] - v[1],
                "upcoming_sessions": v[5], "completed_sessions": v[6], "campus_learning_circles": v[2],
                "pending_task_reviews": v[3], "campus_tasks": v[4]}
    if tier == "COMPANY_MENTOR":
        return {"total_assigned_learners": v[0], "active_learners": v[1], "inactive_learners": v[0] - v[1],
                "gigs_tasks": v[2], "pending_appraisals": v[3], "completed_appraisals": v[4],
                "upcoming_sessions": v[6], "completed_sessions": v[7], "open_opportunities": v[5]}
    return {"total_ig_learners": v[0], "active_ig_learners": v[1], "inactive_ig_learners": v[0] - v[1],
            "upcoming_sessions": v[6], "completed_sessions": v[7], "pending_tasks": v[5],
            "ig_learning_circles": v[2], "open_opportunities": v[3], "ig_tasks": v[4]}


def overview(db: str, uid: str) -> list[dict]:
    """Rust's `overview/` scopes of `uid`: scopes::of (active grants on approved applications), names, metrics."""
    out = []
    for t, sid in sql(db, """SELECT DISTINCT g.scope_type, g.scope_id FROM mentor_scope_grant g
                             JOIN mentor_application a ON a.id = g.application_id WHERE a.user_id = %s
                             AND a.status = 'APPROVED' AND g.is_active = 1 ORDER BY 1, 2""", uid):
        if t in COUNTS and sid != "NULL":
            table, col = ("interest_group", "name") if t == "IG_MENTOR" else ("organization", "title")
            out.append({"scope_type": t, "scope_id": sid, "scope_name": one(db, f"SELECT {col} FROM {table} "
                        "WHERE id = %s", sid), "metrics": metrics(db, t, sid)})
    return out


def django_scopeless(db: str, uid: str) -> bool:
    """get_mentor_overview finds nothing: no approved campus or company application with an organisation and no
    active MENTOR IG link."""
    return one(db, """SELECT (SELECT COUNT(*) FROM mentor_application WHERE user_id = %s AND status = 'APPROVED'
                      AND org_id IS NOT NULL AND mentor_tier IN ('CAMPUS_MENTOR', 'COMPANY_MENTOR'))
                      + (SELECT COUNT(*) FROM user_ig_link WHERE user_id = %s AND assignment_type = 'MENTOR'
                      AND is_active = 1)""", uid, uid) == "0"


def django_scopes(db: str, uid: str) -> set[tuple[str, str]]:
    """get_mentor_overview's scopes: approved campus and company applications with an organisation, and active
    MENTOR IG links."""
    rows = sql(db, """SELECT mentor_tier, org_id FROM mentor_application WHERE user_id = %s AND status = 'APPROVED'
                      AND org_id IS NOT NULL AND mentor_tier IN ('CAMPUS_MENTOR', 'COMPANY_MENTOR')
                      UNION SELECT 'IG_MENTOR', ig_id FROM user_ig_link WHERE user_id = %s
                      AND assignment_type = 'MENTOR' AND is_active = 1""", uid, uid)
    return {(t, i) for t, i in rows}


def r_overview(req, dj, rs, diffs, ctx):
    if not nm(req).startswith("overview "):
        return None
    uid, rdb, ddb = req["meta"]["user"], ctx["args"].rs_db, ctx["args"].dj_db
    mine = overview(rdb, uid)
    if refused(dj, 403, NOT_SCOPED) and says(rs, 200, "Mentor dashboard fetched successfully.") and mine \
            and ok(rs) == {"scopes": mine} and django_scopeless(ddb, uid):
        return "Rust's scopes are its active grants on approved applications (recomputed)"
    held = {(s["scope_type"], s["scope_id"]) for s in mine}
    if ok(dj) and mine and ok(rs) == {"scopes": mine} and held != django_scopes(ddb, uid) \
            and {(s["scope_type"], s["scope_id"]) for s in ok(dj)["scopes"]} == django_scopes(ddb, uid):
        return "Rust's scopes are its active grants (recomputed); Django's are its MENTOR links and organisations"
    if refused(rs, 403, NOT_SCOPED) and not mine and ok(dj):
        igs = {r[0] for r in sql(ddb, "SELECT ig_id FROM user_ig_link WHERE user_id = %s AND assignment_type = "
                                      "'MENTOR' AND is_active = 1", uid)}
        got = ok(dj)["scopes"]
        if igs and {s["scope_id"] for s in got} == igs and all(s["scope_type"] == "IG_MENTOR" for s in got):
            return "grants of a pending application are no scope; Django counted MENTOR IG links"
    pend = re.compile(r"\.response\.scopes\[(\d+)\]\.metrics\.pending_tasks")
    ids = lambda xs: [(x["scope_type"], x["scope_id"], x["scope_name"]) for x in xs]  # noqa: E731
    if not (ok(dj) and ok(rs) and ids(ok(rs)["scopes"]) == ids(mine) and all(pend.fullmatch(p) for p in paths(diffs))):
        return None
    for d in diffs:  # the other counts matched Django's; later areas' circles and links move them at replay
        s = mine[int(pend.fullmatch(d["path"]).group(1))]
        if d["rs"] != s["metrics"]["pending_tasks"] or str(d["dj"]) != one(
                ddb, "SELECT COUNT(*) FROM karma_activity_log k JOIN task_list t ON t.id = k.task_id "
                     "WHERE t.ig_id = %s AND k.mentor_review_status = 'PENDING'", s["scope_id"]):
            return None
    return "pending tasks are KAL rows no appraiser decided (recomputed); Django's mentor status"


def r_overview_campus(req, dj, rs, diffs, ctx):
    f = fx(req)
    if nm(req) != "w overview campus" or not (ok(dj) and ok(rs)):
        return None
    db, me = ctx["args"].dj_db, f["as3"][0]
    active = one(db, f"SELECT COUNT(*) FROM wallet WHERE user_id = %s AND karma_last_updated_at >= {MONTH}", me) == "1"
    moved = "active_learners" if active else "inactive_learners"  # the one learner's activity in the last 30 days
    want = {".response.scopes[0].metrics." + k for k in ("total_learners", moved, "pending_task_reviews")}
    scope, got = ok(dj)["scopes"][0], {d["path"].rsplit(".", 1)[1]: d["dj"] for d in diffs}
    pending = one(db, "SELECT COUNT(*) FROM karma_activity_log WHERE user_id = %s AND mentor_review_status = 'PENDING'",
                  me)
    if paths(diffs) == want and scope["scope_id"] == f["orgs"]["col"] and got["total_learners"] == 1 \
            and got[moved] == 1 and str(got["pending_task_reviews"]) == pending \
            and set(ok(rs)["scopes"][0]["metrics"].values()) == {0}:
        return "see the bug note"
    return None


def r_reject_lost(req, dj, rs, diffs, ctx):
    if nm(req) != "w reject" or not says(dj, 200, UPDATED.format("REJECTED")) or paths(diffs) != {"<rows:mn>"}:
        return None
    if rejects(req, rs, diffs, ctx):
        return "Django's over-long notice button rolled its rejection back (answering 200); Rust rejects"
    return None


# ------------------------------------------------------------------------------------------------ reads


def r_405(req, dj, rs, diffs, ctx):
    if nm(req).startswith("405 ") and django_failed(dj) and says(rs, 405, NOT_ALLOWED.format(req["method"])) \
            and envelope_only(diffs):
        return f"Django fails on {req['method']}; Rust answers 405"
    return None


def r_unknown_app(req, dj, rs, diffs, ctx):
    nope, uid, rdb = fixed(req["meta"]["seed"], "mn", "nope"), req["meta"]["user"], ctx["args"].rs_db
    if f"/{nope}/" not in req["path"] or not (refused(dj, 404, "Mentor application not found.")
                                              and refused(rs, 403, NOT_AUTH.get(req["method"], ""))):
        return None
    known = one(rdb, "SELECT COUNT(*) FROM mentor_application WHERE id = %s", nope)
    admin = one(rdb, f"""SELECT COUNT(*) FROM user_role_link l JOIN role r ON r.id = l.role_id
                         WHERE l.user_id = %s AND r.title = 'Admins' AND {HELD}""", uid)
    if known == "0" and admin == "0" and uid != fx(req).get("boss", [None])[0] and envelope_only(diffs) \
            and unchanged(diffs, "mn"):
        return "a caller who is no Admin learns nothing about an unknown application id"
    return None


def r_no_org(req, dj, rs, diffs, ctx):
    at = re.compile(r"\.response\[(\d+)\]\.organization")
    if not (ok(dj) and ok(rs)) or not diffs or not all(at.fullmatch(p) for p in paths(diffs)):
        return None
    uid = req["meta"]["user"]
    titles = {r[0] for r in sql(ctx["args"].dj_db, """SELECT o.title FROM user_organization_link l JOIN organization o
                                ON o.id = l.org_id WHERE l.user_id = %s AND o.org_type = 'Company'""", uid)}
    for d in diffs:
        row = ok(rs)[int(at.fullmatch(d["path"]).group(1))]
        if d["rs"] is not None or d["dj"] not in titles or \
                one(ctx["args"].rs_db, "SELECT IFNULL(org_id, '-') FROM mentor_application WHERE id = %s",
                    row["id"]) != "-":
            return None
    return "an application without an organisation shows none"


def r_inactive_profile(req, dj, rs, diffs, ctx):
    n, f = nm(req), fx(req)
    um = req["path"].rstrip("/").rsplit("/", 1)[1]
    if n == "w public profile revoked":
        if um == f["um"]["d_on"] and refused(dj, 403, "This user is not an approved mentor.") \
                and refused(rs, 404, NOT_FOUND) and envelope_only(diffs):
            return "the deactivated profile is checked first"
        return None
    if not (n.startswith("public ") or n == "w public profile deactivated") or not refused(rs, 404, NOT_FOUND) \
            or body(rs) != {} or dj["status"] != 200:
        return None
    if n.startswith("w "):
        gone = um == f["um"]["d_on"] and (body(dj) or {}).get("muid") == f["d_on"][1]
    else:
        gone = one(ctx["args"].rs_db, "SELECT is_active FROM user_mentor WHERE id = %s", um) == "0"
        gone = gone and (body(dj) == [] if "availability" in n else (body(dj) or {}).get("id") == um)
    return "a deactivated mentor profile is not public" if gone else None


# ------------------------------------------------------------------------------------------------ writes


def company_persona(req) -> dict:
    """Django's persona answer for `m_co`: the company scope `co1`."""
    return {"active_persona": "mentor", "active_scope_type": "COMPANY_MENTOR",
            "active_scope_id": fx(req)["orgs"]["co1"], "active_scope_name": f"{mark(req['meta']['seed'])} mn mnco1"}


def r_persona_after(req, dj, rs, diffs, ctx):
    if nm(req) == "w persona after revoke" and ok(dj) == company_persona(req) and ok(rs) == {
            "active_persona": "learner", "active_scope_type": None, "active_scope_id": None,
            "active_scope_name": None}:
        return "the revoke of the persona's scope reset it to learner"
    return None


def r_persona_fallback(req, dj, rs, diffs, ctx):
    if nm(req) != "w persona fallback":
        return None
    f = fx(req)
    me, ig = f["m_co"][0], f["ig"]
    if ok(dj) == company_persona(req) and ok(rs) == {
            "active_persona": "mentor", "active_scope_type": "IG_MENTOR", "active_scope_id": ig,
            "active_scope_name": ig_name(ctx, ig)} and same_plus(
            diffs, rs_add=[("set", me, f"mentor|IG_MENTOR|{ig}|switched"),
                           sal(me, "PERSONA_SWITCH", me, "user_settings")],
            rs_drop=[("set", me, "learner|-|-|switched")]):
        return "the fallback is the one scope Rust holds (cascade of W4-MEN-2)"
    return None


def r_status_many(req, dj, rs, diffs, ctx):
    f = fx(req)
    if nm(req) != "w status many" or not (ok(dj) and ok(rs)) or paths(diffs) - {".response[len]"}:
        return None
    t = mark(req["meta"]["seed"])
    owner, boss = name_of(ctx, f["owner"][0]), name_of(ctx, f["boss"][0])
    want = []
    for e in ok(dj):
        e = dict(e)
        if (e["mentor_tier"], e["status"], e["organization"]) == ("COMPANY_MENTOR", "PENDING", f"{t} mn mncol"):
            continue  # W4-MEN-12
        if e["id"] == f["app"]["m_co_co"]:
            if (e["status"], e["verified_by"]) != ("APPROVED", owner):
                return None
            e.update(status="GRANT_REVOKED", verified_by=boss)  # W4-MEN-2
        if e["id"] == f["app"]["m_co"]:
            e["organization"] = None  # W4-MEN-20
        want.append(e)
    strip = lambda xs: sorted(repr(sorted((k, v) for k, v in x.items() if k not in ("id", "created_at", "verified_at")))
                              for x in xs)  # noqa: E731
    got = ok(rs)
    if strip(got) == strip(want) and got == sorted(got, key=lambda x: (x["created_at"], x["id"]), reverse=True):
        return "the list after those cascades, newest first, then by id"
    return None


RULES = (("W4-MEN-1", r_405), ("W4-MEN-31", r_unknown_app), ("W4-MEN-20", r_no_org), ("W4-MEN-9-19", r_overview),
         ("W4-MEN-8", r_overview_campus), ("W4-MEN-10", r_inactive_profile), ("W4-MEN-26", r_persona_after),
         ("W4-MEN-2-26", r_persona_fallback), ("W4-MEN-2-12-20", r_status_many), ("W4-MEN-36", r_reject_lost)) \
    + WRITE_RULES + MORE_RULES
