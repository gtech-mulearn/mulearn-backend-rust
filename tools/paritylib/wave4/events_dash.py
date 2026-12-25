"""Wave 4a, the dashboard events module (`events`, discovery B #1-#19, #21, #26-#28, #31, #36, #38, #41, #42): the
reads, on the seed's own events, in the read phase.

Readers: `learner` (a verified College link, the visibility rule V applies), `stranger` (another college), the
seed's one Admin, a Campus Lead with one verified College link (`cl`), an active IG mentor (`mentor`), an IG lead
(`iglead`), and `creator`, who created `mine` (an event with co-owner and collaborator rows). The cases the
numbered bugs change are sent on purpose: a bad list date (W4-EVT-1), a campus or IG event of another group, a
rejected event read by a stranger (W4-EVT-16), joining links (W4-EVT-17), the calendar's 93/94-day edge (W4-EVT-12),
Admins' drafts in `manage/` (W4-EVT-5), the empty cluster's `totalPages` and the soft-deleted tasks of `tasks/`.
"""

from __future__ import annotations

import datetime as dt

from ..core import sql
from .common import ACTIVE, admin, adder, learners

E = "/api/v1/dashboard/events/"
LIVE = "e.deleted_at IS NULL"


def one(db: str, query: str, seed: int, *params: str) -> list[str] | None:
    """The seed's row of a query (the seed-th, or the last one when there are fewer)."""
    rows = sql(db, query, *params)
    return rows[min(seed - 1, len(rows) - 1)] if rows else None


def role_holder(db: str, title_sql: str, seed: int, extra: str = "") -> list[str]:
    return one(db, f"""SELECT u.id, u.muid FROM user u JOIN user_role_link rl ON rl.user_id = u.id AND rl.verified = 1
                       JOIN role r ON r.id = rl.role_id WHERE {title_sql} AND {ACTIVE} {extra}
                       GROUP BY u.id, u.muid ORDER BY u.id DESC""", seed)


def one_college_cl(db: str, seed: int) -> list[str]:
    """A Campus Lead whose one College link is verified: [id, muid, college]."""
    return one(db, f"""SELECT u.id, u.muid, MIN(l.org_id) FROM user u
                       JOIN user_role_link rl ON rl.user_id = u.id AND rl.verified = 1
                       JOIN role r ON r.id = rl.role_id AND r.title = 'Campus Lead'
                       JOIN user_organization_link l ON l.user_id = u.id
                       JOIN organization o ON o.id = l.org_id AND o.org_type = 'College'
                       WHERE {ACTIVE} GROUP BY u.id, u.muid HAVING COUNT(*) = 1 AND MIN(l.verified) = 1
                       ORDER BY u.id DESC""", seed)


def ig_mentor(db: str, seed: int, active: int) -> list[str]:
    """An IG mentor with an approved application, an active grant and a MENTOR IG link: [id, muid, ig]."""
    return one(db, f"""SELECT u.id, u.muid, MIN(l.ig_id) FROM user u
                       JOIN mentor_application a ON a.user_id = u.id AND a.status = 'APPROVED'
                       JOIN mentor_scope_grant g ON g.application_id = a.id AND g.is_active = 1 AND g.scope_type = 'IG_MENTOR'
                       JOIN user_role_link rl ON rl.user_id = u.id AND rl.verified = 1
                       JOIN role r ON r.id = rl.role_id AND r.title = 'Mentor'
                       JOIN user_ig_link l ON l.user_id = u.id AND l.assignment_type = 'MENTOR' AND l.is_active = 1
                       JOIN user_mentor um ON um.user_id = u.id AND um.is_active = {active}
                       WHERE {ACTIVE} GROUP BY u.id, u.muid ORDER BY u.id""", seed)


