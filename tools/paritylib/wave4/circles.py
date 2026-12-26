"""Wave 4a, learning circles (`circles`, discovery A): the reads on the seed's circles (read phase) and the setup of
the seed's own circle for the writes in `circles_meet`.

Read phase: a seed circle with an org (`seed_c`), its lead, one accepted member, a user with a pending invite and an
outsider; the catalogue, details (an unknown id is a 500 on Django, W4-LC-2), the public roster, the invite pages
(`GET invite/status/<link_id>/` always 500s on Django, W4-LC-1 #34) and the meeting feeds. The 11 method/path
combinations that always fail on Django are sent here once each (W4-LC-1: Django 500, Rust 405).

`setup_circles` adds, identically in both copies and with fixed ids (titles `W4A<seed> ...`): the four karma tasks
of the module (shared ids, INSERT IGNORE: the seed has none, so Django would award nothing), the circle `main` of
`creator` (its lead) with members, a pending request, a rejected request and five pending invites; three more
circles to edit and delete; and meetings in every state: future, starting in 20 minutes with an RSVP, live with a
known code, ended with joined and reported attendees (twice), and three to edit or delete.
"""

from __future__ import annotations

from ..core import broadcast_deletes, sql
from .common import WHEN, adder, at, both, fixed, learners, mark, shared

L = "/api/v1/dashboard/learningcircle/"
KARMA = {"create": ("#lc-meet-create", 1), "join": ("#lc-meet-join", 1), "attendee": ("#lc-attendee-report", 2),
         "report": ("#lc-meet-report", 5)}
PEOPLE = ("creator", "member", "member2", "member3", "member4", "member5", "requester", "rejected", "i1", "i2", "i3",
          "i4", "i5", "stranger", "stranger2", "stranger3", "newbie")
MEETINGS = ("m_future", "m_soon", "m_live", "m_done", "m_done2", "m_edit", "m_del", "m_del2")


def circle_read_fixtures(db: str, seed: int) -> dict:
    c = sql(db, """SELECT c.id, c.ig_id FROM learning_circle c WHERE c.org_id IS NOT NULL
                   AND (SELECT COUNT(*) FROM user_circle_link l WHERE l.circle_id = c.id AND l.accepted = 1) >= 3
                   AND EXISTS (SELECT 1 FROM user_circle_link l WHERE l.circle_id = c.id AND l.accepted IS NULL)
                   ORDER BY c.id""")
    circle, ig = c[min(seed - 1, len(c) - 1)]
    person = lambda where: sql(db, f"""SELECT u.id, u.muid, l.id FROM user_circle_link l JOIN user u ON u.id = l.user_id
                                      WHERE l.circle_id = %s AND {where} ORDER BY l.id LIMIT 1""", circle)[0]  # noqa: E731
    invite = sql(db, """SELECT u.id, u.muid, l.id FROM user_circle_link l JOIN user u ON u.id = l.user_id
                        WHERE l.is_invited = 1 AND l.accepted IS NULL ORDER BY l.id LIMIT 1 OFFSET %s""" % (seed - 1))[0]
    outsider = learners(db, "lc", seed, 20)[19]
    return {"lead": person("`lead` = 1"), "member": person("`lead` = 0 AND l.accepted = 1"), "invitee": invite,
            "outsider": outsider, "circle": circle, "ig": ig,
            "word": sql(db, "SELECT title FROM learning_circle WHERE id = %s", circle)[0][0].split(":")[-1].split()[0]}


