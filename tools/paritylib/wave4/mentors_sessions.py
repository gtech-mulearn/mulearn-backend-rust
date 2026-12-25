"""Wave 4b, mentors part 2 (`mx:`, discovery D §3.5-§3.10, ops #33-#73): sessions, participants, availability,
student session requests, mentor task proposals and opportunities. This module holds the read phase, the write
fixtures, `setup_mx`, the row check and the cleanup; `mentors_more` holds the write requests.

Read phase (seed rows, never written): a mentor who created two sessions or more, one of their sessions and another
mentor's, a deleted session and its (Mentor) creator (W4-MEN-14), a learner with three session links or more, a
student who requested a session, a second mentor with MENTOR IG links, the Admin, a plain learner (`people`, index 0)
and anonymous. The seed's two availability slots belong to a user with no mentor profile or role, and it has no
mentor task proposal and no opportunity, so those lists answer empty on the seed; the writes fill them.

`setup_mx` makes, in both copies with fixed ids (`fixed(seed, "mx", ...)`) and `W4B<seed> ` titles: an Admin
(`boss`); a College (`col`) and a Company (`co`) organisation; mentors `ig_m` (IG X: grant and MENTOR link),
`ca_m` (campus, plus a PENDING company application with an active grant, W4-MEN-9), `co_m` (company), `off_m`
(deactivated), `rev_m` (campus, plus a GRANT_REVOKED IG application whose grant is inactive, W4-MEN-11) and `g_m`
(the global MENTOR tier, W4-MEN-30); LEARNER links to X for `mentee1` and `req`, a verified `col` link for
`mentee2`; sessions in every state the writes need (future, under one minute, completed with an attended mentee,
pending approval, requested, full, campus); slots, a pending and an approved task proposal (`#w4b<seed>-mx-...`)
and four opportunities. X is the first group (rotated by seed) none of the joining users links to.
"""

from __future__ import annotations

import datetime as dt
from urllib.parse import quote

from ..core import sql
from .b_common import (ACTIVE, WHEN, admin, adder, at, broken, fixed, insert, mark, mentor, member, nth, org, people,
                       role, slug)
from .mentors_apps import MENTOR, SETTINGS, P, forget_people, people_rows, quoted, snapshot

NAMES = ("boss", "ig_m", "ca_m", "co_m", "off_m", "rev_m", "g_m", "mentee1", "mentee2", "req", "stranger", "add_t")
SESSIONS = ("s_sched", "s_short", "s_done", "s_del", "s_pa", "s_pa2", "s_req", "s_req2", "s_early", "s_camp", "s_full")
LINKS = ("l_sched_m", "l_short_m", "l_done_m", "l_done_e", "l_early_m", "l_req_e", "l_req2_e", "l_camp_m",
         "l_full_m", "l_full_e")
KEYS = SESSIONS + LINKS + ("sl1", "sl2", "sl_ca", "t_pend", "t_appr", "o_draft", "o_pub", "o_arch", "o_rev", "g_rev",
                           "nope")