def event_dash_fixtures(db: str, seed: int) -> dict:
    learner, stranger = learners(db, "ev", seed, 2)
    ev = lambda where, *p: (one(db, f"SELECT e.id FROM events e WHERE {where} ORDER BY e.id", seed, *p) or [None])[0]  # noqa: E731
    mine = one(db, f"""SELECT e.id, u.id, u.muid FROM events e JOIN user u ON u.id = e.created_by WHERE {LIVE}
                       AND EXISTS (SELECT 1 FROM events_connection c WHERE c.event_id = e.id AND c.entity_type = 'co_owner')
                       AND EXISTS (SELECT 1 FROM events_connection c WHERE c.event_id = e.id AND c.entity_type LIKE 'collab_%')
                       ORDER BY e.id""", seed)
    task = one(db, f"""SELECT e.id, t.id, u.id, u.muid FROM task_list t JOIN events e ON e.id = t.event_id
                       JOIN user u ON u.id = e.created_by WHERE {LIVE} ORDER BY t.id""", seed)
    ig = one(db, f"""SELECT e.scope_ig_id FROM events e WHERE e.scope_ig_id IS NOT NULL AND {LIVE}
                     AND e.status IN ('published', 'ongoing') GROUP BY 1 ORDER BY COUNT(*) DESC, 1""", seed)[0]
    campus = one(db, f"""SELECT e.scope_org_id FROM events e WHERE e.scope = 'campus' AND {LIVE}
                         AND e.status IN ('published', 'ongoing') GROUP BY 1 ORDER BY COUNT(*) DESC, 1""", seed)[0]
    ci = one(db, f"""SELECT e.organiser_ci_id FROM events e WHERE e.organiser_ci_id IS NOT NULL AND {LIVE}
                     GROUP BY 1 ORDER BY COUNT(*) DESC, 1""", seed)
    company = one(db, f"""SELECT e.organiser_org_id FROM events e WHERE e.organiser_type = 'company' AND {LIVE}
                          GROUP BY 1 ORDER BY COUNT(*) DESC, 1""", seed)[0]
    word = sql(db, f"SELECT e.title FROM events e WHERE {LIVE} AND e.status = 'published' ORDER BY e.id LIMIT 1 "
                   f"OFFSET {seed - 1}")[0][0].split()[0]
    ig_title = sql(db, "SELECT name FROM interest_group WHERE id = %s", ig)[0][0]
    college_word = sql(db, "SELECT title FROM organization WHERE id = %s", learner[2])[0][0].split()[0]
    return {
        "learner": learner, "stranger": stranger, "admin": admin(db), "cl": one_college_cl(db, seed),
        "mentor": ig_mentor(db, seed, 1), "iglead": role_holder(db, "r.title LIKE '% IGLead'", seed),
        "creator": [mine[1], mine[2]], "task_owner": [task[2], task[3]],
        "ids": {
            "mine": mine[0], "task_event": task[0], "task": task[1],
            "pub": ev(f"{LIVE} AND e.status = 'published' AND e.scope = 'global' AND e.registration_url IS NOT NULL"),
            "campus_other": ev(f"""{LIVE} AND e.status = 'published' AND e.scope = 'campus' AND e.scope_org_id <> %s""",
                               learner[2]),
            "ig_other": ev(f"""{LIVE} AND e.status = 'published' AND e.scope = 'ig' AND NOT EXISTS (SELECT 1 FROM
                              user_ig_link l WHERE l.user_id = %s AND l.ig_id = e.scope_ig_id)""", learner[0]),
            "draft": ev(f"{LIVE} AND e.status = 'draft'"), "rejected": ev(f"{LIVE} AND e.status = 'rejected'"),
            "pending": ev(f"{LIVE} AND e.status = 'pending_approval'"), "cancelled": ev("e.status = 'cancelled'"),
            "karma_gate": ev(f"{LIVE} AND e.status = 'published' AND e.scope = 'global' AND e.min_karma > 1000000"),
            "ig": ig, "campus": campus, "ci": ci[0] if ci else "none", "company": company,
        },
        "word": word, "ig_word": ig_title.split()[0], "college_word": college_word,
    }


def span(days: int) -> str:
    """A calendar query of `days` inclusive days from 2026-12-01."""
    start = dt.date(2026, 12, 1)
    return f"start_date={start}&end_date={start + dt.timedelta(days=days - 1)}"