def circle_read_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "lc:", L, fx, seed)
    c, nope = fx["circle"], fixed(seed, "lc", "nope")
    for q in ("", "?pageIndex=2&perPage=10", "?perPage=5", f"?search={fx['word']}", f"?ig={fx['ig']}",
              "?status=joined", "?status=pending", "?status=not_joined", "?search=zzqx"):
        add(f"list{q}", "GET", f"list/{q}", "member")
    add("list anon", "GET", "list/", None)
    add("list invitee pending", "GET", "list/?status=pending", "invitee")
    add("create alias list", "GET", "create/", "member")
    for path in ("info", "edit", "delete"):
        for who in ("member", "outsider"):
            add(f"{path} {who}", "GET", f"{path}/{c}/", who)
    add("info lead", "GET", f"info/{c}/", "lead")
    add("info unknown", "GET", f"info/{nope}/", "member")
    for who in (None, "outsider"):
        add(f"members {who or 'anon'}", "GET", f"members/{c}/", who)
    add("members unknown", "GET", f"members/{nope}/", None)
    for q, who in (("", "member"), ("?search=a", "member"), ("", "lead"), ("", "outsider")):
        add(f"user-circles{q} {who}", "GET", f"user-circles/{q}", who)
    add("invite-status", "GET", "invite/status/", "invitee")
    add("invite-status link", "GET", f"invite/status/{fx['invitee'][2]}/", "invitee")
    add("invite-status link other", "GET", f"invite/status/{fx['invitee'][2]}/", "outsider")
    add("join requests lead", "GET", f"join/{c}/", "lead")
    add("join requests member", "GET", f"join/{c}/", "member")
    for q in ("", "?status=pending", "?status=accepted", "?status=rejected"):
        add(f"invite-sent{q}", "GET", f"invite/sent/{c}/{q}", "lead")
    add("invite-sent member", "GET", f"invite/sent/{c}/", "member")
    for who in (None, "member"):
        add(f"meetings {who or 'anon'}", "GET", f"meeting/list/{c}/", who)
    for q in ("", "?saved=true", "?participated=1", "?saved=true&participated=true", "?category=all"):
        add(f"feed{q}", "GET", f"meeting/list/{q}", "member")
    add("feed anon", "GET", "meeting/list/", None)
    for q in ("", f"?ig_id={fx['ig']}", "?search=a"):
        add(f"public-feed{q}", "GET", f"meeting/list-public/{q}", None)
    add("meeting-info unknown", "GET", f"meeting/info/{nope}/", "member")
    # W4-LC-1: the 11 combinations Django routes but cannot answer.
    for method, path in (("PUT", "create/"), ("DELETE", "create/"), ("PUT", "list/"), ("DELETE", "list/"),
                         ("POST", f"info/{c}/"), ("POST", f"edit/{c}/"), ("POST", f"delete/{c}/"),
                         ("PUT", f"meeting/create/{c}/"), ("DELETE", f"meeting/create/{c}/"),
                         ("POST", f"meeting/edit/{nope}/"), ("POST", f"meeting/delete/{nope}/")):
        add(f"405 {method} {path.replace(c, '<c>').replace(nope, '<m>')}", method, path, "lead", {})
    return reqs


def circle_write_fixtures(db: str, seed: int) -> dict:
    people = dict(zip(PEOPLE, learners(db, "lc", seed, len(PEOPLE))))
    ig = sql(db, "SELECT id FROM interest_group WHERE status = 'active' ORDER BY id LIMIT 1 OFFSET %s" % (seed - 1))[0][0]
    far = sql(db, """SELECT id FROM organization WHERE org_type = 'Company' ORDER BY id LIMIT 1""")[0][0]
    return {**people, "ig": ig, "far": far, "college": people["creator"][2], "code": f"W{seed}LIVE",
            "ids": {k: fixed(seed, "lc", k) for k in ("main", "c_edit", "c_del", "c_del2", "c_del3") + MEETINGS
                    + tuple(f"l_{p}" for p in PEOPLE) + tuple(f"a_{n}" for n in range(12))}}