def mx_read_fixtures(db: str, seed: int) -> dict:
    creator = nth(sql(db, f"""SELECT u.id, u.muid FROM user u JOIN user_mentor m ON m.user_id = u.id
                              WHERE m.is_active = 1 AND {ACTIVE} AND {MENTOR} AND {SETTINGS}
                                AND (SELECT COUNT(*) FROM mentorship_session s WHERE s.created_by = u.id
                                     AND s.is_deleted = 0) >= 2 ORDER BY u.id"""), seed)
    own = nth(sql(db, "SELECT id, title FROM mentorship_session WHERE created_by = %s AND is_deleted = 0 ORDER BY id",
                  creator[0]), seed)
    gone = nth(sql(db, f"""SELECT s.id, u.id, u.muid FROM mentorship_session s JOIN user u ON u.id = s.created_by
                           WHERE s.is_deleted = 1 AND {MENTOR} ORDER BY s.id"""), seed)
    igm = nth(sql(db, f"""SELECT DISTINCT u.id, u.muid FROM user u JOIN user_ig_link l ON l.user_id = u.id
                          AND l.assignment_type = 'MENTOR' AND l.is_active = 1 JOIN user_mentor m ON m.user_id = u.id
                          WHERE m.is_active = 1 AND u.id <> %s AND {ACTIVE} AND {MENTOR} AND {SETTINGS}
                          ORDER BY u.id""", creator[0]), seed)
    return {"admin": admin(db), "learner": people(db, "mx", seed, 1)[0], "creator": creator, "own": own[0],
            "word": quote(own[1]), "del_creator": gone[1:], "gone": gone[0], "ig_mentor": igm,
            "other": nth(sql(db, "SELECT id FROM mentorship_session WHERE created_by <> %s AND is_deleted = 0 "
                                 "ORDER BY id", creator[0]), seed)[0],
            "member": nth(sql(db, f"""SELECT u.id, u.muid FROM user u WHERE {ACTIVE} AND (SELECT COUNT(*)
                                      FROM mentorship_session_user_link l WHERE l.user_id = u.id) >= 3
                                      ORDER BY u.id"""), seed),
            "requester": nth(sql(db, f"""SELECT DISTINCT u.id, u.muid FROM mentorship_session s JOIN user u
                                         ON u.id = s.requested_by WHERE {ACTIVE} ORDER BY u.id"""), seed),
            "ig": nth(sql(db, "SELECT DISTINCT entity_id FROM mentorship_session WHERE session_type = 'ig_session' "
                              "ORDER BY entity_id"), seed)[0],
            "campus": nth(sql(db, "SELECT DISTINCT entity_id FROM mentorship_session WHERE session_type = "
                                  "'campus_session' ORDER BY entity_id"), seed)[0],
            "slot": nth(sql(db, "SELECT id FROM mentor_availability_slot ORDER BY id"), seed)[0],
            "task": nth(sql(db, "SELECT id FROM task_list WHERE is_deleted = 0 ORDER BY id"), seed)[0],
            "nope": fixed(seed, "mx", "nope")}