def event_dash_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "ev:", E, fx, seed)
    i = fx["ids"]

    for who in (None, "learner"):
        add(f"categories {who or 'anon'}", "GET", "meta/categories/", who)
        add(f"type-scope {who or 'anon'}", "GET", "meta/event-type-scope/", who)
    for who in ("learner", "admin", "cl", "mentor", "iglead", None):
        add(f"organizer-options {who or 'anon'}", "GET", "meta/organizer-options/", who)
    for q in ("", "?search=a", f"?type=ig&search={fx['ig_word']}", f"?type=campus&search={fx['college_word']}",
              "?type=company", f"?type=campus_ig&campus_id={i['campus']}", "?type=bogus"):
        add(f"collab-targets{q}", "GET", f"meta/collaboration-targets/{q}", "learner")
    for q, who in (("", None), ("", "learner"), (f"?search={fx['word']}", "learner"), ("?search=zzqx", None)):
        add(f"linkable{q} {who or 'anon'}", "GET", f"meta/linkable-events/{q}", who)

    for q in ("", "?pageIndex=2&perPage=10", f"?search={fx['word']}", "?search=mulearn", "?sortBy=start_datetime",
              "?sortBy=-start_datetime", "?sortBy=interest_count&perPage=5", "?sortBy=created_at&perPage=5",
              "?event_type=workshop", f"?ig_id={i['ig']}", f"?campus_id={i['campus']}", "?cluster=coder",
              "?tags=ai", "?start_date=2026-12-01&end_date=2027-03-31", "?start_date=2026-13-45",
              "?end_date=not-a-date", "?is_featured=true", "?is_featured=false&perPage=5", "?eligible_only=true"):
        add(f"list{q}", "GET", q, "learner")
    for who in ("stranger", "admin", "cl", None):
        add(f"list {who or 'anon'}", "GET", "", who)
    for q in ("", f"?search={fx['word']}", "?pageIndex=2&perPage=3", "?start_date=bad"):
        add(f"featured{q}", "GET", f"featured/{q}", "learner")
    add("featured admin", "GET", "featured/", "admin")
    add("is-featured", "GET", "is-featured/", "learner")

    for key, who in (("pub", "learner"), ("pub", None), ("campus_other", "learner"), ("ig_other", "learner"),
                     ("draft", "stranger"), ("draft", "admin"), ("rejected", "stranger"), ("rejected", "admin"),
                     ("pending", "stranger"), ("pending", "admin"), ("cancelled", "learner"),
                     ("karma_gate", "learner"), ("mine", "creator"), ("mine", "stranger")):
        if i[key]:
            add(f"detail {key} {who or 'anon'}", "GET", f"{i[key]}/", who)
    add("detail unknown", "GET", "00000000-0000-4000-8000-00000000dead/", "learner")

    for days in (93, 94, 95):
        add(f"calendar {days}d", "GET", f"calendar/?{span(days)}", None)
    add("calendar viewer", "GET", f"calendar/?{span(31)}", "learner")
    add("calendar missing", "GET", "calendar/?start_date=2026-12-01", None)
    add("calendar bad", "GET", "calendar/?start_date=2026-12-01&end_date=31-12-2026", None)
    add("calendar reversed", "GET", "calendar/?start_date=2026-12-10&end_date=2026-12-01", None)
    for q in ("", "?search=a", "?pageIndex=2&perPage=5"):
        add(f"tasks{q}", "GET", f"tasks/{q}", "learner")

    for path in (f"ig/{i['ig']}/", f"ig/{i['ig']}/?pageIndex=2&perPage=2", "ig/cluster/coder/", "ig/cluster/maker/",
                 "ig/cluster/zzqx/", f"campus/{i['campus']}/", f"campus/{i['campus']}/?cluster=coder",
                 f"campus-ig/{i['ci']}/", f"company/{i['company']}/", "ig/not-an-ig/", "campus/not-a-campus/"):
        add(f"scoped {path}", "GET", path, "learner")
    add("scoped ig anon", "GET", f"ig/{i['ig']}/", None)

    for q, who in (("", "admin"), ("?status=draft", "admin"), ("?sortBy=-created_at&perPage=5", "admin"),
                   ("", "creator"), ("?status=published", "creator"), ("", "learner"), ("", "cl"), ("", "mentor"),
                   ("?status=pending_campus_approval", "cl"), ("", None)):
        add(f"manage{q} {who or 'anon'}", "GET", f"manage/{q}", who)
    for who in ("creator", "admin", "stranger"):
        add(f"manage-detail {who}", "GET", f"manage/{i['mine']}/", who)
        add(f"analytics {who}", "GET", f"manage/{i['mine']}/analytics/", who)
        add(f"co-owners {who}", "GET", f"manage/{i['mine']}/co-owners/", who)
        add(f"collaborators {who}", "GET", f"manage/{i['mine']}/collaborators/", who)
    for who in ("admin", "cl", "iglead", "learner"):
        add(f"my-invites {who}", "GET", "my-invites/", who)
    t = f"manage/{i['task_event']}/tasks/"
    for who in ("task_owner", "stranger"):
        add(f"event-tasks {who}", "GET", t, who)
        add(f"event-task {who}", "GET", f"{t}{i['task']}/", who)
        add(f"event-tasks-meta {who}", "GET", f"{t}meta/", who)
    add("event-task unknown", "GET", f"{t}00000000-0000-4000-8000-00000000dead/", "task_owner")

    for q in ("", "?status=pending_approval", "?organiser_type=campus", "?is_featured=true", "?scope=campus",
              "?status=cancelled&perPage=5", f"?created_by={fx['creator'][0]}", "?pageIndex=2&perPage=10"):
        add(f"admin{q}", "GET", f"admin/{q}", "admin")
    add("admin learner", "GET", "admin/", "learner")
    return reqs