def setup_circles(args, fx: dict, seed: int) -> None:
    t, ids, me = mark(seed), fx["ids"], fx["creator"][0]
    general = sql(args.dj_db, "SELECT id FROM task_type WHERE title = 'General'")[0][0]
    for key, (tag, karma) in KARMA.items():
        both(args, f"""INSERT IGNORE INTO task_list (id, hashtag, title, karma, type_id, active, created_by, updated_by,
                       created_at, updated_at) VALUES (%s, %s, %s, {karma}, %s, 1, %s, %s, '{WHEN}', '{WHEN}')""",
             shared(f"lc-task-{key}"), tag, f"lc {key}", general, me, me)
    for key in ("main", "c_edit", "c_del", "c_del2", "c_del3"):
        both(args, f"""INSERT INTO learning_circle (id, title, description, ig_id, org_id, created_by, created_at,
                       updated_at) VALUES (%s, %s, 'parity circle', %s, %s, %s, '{at(days=-5)}', '{at(days=-5)}')""",
             ids[key], f"{t} {key} circle", fx["ig"], fx["college"], me)
        both(args, f"""INSERT INTO user_circle_link (id, user_id, circle_id, `lead`, is_invited, accepted, accepted_at,
                       created_at) VALUES (%s, %s, %s, 1, 0, 1, '{at(days=-5)}', '{at(days=-5)}')""",
             fixed(seed, "lc", f"lead-{key}"), me, ids[key])
    links = {"member": (0, "1"), "member2": (0, "1"), "member3": (0, "1"), "member4": (0, "1"), "member5": (0, "1"),
             "requester": (0, None), "rejected": (0, "0"), "i1": (1, None), "i2": (1, None), "i3": (1, None),
             "i4": (1, None), "i5": (1, None)}
    for who, (invited, accepted) in links.items():
        both(args, f"""INSERT INTO user_circle_link (id, user_id, circle_id, `lead`, is_invited, accepted, accepted_at,
                       invited_by, created_at) VALUES (%s, %s, %s, 0, {invited}, {accepted or 'NULL'},
                       {f"'{at(days=-4)}'" if accepted == '1' else 'NULL'}, {'%s' if invited else 'NULL'}, '{at(days=-4)}')""",
             *[v for v in (ids[f"l_{who}"], fx[who][0], ids["main"], me if invited else None) if v is not None])
    meetings = {"m_future": (at(days=3), 2, 1, 0, None), "m_soon": (at(minutes=20), 1, 1, 0, None),
                "m_live": (at(minutes=-30), 2, 1, 0, None), "m_done": (at(days=-2), 1, 1, 0, None),
                "m_done2": (at(days=-2, hours=-3), 1, 1, 0, None), "m_edit": (at(days=4), 1, 1, 1, "weekly"),
                "m_del": (at(days=5), 1, 0, 0, None), "m_del2": (at(days=6), 1, 0, 0, None)}
    for n, (key, (when, hours, report, recurring, rtype)) in enumerate(meetings.items()):
        code = fx["code"] if key == "m_live" else f"W{seed}M{n:03d}"[:6]
        both(args, f"""INSERT INTO circle_meeting_log (id, circle_id, meet_code, title, description, mode,
                       is_report_needed, report_description, coord_x, coord_y, meet_place, meet_link, meet_time, duration,
                       created_by, created_at, updated_at, is_recurring, recurrence_type, recurrence)
                       VALUES (%s, %s, %s, %s, 'parity meeting', 'online', {report}, {"'what you learnt'" if report else 'NULL'},
                       0, 0, 'Google Meet', 'https://meet.google.com/w4a-parity', '{when}', {hours}, %s, '{at(days=-5)}',
                       '{at(days=-5)}', {recurring}, {f"'{rtype}'" if rtype else 'NULL'}, {3 if recurring else 'NULL'})""",
             ids[key], ids["main"], code, f"{t} {key}", me)
    attendees = [("m_soon", "member", 0, 0, None), ("m_done", "creator", 1, 0, None), ("m_done", "member", 1, 0, None),
                 ("m_done", "member2", 1, 1, "learnt rust"), ("m_done", "member5", 1, 1, "learnt sql"),
                 ("m_done2", "member2", 1, 1, "again"), ("m_done2", "member5", 1, 1, "again"),
                 ("m_live", "creator", 1, 0, None)]
    for n, (meet, who, joined, reported, text) in enumerate(attendees):
        both(args, f"""INSERT INTO circle_meet_attendees (id, user_id, meet_id, is_joined, joined_at, is_report_submitted,
                       report_text, created_at, updated_at) VALUES (%s, %s, %s, {joined},
                       {f"'{at(days=-2)}'" if joined else 'NULL'}, {reported}, {'%s' if text else 'NULL'}, '{at(days=-3)}',
                       '{at(days=-3)}')""", *[v for v in (ids[f"a_{n}"], fx[who][0], ids[meet], text) if v is not None])


def forget_circles(args, fx: dict, seed: int) -> None:
    """The seed's circles, links, meetings, attendees, notifications and LC karma logs, gone from both copies."""
    circles = f"SELECT id FROM learning_circle WHERE title LIKE '{mark(seed)} %'"
    meets = f"SELECT id FROM circle_meeting_log WHERE circle_id IN ({circles})"
    users = ", ".join(f"'{fx[p][0]}'" for p in PEOPLE)
    for db in (args.dj_db, args.rs_db):
        sql(db, f"DELETE FROM notification WHERE entity_id IN ({circles}) OR entity_id IN ({meets})")
        sql(db, f"DELETE FROM circle_meet_attendees WHERE meet_id IN ({meets})")
        sql(db, f"DELETE FROM circle_meeting_log WHERE circle_id IN ({circles})")
        sql(db, f"DELETE FROM user_circle_link WHERE circle_id IN ({circles})")
        for statement in broadcast_deletes(f"created_by IN ({users})"):
            sql(db, statement)
        sql(db, f"""DELETE FROM karma_activity_log WHERE user_id IN ({users}) AND task_id IN
                    (SELECT id FROM task_list WHERE hashtag IN ({', '.join(f"'{h}'" for h, _ in KARMA.values())}))""")
        sql(db, f"DELETE FROM learning_circle WHERE title LIKE '{mark(seed)} %'")