def mx_read_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "mx:", P, fx, seed)
    own, nope, w = fx["own"], fx["nope"], fx["word"]
    # 3.5 sessions
    for q in ("", "?perPage=1&pageIndex=2", "?status=SCHEDULED", "?status=COMPLETED", f"?search={w}", "?search=zzqx",
              "?sortBy=starts_at", "?sortBy=-starts_at", "?sortBy=-created_at"):
        add(f"sessions{q}", "GET", f"session/list/{q}", "creator")
    add("sessions learner", "GET", "session/list/", "learner")
    add("sessions anon", "GET", "session/list/", None)
    for name, sid, who in (("own", own, "creator"), ("other's", fx["other"], "creator"), ("unknown", nope, "creator"),
                           ("deleted", fx["gone"], "del_creator")):
        add(f"session {name}", "GET", f"session/list/{sid}/", who)
    for who in ("learner", "member", "creator"):
        add(f"available {who}", "GET", "session/available/", who)
    add("available search", "GET", f"session/available/?search={w}", "member")
    add("available page 2", "GET", "session/available/?perPage=5&pageIndex=2", "member")
    add("available anon", "GET", "session/available/", None)
    for q in ("", "?perPage=10&pageIndex=2", "?status=PENDING_APPROVAL", "?status=SCHEDULED", "?status=REQUESTED",
              f"?ig_id={fx['ig']}", f"?ig_id={fx['ig']}&status=COMPLETED", f"?search={w}", "?sortBy=starts_at",
              "?sortBy=-created_at", "?sortBy=status"):
        add(f"admin sessions{q}", "GET", f"session/admin/list/{q}", "admin")
    add("admin sessions learner", "GET", "session/admin/list/", "learner")
    # 3.6 participants
    for q in ("", "?perPage=2&pageIndex=2", "?search=MENTEE", f"?search={w}"):
        add(f"history{q}", "GET", f"session/participant/history/{q}", "member")
    add("history learner", "GET", "session/participant/history/", "learner")
    add("history anon", "GET", "session/participant/history/", None)
    for q in ("", "?search=a", "?perPage=1&pageIndex=2"):
        add(f"participants{q}", "GET", f"session/participant/list/{own}/{q}", "creator")
    add("participants other mentor", "GET", f"session/participant/list/{own}/", "ig_mentor")
    add("participants deleted", "GET", f"session/participant/list/{fx['gone']}/", "del_creator")
    add("participants unknown", "GET", f"session/participant/list/{nope}/", "creator")
    add("participants learner", "GET", f"session/participant/list/{own}/", "learner")
    # 3.7 availability
    for q in ("", "?is_active=true", "?is_active=false", f"?ig_id={fx['ig']}", "?search=a", "?sortBy=weekday",
              "?sortBy=-created_at"):
        add(f"slots{q}", "GET", f"availability/{q}", "ig_mentor")
    add("slots learner", "GET", "availability/", "learner")
    add("slot not own", "GET", f"availability/{fx['slot']}/", "ig_mentor")
    add("slot unknown", "GET", f"availability/{nope}/", "ig_mentor")
    # 3.8 student requests
    for q in ("", "?status=REQUESTED", "?status=REJECTED", "?perPage=1&pageIndex=2"):
        add(f"my requests{q}", "GET", f"session/student/my-requests/{q}", "requester")
    add("my requests learner", "GET", "session/student/my-requests/", "learner")
    for who in ("ig_mentor", "creator"):
        add(f"student requests {who}", "GET", "session/student-requests/", who)
    add("student requests search", "GET", "session/student-requests/?search=a", "ig_mentor")
    add("student requests learner", "GET", "session/student-requests/", "learner")
    # 3.9 task proposals
    for who in ("ig_mentor", "creator", "learner"):
        add(f"ig dropdown {who}", "GET", "tasks/ig-dropdown/", who)
    for q in ("", "?approval_status=pending", "?approval_status=approved"):
        add(f"tasks{q}", "GET", f"tasks/{q}", "ig_mentor")
    add("tasks learner", "GET", "tasks/", "learner")
    add("task seed", "GET", f"tasks/{fx['task']}/", "ig_mentor")
    add("task unknown", "GET", f"tasks/{nope}/", "ig_mentor")
    # 3.10 opportunities
    for q in ("", "?search=intern", "?sortBy=-created_at", "?perPage=5&pageIndex=2"):
        add(f"opportunities{q}", "GET", f"opportunities/{q}", "ig_mentor")
    add("opportunities learner", "GET", "opportunities/", "learner")
    for q in ("", f"?ig_id={fx['ig']}", f"?org_id={fx['campus']}", "?search=intern", "?perPage=5&pageIndex=2"):
        add(f"public opportunities{q}", "GET", f"opportunities/public/{q}", None)
    add("public opportunities learner", "GET", "opportunities/public/", "learner")
    add("opportunity unknown", "GET", f"opportunities/{nope}/", "ig_mentor")
    broken(add, (("PATCH", "availability/", "availability/"), ("DELETE", "availability/", "availability/"),
                 ("POST", f"availability/{fx['slot']}/", "availability/<id>/")), "ig_mentor")
    return reqs


def mx_write_fixtures(db: str, seed: int) -> dict:
    crowd = people(db, "mx", seed, 13)[1:]
    fx = dict(zip(NAMES, crowd))
    joiners = quoted([fx[k][0] for k in ("mentee1", "req", "stranger", "add_t")])
    free = sql(db, f"""SELECT g.id FROM interest_group g WHERE g.status = 'active' AND NOT EXISTS (SELECT 1
                       FROM user_ig_link l WHERE l.ig_id = g.id AND l.user_id IN ({joiners})) ORDER BY g.code""")
    users = [c[0] for c in crowd]
    f = lambda name: fixed(seed, "mx", name)  # noqa: E731
    return {**fx, "users": users, "snap": snapshot(db, users), "ig": nth(free, seed)[0], "ig2": nth(free, seed, 3)[0],
            "type": sql(db, "SELECT id FROM task_type WHERE title = 'General'")[0][0],
            "level": sql(db, "SELECT id FROM level ORDER BY level_order LIMIT 1")[0][0],
            "skills": [r[0] for r in sql(db, f"SELECT id FROM skill ORDER BY id LIMIT 2 OFFSET {seed - 1}")],
            "orgs": {k: f(f"org-mx{k}") for k in ("col", "co")}, "ids": {k: f(k) for k in KEYS},
            "um": {k: f(f"um-{k}") for k in ("ig_m", "ca_m", "off_m")}}


