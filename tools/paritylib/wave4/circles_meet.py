"""Wave 4a, learning circle writes (`circles`, discovery A #3-#13, #22-#61), in the write phase, on the seed's own
circles and meetings from `circles.setup_circles`.

The cases the numbered bugs change are sent on purpose: a circle placed in a company the creator has no link to
(W4-LC-15) and an over-long description (W4-LC-3); `next_meetup` and meeting info read by a non-member (W4-LC-17,
-18); a lower-case meeting code (W4-LC-13); join, leave and join again for karma (W4-LC-16); the RSVP-only leave
inside the 30-minute window (W4-LC-12); a partial meeting edit (W4-LC-4); an unbounded duration and an over-long
link (W4-LC-20, -3); a lead invite and an invite over a pending request (W4-LC-19, -5); a lead accepting an invite on
the invitee's behalf and `members/add/` (W4-LC-19); a rejected user asking again (W4-LC-6); a report with a list or
with string booleans as attendees (W4-LC-3).

Checked rows (`lc`): the seed's circles, links, meetings and attendees, the module's karma logs and wallets of the
seed's people, and the notifications and broadcasts tied to them.
"""

from __future__ import annotations

from ..core import sql
from .circles import KARMA, L, PEOPLE, forget_circles
from .common import NEW, adder, iso, mark


def meeting(t: str, title: str, **over) -> dict:
    body = {"title": f"{t} {title}", "description": "parity meeting", "mode": "online", "platform": "Google Meet",
            "meet_link": "https://meet.google.com/abc-defg-hij", "meet_time": iso(days=7), "duration": 2,
            "is_recurring": False, "is_report_needed": True, "report_description": "what you learnt"}
    return {**body, **over}