def setup_mx(args, fx: dict, seed: int) -> None:
    t, by, ig, ids = mark(seed), fx["boss"][0], fx["ig"], fx["ids"]
    role(args, seed, "mx", "boss", by, "Admins")
    col = org(args, seed, "mx", "mxcol", "College", by)["id"]  # codes W4B<seed>MX...: codes are unique
    co = org(args, seed, "mx", "mxco", "Company", by)["id"]

    def m(key, tier, user=None, **kw):
        return mentor(args, seed, "mx", key, (user or fx[key])[0], tier, by, **kw)
    m("ig_m", "IG_MENTOR", igs=[ig])
    m("ca_m", "CAMPUS_MENTOR", scope=col)
    m("ca_m_co", "COMPANY_MENTOR", fx["ca_m"], status="PENDING", scope=co, profile=False, grant=True)
    m("co_m", "COMPANY_MENTOR", scope=co)
    m("off_m", "IG_MENTOR", igs=[ig], active=0)
    m("rev_m", "CAMPUS_MENTOR", scope=col)
    rev = m("rev_m_ig", "IG_MENTOR", fx["rev_m"], status="GRANT_REVOKED", profile=False)
    insert(args, "mentor_scope_grant", {"id": ids["g_rev"], "scope_type": "IG_MENTOR", "scope_id": ig, "is_active": 0,
                                        "granted_by": by, "granted_at": WHEN, "revoked_by": by, "revoked_at": WHEN,
                                        "application_id": rev["app"]})
    m("g_m", "MENTOR")
    for key in ("mentee1", "req"):
        insert(args, "user_ig_link", {"id": fixed(seed, "mx", f"luil-{key}"), "user_id": fx[key][0], "ig_id": ig,
                                      "created_by": by, "created_at": WHEN, "assignment_type": "LEARNER",
                                      "is_active": 1})
    member(args, seed, "mx", "mentee2", fx["mentee2"][0], col)
    ig_m, OPEN = fx["ig_m"][0], {"approved_by": None, "approved_at": None}  # noqa: N806
    for key, who, kind, entity, status, start, hours, extra in (
            ("s_sched", ig_m, "IG_SESSION", ig, "SCHEDULED", at(days=3), 1, {}),
            ("s_short", ig_m, "IG_SESSION", ig, "SCHEDULED", at(minutes=-10), 0, {}),
            ("s_done", ig_m, "IG_SESSION", ig, "COMPLETED", at(days=-2), 1, {}),
            ("s_del", ig_m, "IG_SESSION", ig, "SCHEDULED", at(days=4), 1, {}),
            ("s_pa", ig_m, "IG_SESSION", ig, "PENDING_APPROVAL", at(days=5), 1, OPEN),
            ("s_pa2", ig_m, "IG_SESSION", ig, "PENDING_APPROVAL", at(days=6), 1, OPEN),
            ("s_req", fx["req"][0], "IG_SESSION", ig, "REQUESTED", at(days=7), 1,
             {**OPEN, "requested_by": fx["req"][0]}),
            ("s_req2", fx["req"][0], "IG_SESSION", ig, "REQUESTED", at(days=8), 1,
             {**OPEN, "requested_by": fx["req"][0]}),
            ("s_early", ig_m, "IG_SESSION", ig, "SCHEDULED", at(days=2), 1, {}),
            ("s_camp", fx["ca_m"][0], "CAMPUS_SESSION", col, "SCHEDULED", at(days=3), 1, {}),
            ("s_full", ig_m, "IG_SESSION", ig, "SCHEDULED", at(days=9), 1, {"max_participants": 1})):
        end = at(days=-2, hours=1) if key == "s_done" else (at(minutes=-9.5) if key == "s_short" else
                                                           _plus(start, hours))
        insert(args, "mentorship_session", {
            "id": ids[key], "entity_id": entity, "title": f"{t} {key} session", "description": f"{t} parity session",
            "mode": "ONLINE", "starts_at": start, "ends_at": end, "meeting_link": "https://meet.parity.example/w4b",
            "venue": None, "status": status, "created_by": who, "created_at": WHEN, "updated_by": who,
            "updated_at": WHEN, "approved_by": who, "approved_at": WHEN, "requested_by": None, "max_participants": 10,
            "is_deleted": 0, "session_type": kind, "is_recurring": 0, **extra})
    for key, sess, who, kind, attendance, minutes in (
            ("l_sched_m", "s_sched", ig_m, "MENTOR", "INVITED", None),
            ("l_short_m", "s_short", ig_m, "MENTOR", "INVITED", None),
            ("l_done_m", "s_done", ig_m, "MENTOR", "ATTENDED", 60),
            ("l_done_e", "s_done", fx["mentee1"][0], "MENTEE", "ATTENDED", None),
            ("l_early_m", "s_early", ig_m, "MENTOR", "INVITED", None),
            ("l_req_e", "s_req", fx["req"][0], "MENTEE", "INVITED", None),
            ("l_req2_e", "s_req2", fx["req"][0], "MENTEE", "INVITED", None),
            ("l_camp_m", "s_camp", fx["ca_m"][0], "MENTOR", "INVITED", None),
            ("l_full_m", "s_full", ig_m, "MENTOR", "INVITED", None),
            ("l_full_e", "s_full", fx["mentee2"][0], "MENTEE", "INVITED", None)):
        insert(args, "mentorship_session_user_link", {"id": ids[key], "session_id": ids[sess], "user_id": who,
                                                      "participant_role": kind, "attendance_status": attendance,
                                                      "contributed_minutes": minutes, "created_at": WHEN})
    for key, who, slot_ig, day in (("sl1", ig_m, ig, 2), ("sl2", ig_m, None, 4), ("sl_ca", fx["ca_m"][0], None, 1)):
        insert(args, "mentor_availability_slot", {"id": ids[key], "mentor_user_id": who, "ig_id": slot_ig,
                                                  "weekday": day, "start_time": "10:00:00", "end_time": "11:00:00",
                                                  "timezone": "Asia/Kolkata", "is_active": 1, "created_by": who,
                                                  "created_at": WHEN, "updated_by": who, "updated_at": WHEN})
    for key, state, active in (("t_pend", "pending", 0), ("t_appr", "approved", 1)):
        insert(args, "task_list", {"id": ids[key], "hashtag": f"#{slug(seed)}mx-{key[2:]}", "title": f"{t} {key} task",
                                   "description": f"{t} proposal", "karma": 50, "type_id": fx["type"],
                                   "level_id": fx["level"], "ig_id": ig, "active": active, "usage_count": 1,
                                   "approval_status": state, "requested_by": ig_m, "requested_at": WHEN,
                                   "created_by": ig_m, "updated_by": ig_m, "created_at": WHEN, "updated_at": WHEN})
    for key, who, status in (("o_draft", ig_m, "DRAFT"), ("o_pub", ig_m, "PUBLISHED"), ("o_arch", ig_m, "DRAFT"),
                             ("o_rev", fx["rev_m"][0], "DRAFT")):
        insert(args, "ig_opportunity", {"id": ids[key], "ig_id": ig, "type": "INTERNSHIP", "title": f"{t} {key} intern",
                                        "description": f"{t} parity opportunity", "eligibility": "Anyone",
                                        "application_url": "https://apply.parity.example/w4b", "starts_at": at(days=-1),
                                        "ends_at": at(days=30), "status": status, "created_by": who,
                                        "created_at": WHEN, "updated_by": who, "updated_at": WHEN})


def _plus(start: str, hours: float) -> str:
    return (dt.datetime.strptime(start, "%Y-%m-%d %H:%M:%S") + dt.timedelta(hours=hours)).strftime("%Y-%m-%d %H:%M:%S")


def forget_mx(args, fx: dict, seed: int) -> None:
    like, tag, u = f"'{mark(seed)} %'", f"'#{slug(seed)}%'", quoted(fx["users"])
    forget_people(args, fx["users"], fx["snap"], list(fx["orgs"].values()), first=[
        f"""DELETE l FROM mentorship_session_user_link l JOIN mentorship_session s ON s.id = l.session_id
            WHERE s.title LIKE {like}""",
        f"DELETE FROM mentorship_session WHERE title LIKE {like} AND parent_session_id IS NOT NULL",
        f"DELETE FROM mentorship_session WHERE title LIKE {like}",
        f"DELETE FROM mentor_availability_slot WHERE mentor_user_id IN ({u})",
        f"DELETE k FROM task_skill_link k JOIN task_list t ON t.id = k.task_id WHERE t.hashtag LIKE {tag}",
        f"DELETE FROM task_list WHERE hashtag LIKE {tag}",
        f"DELETE FROM ig_opportunity WHERE title LIKE {like} OR created_by IN ({u})"])