def circle_write_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "lc:", L, fx, seed, check=("lc",))
    t, i = mark(seed), fx["ids"]
    main = i["main"]
    new = {"ig": fx["ig"], "org": fx["college"], "title": f"{t} new circle", "description": "made by parity"}
    add("w create", "POST", "create/", "creator", new, mask=NEW)
    add("w create alias list", "POST", "list/", "creator", {**new, "title": f"{t} alias circle"}, mask=NEW)
    add("w create foreign org", "POST", "create/", "creator", {**new, "title": f"{t} foreign circle", "org": fx["far"]},
        mask=NEW)
    add("w create long title", "POST", "create/", "creator", {**new, "title": f"{t} " + "t" * 120})
    add("w create long description", "POST", "create/", "creator", {**new, "title": f"{t} long", "description": "d" * 1200})
    add("w create missing", "POST", "create/", "creator", {"title": f"{t} missing"})
    for path in ("edit", "info", "delete"):
        add(f"w put {path}", "PUT", f"{path}/{i['c_edit']}/", "creator", {"title": f"{t} c_edit via {path}"})
    add("w put foreign org", "PUT", f"edit/{i['c_edit']}/", "creator", {"org": fx["far"]})
    add("w put member", "PUT", f"edit/{i['c_edit']}/", "member", {"title": f"{t} hijack"})
    add("w delete member", "DELETE", f"delete/{i['c_del']}/", "member")
    for path, key in (("delete", "c_del"), ("info", "c_del2"), ("edit", "c_del3")):
        add(f"w delete via {path}", "DELETE", f"{path}/{i[key]}/", "creator")

    for who in ("stranger", "member", "creator"):
        add(f"w info {who}", "GET", f"info/{main}/", who)
        add(f"w meeting-info {who}", "GET", f"meeting/info/{i['m_future']}/", who)
    for who in (None, "member"):
        add(f"w meetings {who or 'anon'}", "GET", f"meeting/list/{main}/", who)
    add("w public-feed", "GET", f"meeting/list-public/?search={t}", None)

    mc = f"meeting/create/{main}/"
    add("w meet create", "POST", mc, "creator", meeting(t, "new online"), mask=NEW)
    add("w meet create offline", "POST", mc, "creator",
        meeting(t, "new offline", mode="offline", platform=None, meet_link=None, meet_place="Library", coord_x=9.9,
                coord_y=76.3), mask=NEW)
    add("w meet create huge duration", "POST", mc, "creator", meeting(t, "forever", duration=2_000_000_000), mask=NEW)
    add("w meet create long link", "POST", mc, "creator",
        meeting(t, "long link", meet_link="https://meet.google.com/" + "a" * 130), mask=NEW)
    add("w meet create past", "POST", mc, "creator", meeting(t, "past", meet_time=iso(days=-1)))
    add("w meet create bad recurrence", "POST", mc, "creator",
        meeting(t, "recurring", is_recurring=True, recurrence_type="weekly", recurrence=9))
    add("w meet create stranger", "POST", mc, "stranger", meeting(t, "stranger"))
    e = i["m_edit"]
    add("w meet edit full", "PUT", f"meeting/edit/{e}/", "creator",
        meeting(t, "m_edit renamed", is_recurring=True, recurrence_type="weekly", recurrence=3))
    add("w meet edit partial", "PUT", f"meeting/edit/{e}/", "creator", {"title": f"{t} m_edit partial"})
    add("w meet edit alias", "PUT", f"meeting/delete/{e}/", "creator", meeting(t, "m_edit alias", duration=3))
    add("w meet edit member", "PUT", f"meeting/edit/{e}/", "member", meeting(t, "hijack"))
    add("w meet delete", "DELETE", f"meeting/delete/{i['m_del']}/", "creator")
    add("w meet delete alias", "DELETE", f"meeting/edit/{i['m_del2']}/", "creator")
    add("w meet delete member", "DELETE", f"meeting/delete/{i['m_future']}/", "member")

    f, s, live = i["m_future"], i["m_soon"], i["m_live"]
    for name, method, path, who in (("rsvp", "POST", f"meeting/rsvp/{f}/", "member"),
                                    ("rsvp again", "POST", f"meeting/rsvp/{f}/", "member"),
                                    ("rsvp stranger", "POST", f"meeting/rsvp/{f}/", "stranger"),
                                    ("feed saved", "GET", "meeting/list/?saved=true", "member"),
                                    ("unrsvp", "DELETE", f"meeting/rsvp/{f}/", "member"),
                                    ("unrsvp soon", "DELETE", f"meeting/rsvp/{s}/", "member"),
                                    ("leave soon", "DELETE", f"meeting/leave/{s}/", "member")):
        add(f"w {name}", method, path, who)
    for name, who, code in (("join wrong code", "member", "ZZZZZZ"), ("join lower code", "member", fx["code"].lower()),
                            ("join", "member", fx["code"]), ("join stranger", "stranger", fx["code"])):
        add(f"w {name}", "POST", f"meeting/join/{live}/", who, {"meet_code": code})
    add("w feed participated", "GET", "meeting/list/?participated=true", "member")
    add("w leave live", "DELETE", f"meeting/leave/{live}/", "member")
    add("w join again alias", "POST", f"meeting/leave/{live}/", "member", {"meet_code": fx["code"]})
    add("w leave live alias", "DELETE", f"meeting/join/{live}/", "member")

    d, d2 = i["m_done"], i["m_done2"]
    ar = f"meeting/attendee-report/{d}/"
    for name, method, who, data in (("get", "GET", "member2", None), ("get unreported", "GET", "member", None),
                                    ("post long link", "POST", "member", {"report": "ok", "report_link": "https://x.io/"
                                                                          + "l" * 300}),
                                    ("post", "POST", "member", {"report": "I learnt a lot", "report_link": "https://x.io/r"}),
                                    ("post again", "POST", "member", {"report": "twice"}),
                                    ("post empty", "POST", "creator", {}),
                                    ("delete", "DELETE", "member5", None), ("post stranger", "POST", "stranger", {"report": "x"})):
        add(f"w attendee-report {name}", method, ar, who, data)
    rp = f"meeting/report/{d}/"
    approve = {fx["member2"][0]: True, fx["member"][0]: True}
    for name, method, who, data in (("get", "GET", "creator", None), ("get member", "GET", "member", None),
                                    ("post list", "POST", "creator", {"report": "list", "attendees": list(approve)}),
                                    ("post one", "POST", "creator", {"report": "one", "attendees": {fx["member"][0]: True}}),
                                    ("post member", "POST", "member", {"report": "x", "attendees": approve}),
                                    ("post", "POST", "creator", {"report": "we met", "attendees": approve}),
                                    ("post again", "POST", "creator", {"report": "again", "attendees": approve})):
        add(f"w report {name}", method, rp, who, data)
    add("w report strings", "POST", f"meeting/report/{d2}/", "creator",
        {"report": "strings", "attendees": {fx["member2"][0]: "false", fx["member5"][0]: "false"}})
    add("w report export", "GET", f"meeting/report/export/{d}/", "creator")
    add("w report export member", "GET", f"meeting/report/export/{d}/", "member")
    add("w attendee-report delete after report", "DELETE", ar, "member2")
    add("w report delete", "DELETE", rp, "creator")
    add("w report delete again", "DELETE", rp, "creator")
    add("w attendee-report delete member2", "DELETE", ar, "member2")

    lk = lambda who: i[f"l_{who}"]  # noqa: E731
    for name, method, path, who, data in (
            ("join requests", "GET", f"join/{main}/", "creator", None),
            ("accept request", "PATCH", f"join/{main}/", "creator", {"link_id": lk("requester"), "action": "accept"}),
            ("accept invite for invitee", "PATCH", f"join/{main}/", "creator", {"link_id": lk("i2"), "action": "accept"}),
            ("revoke invite", "PATCH", f"join/{main}/", "creator", {"link_id": lk("i3"), "action": "reject"}),
            ("patch member", "PATCH", f"join/{main}/", "member", {"link_id": lk("requester"), "action": "reject"}),
            ("ask", "POST", f"join/{main}/", "stranger2", None), ("ask rejected", "POST", f"join/{main}/", "rejected", None),
            ("ask member", "POST", f"join/{main}/", "member", None), ("ask invited", "POST", f"join/{main}/", "i1", None),
            ("invite lead", "POST", f"invite/{main}/", "creator", {"muid": fx["newbie"][1], "lead": True}),
            ("invite again", "POST", f"invite/{main}/", "creator", {"muid": fx["newbie"][1]}),
            ("invite requester", "POST", f"invite/{main}/", "creator", {"muid": fx["stranger2"][1]}),
            ("invite unknown", "POST", f"invite/{main}/", "creator", {"muid": "nobody-w4a@mulearn"}),
            ("invite member", "POST", f"invite/{main}/", "member", {"muid": fx["stranger3"][1]}),
            ("invites sent", "GET", f"invite/sent/{main}/?status=pending", "creator", None),
            ("invites sent rejected", "GET", f"invite/sent/{main}/?status=rejected", "creator", None),
            ("my invites", "GET", "invite/status/", "i4", None),
            ("my invite by link", "GET", f"invite/status/{lk('i4')}/", "i4", None),
            ("accept by link", "POST", f"invite/status/{lk('i4')}/", "i4", {"action": "accept"}),
            ("accept by link again", "POST", f"invite/status/{lk('i4')}/", "i4", {"action": "accept"}),
            ("reject by body", "POST", "invite/status/", "i5", {"link_id": lk("i5"), "action": "reject"}),
            ("answer other's invite", "POST", "invite/status/", "stranger", {"link_id": lk("i1"), "action": "accept"}),
            ("add member", "POST", f"members/add/{main}/", "creator", {"muid": fx["stranger3"][1]}),
            ("add member by member", "POST", f"members/add/{main}/", "member", {"muid": fx["stranger"][1]}),
            ("remove member", "DELETE", f"members/remove/{main}/", "creator", {"muid": fx["member3"][1]}),
            ("remove creator", "DELETE", f"members/remove/{main}/", "creator", {"muid": fx["creator"][1]}),
            ("remove by member", "DELETE", f"members/remove/{main}/", "member", {"muid": fx["member4"][1]}),
            ("leave", "DELETE", f"leave/{main}/", "member4", None), ("leave creator", "DELETE", f"leave/{main}/", "creator", None),
            ("leave stranger", "DELETE", f"leave/{main}/", "stranger", None),
            ("user-circles", "GET", "user-circles/", "member", None), ("roster", "GET", f"members/{main}/", None, None),
            ("transfer lead", "POST", f"transfer-lead/{main}/", "creator", {"muid": fx["member"][1]}),
            ("transfer lead stranger", "POST", f"transfer-lead/{main}/", "creator", {"muid": fx["stranger"][1]}),
            ("transfer lead by member4", "POST", f"transfer-lead/{main}/", "member4", {"muid": fx["member2"][1]}),
            ("info after", "GET", f"info/{main}/", "member", None)):
        add(f"w {name}", method, path, who, data, mask=NEW)
    reqs[-1]["after"] = lambda args: forget_circles(args, fx, seed)
    return reqs