MORE = """ UNION ALL SELECT 'sess', s.title, CONCAT_WS('|', s.status, s.session_type, IFNULL(s.entity_id, '-'), s.mode,
                  s.starts_at, s.ends_at, IFNULL(s.meeting_link, '-'), IFNULL(s.venue, '-'), s.created_by,
                  IFNULL(s.approved_by, '-'), IFNULL(s.requested_by, '-'), IFNULL(s.max_participants, '-'),
                  s.is_deleted, IFNULL(s.is_recurring, '-'), IFNULL(s.recurrence_type, '-'),
                  IF(s.parent_session_id IS NULL, '-', 'child'))
           FROM mentorship_session s WHERE s.title LIKE {like}
           UNION ALL SELECT 'sul', s.title, CONCAT_WS('|', l.user_id, l.participant_role, l.attendance_status,
                  IFNULL(l.progress_note, '-'), IFNULL(l.contributed_minutes, '-'),
                  IFNULL(LEFT(l.feedback, 60), '-'), IFNULL(l.rating, '-')) FROM mentorship_session_user_link l
           JOIN mentorship_session s ON s.id = l.session_id WHERE s.title LIKE {like}
           UNION ALL SELECT 'slot', l.mentor_user_id, CONCAT_WS('|', IFNULL(l.ig_id, '-'), l.weekday, l.start_time,
                  l.end_time, l.timezone, l.is_active, IFNULL(l.valid_from, '-'), IFNULL(l.valid_to, '-'))
           FROM mentor_availability_slot l WHERE l.mentor_user_id IN ({{u}})
           UNION ALL SELECT 'task', t.hashtag, CONCAT_WS('|', t.title, IFNULL(t.karma, '-'), IFNULL(t.ig_id, '-'),
                  t.approval_status, t.active, t.is_deleted, IFNULL(t.requested_by, '-'),
                  IFNULL(LEFT(t.description, 60), '-'))
           FROM task_list t WHERE t.hashtag LIKE {tag}
           UNION ALL SELECT 'skill', t.hashtag, k.skill_id FROM task_skill_link k JOIN task_list t ON t.id = k.task_id
           WHERE t.hashtag LIKE {tag}
           UNION ALL SELECT 'opp', o.title, CONCAT_WS('|', o.type, o.status, IFNULL(o.ig_id, '-'),
                  IFNULL(o.org_id, '-'), IFNULL(o.application_url, '-'), IFNULL(o.starts_at, '-'),
                  IFNULL(o.ends_at, '-'), o.created_by, o.updated_by) FROM ig_opportunity o WHERE o.title LIKE {like}"""


def mx_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    seed = meta["seed"]
    return people_rows(db, meta["fx"]["users"], MORE.format(like=f"'{mark(seed)} %'", tag=f"'#{slug(seed)}%'"))