ROWS = """SELECT 'lc', c.title, CONCAT_WS('|', c.description, IFNULL(c.org_id, '-'), c.ig_id, c.created_by)
          FROM learning_circle c WHERE c.title LIKE %s
          UNION ALL SELECT 'ucl', c.title, CONCAT_WS('|', l.user_id, IFNULL(l.`lead`, '-'), IFNULL(l.is_invited, '-'),
                 IFNULL(l.accepted, '-'), IFNULL(l.invited_by, '-'), l.is_active, l.assignment_type)
          FROM user_circle_link l JOIN learning_circle c ON c.id = l.circle_id WHERE c.title LIKE %s
          UNION ALL SELECT 'cml', m.title, CONCAT_WS('|', c.title, m.mode, m.meet_place, IFNULL(m.meet_link, '-'),
                 m.duration, m.is_recurring, IFNULL(m.recurrence_type, '-'), IFNULL(m.recurrence, '-'),
                 m.is_report_needed, IFNULL(m.report_description, '-'), m.is_report_submitted, IFNULL(m.report_text, '-'),
                 DATE_FORMAT(m.meet_time, '%Y-%m-%d'))
          FROM circle_meeting_log m JOIN learning_circle c ON c.id = m.circle_id WHERE c.title LIKE %s
          UNION ALL SELECT 'cma', m.title, CONCAT_WS('|', a.user_id, a.is_joined, a.is_report_submitted, a.is_lc_approved,
                 IFNULL(a.report_text, '-'), IFNULL(a.report_link, '-'))
          FROM circle_meet_attendees a JOIN circle_meeting_log m ON m.id = a.meet_id
          JOIN learning_circle c ON c.id = m.circle_id WHERE c.title LIKE %s
          UNION ALL SELECT 'kal', t.hashtag, CONCAT_WS('|', k.user_id, k.karma) FROM karma_activity_log k
          JOIN task_list t ON t.id = k.task_id WHERE t.hashtag IN ({tags}) AND k.user_id IN ({users})
          UNION ALL SELECT 'wallet', w.user_id, w.karma FROM wallet w WHERE w.user_id IN ({users})
          UNION ALL SELECT 'nt', IFNULL(n.entity_type, '-'), CONCAT_WS('|', n.user_id, n.type) FROM notification n
          WHERE n.entity_id IN (SELECT id FROM learning_circle WHERE title LIKE %s
                                UNION SELECT m.id FROM circle_meeting_log m JOIN learning_circle c ON c.id = m.circle_id
                                WHERE c.title LIKE %s)
          UNION ALL SELECT 'bn', b.title, CONCAT_WS('|', b.target_type, IFNULL(b.target_id, '-'), b.description)
          FROM broadcast_notification b WHERE b.created_by IN ({users})
          ORDER BY 1, 2, 3"""


def circle_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    fx, like = meta["fx"], f"{mark(meta['seed'])} %"
    users = ", ".join(f"'{fx[p][0]}'" for p in PEOPLE)
    tags = ", ".join(f"'{h}'" for h, _ in KARMA.values())
    return sql(db, ROWS.format(tags=tags, users=users), like, like, like, like, like, like)
