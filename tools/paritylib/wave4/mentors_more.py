"""Wave 4b, mentors part 2 (`mx:`), the write requests, on the rows `mentors_sessions.setup_mx` makes (sessions,
links, slots, task proposals, opportunities) and on what the requests create (titles `W4B<seed> ...`, hashtags
`#w4b<seed>-mx-...`). Every write checks `mx`: the write users' mentor rows, audit rows and notices, and every
marked session, participant link, slot, task (and its skills) and opportunity.

Numbered cases sent: W4-MEN-9 (a session in the scope of a PENDING application's active grant), -11 (the creator
after a revoke), -13 (completing a session under one minute, and one that has not started), -14 (deleting a
COMPLETED session, then history and analytics), -15 (adding a participant with no link), -17 (feedback by the
mentor), -18 (a slot PATCH to another group), -23 (non-http application URLs, ends before starts), -24 (a huge
karma), -30 (a past start, no seats, an unknown entity for the global tier). The last request removes what the seed
made and restores the users' settings (`mentors_sessions.forget_mx`).
"""

from __future__ import annotations

from .b_common import adder, at, iso, mark, slug
from .mentors_apps import MASK, P
from .mentors_sessions import forget_mx


def mx_write_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "mx:", P, fx, seed, check=("mx",))
    t, ig, ig2, o, i, h = mark(seed), fx["ig"], fx["ig2"], fx["orgs"], fx["ids"], f"#{slug(seed)}mx-"
    nope = i["nope"]

    def sess(title, **kw):
        return {"session_type": "IG_SESSION", "entity_id": ig, "title": f"{t} {title}", "description": f"{t} parity",
                "mode": "ONLINE", "starts_at": iso(days=10), "ends_at": iso(days=10, hours=1),
                "meeting_link": "https://meet.parity.example/new", "max_participants": 20, **kw}
    # 3.5 sessions
    c = "session/create/"
    add("w create", "POST", c, "ig_m", sess("created"), mask=MASK)
    add("w create duplicate", "POST", c, "ig_m", sess("created"), mask=MASK)
    add("w create recurring", "POST", c, "ig_m",
        sess("weekly", starts_at=iso(days=11), ends_at=iso(days=11, hours=1), is_recurring=True,
             recurrence_type="WEEKLY", recurrence_interval=1, recurrence_end_date=at(days=32)[:10]),
        mask=MASK + (r"\.response\.child_session_ids\[\d+\]",))  # each server's new ids
    for name, who, body in (
            ("recurring no type", "ig_m", sess("bad series", is_recurring=True, recurrence_interval=1,
                                               recurrence_end_date=at(days=32)[:10])),
            ("ends first", "ig_m", sess("backwards", starts_at=iso(days=10, hours=2))),
            ("offline with link", "ig_m", sess("offline link", mode="OFFLINE", venue="Hall 1")),
            ("hybrid no venue", "ig_m", sess("hybrid", mode="HYBRID")),
            ("offline", "ig_m", sess("offline", mode="OFFLINE", venue="Hall 2", meeting_link=None)),
            ("other ig", "ig_m", sess("other ig", entity_id=ig2)),
            ("past", "ig_m", sess("past", starts_at=iso(days=-1), ends_at=iso(days=-1, hours=1))),
            ("no seats", "ig_m", sess("no seats", max_participants=0)),
            ("no type", "ig_m", {k: v for k, v in sess("no type").items() if k != "session_type"}),
            ("bad type", "ig_m", sess("bad type", session_type="EVENT_SESSION")),
            ("global unknown entity", "g_m", sess("global", entity_id=nope)),
            ("campus", "ca_m", sess("campus", session_type="CAMPUS_SESSION", entity_id=o["col"])),
            ("company", "co_m", sess("company", session_type="COMPANY_SESSION", entity_id=o["co"])),
            ("pending grant", "ca_m", sess("pending grant", session_type="COMPANY_SESSION", entity_id=o["co"])),
            ("deactivated", "off_m", sess("deactivated")), ("learner", "stranger", sess("learner"))):
        add(f"w create {name}", "POST", c, who, body, mask=MASK)
    u = lambda key: f"session/update/{i[key]}/"  # noqa: E731
    add("w update", "PATCH", u("s_sched"), "ig_m",
        {"title": f"{t} s_sched renamed", "description": f"{t} moved", "max_participants": 8}, mask=MASK)
    add("w update mode", "PATCH", u("s_pa"), "ig_m",
        {"mode": "HYBRID", "venue": "Room 4", "meeting_link": "https://meet.parity.example/h"}, mask=MASK)
    add("w update offline", "PATCH", u("s_full"), "ig_m", {"mode": "OFFLINE", "venue": "Room 5"}, mask=MASK)
    add("w update completed", "PATCH", u("s_done"), "ig_m", {"title": f"{t} late edit"})
    add("w update other's", "PATCH", u("s_camp"), "ig_m", {"title": f"{t} not mine"})
    add("w update deactivated", "PATCH", u("s_sched"), "off_m", {"title": f"{t} off"})
    add("w update unknown", "PATCH", f"session/update/{nope}/", "ig_m", {"title": f"{t} x"})
    add("w delete", "DELETE", u("s_del"), "ig_m", mask=MASK)
    add("w delete other's", "DELETE", u("s_camp"), "ig_m")
    add("w delete again", "DELETE", u("s_del"), "ig_m")
    k = lambda key: f"session/complete/{i[key]}/"  # noqa: E731
    add("w complete short", "POST", k("s_short"), "ig_m", mask=MASK)
    add("w complete early", "POST", k("s_early"), "ig_m", mask=MASK)
    add("w complete done", "POST", k("s_done"), "ig_m")
    add("w complete other's", "POST", k("s_camp"), "ig_m")
    v = lambda key: f"session/admin/verify/{i[key]}/"  # noqa: E731
    add("w admin approve", "PATCH", v("s_pa"), "boss", {"status": "SCHEDULED"}, mask=MASK)
    add("w admin reject", "PATCH", v("s_pa2"), "boss", {"status": "REJECTED"}, mask=MASK)
    add("w admin bad transition", "PATCH", v("s_done"), "boss", {"status": "SCHEDULED"})
    add("w admin bad status", "PATCH", v("s_sched"), "boss", {"status": "COMPLETED"})
    add("w admin by mentor", "PATCH", v("s_pa2"), "ig_m", {"status": "SCHEDULED"})
    add("w admin unknown", "PATCH", f"session/admin/verify/{nope}/", "boss", {"status": "SCHEDULED"})
    add("w admin list", "GET", f"session/admin/list/?search={t}&sortBy=starts_at&perPage=50", "boss", mask=MASK)
    add("w list own", "GET", f"session/list/?search={t}&sortBy=starts_at&perPage=50", "ig_m", mask=MASK)
    add("w detail own", "GET", f"session/list/{i['s_sched']}/", "ig_m", mask=MASK)
    # 3.6 participants
    j = lambda key: f"session/participation/join/{i[key]}/"  # noqa: E731
    add("w join", "POST", j("s_sched"), "mentee1", mask=MASK)
    add("w join again", "POST", j("s_sched"), "mentee1")
    add("w join stranger", "POST", j("s_sched"), "stranger", mask=MASK)
    add("w join full", "POST", j("s_full"), "mentee1")
    add("w join campus", "POST", j("s_camp"), "mentee2", mask=MASK)
    add("w join requested", "POST", j("s_req2"), "mentee1")
    add("w join unknown", "POST", f"session/participation/join/{nope}/", "mentee1")
    a = f"session/participant/add/{i['s_sched']}/"
    add("w add", "POST", a, "ig_m", {"muid": fx["add_t"][1]}, mask=MASK)
    add("w add again", "POST", a, "ig_m", {"muid": fx["add_t"][1]})
    add("w add unknown", "POST", a, "ig_m", {"muid": "nobody-w4b@mulearn"})
    add("w add not creator", "POST", a, "ca_m", {"muid": fx["stranger"][1]})
    add("w add no muid", "POST", a, "ig_m", {})
    add("w participants", "GET", f"session/participant/list/{i['s_sched']}/", "ig_m", mask=MASK)
    add("w participants other", "GET", f"session/participant/list/{i['s_sched']}/", "ca_m")
    pu = f"session/participant/update/{i['l_done_e']}/"
    add("w participant update", "PATCH", pu, "ig_m", {"attendance_status": "ATTENDED", "progress_note": f"{t} good",
                                                      "contributed_minutes": 45}, mask=MASK)
    add("w participant update zero", "PATCH", pu, "ig_m", {"contributed_minutes": 0})
    add("w participant update bad status", "PATCH", pu, "ig_m", {"attendance_status": "LATE"})
    add("w participant update other", "PATCH", pu, "ca_m", {"progress_note": f"{t} not mine"})
    add("w participant update unknown", "PATCH", f"session/participant/update/{nope}/", "ig_m",
        {"progress_note": "x"})
    fb = f"session/participant/feedback/{i['s_done']}/"
    add("w feedback", "PATCH", fb, "mentee1", {"feedback": f"{t} helpful", "rating": 5}, mask=MASK)
    add("w feedback bad rating", "PATCH", fb, "mentee1", {"rating": 6})
    add("w feedback by mentor", "PATCH", fb, "ig_m", {"feedback": f"{t} my own", "rating": 5}, mask=MASK)
    add("w feedback not attended", "PATCH", f"session/participant/feedback/{i['s_sched']}/", "mentee1", {"rating": 4})
    add("w feedback stranger", "PATCH", fb, "stranger", {"rating": 3})
    add("w history", "GET", "session/participant/history/?sortBy=created_at", "mentee1", mask=MASK)
    add("w available", "GET", f"session/available/?search={t}&perPage=50", "mentee1", mask=MASK)
    add("w delete completed", "DELETE", u("s_done"), "ig_m", mask=MASK)
    add("w history after delete", "GET", "session/participant/history/?sortBy=created_at", "mentee1", mask=MASK)
    add("w participants after delete", "GET", f"session/participant/list/{i['s_done']}/", "ig_m", mask=MASK)
    add("w analytics after delete", "GET", "analytics/personal/", "ig_m", mask=MASK)
    # 3.7 availability
    slot = {"ig": ig, "weekday": 3, "start_time": "14:00", "end_time": "15:00", "timezone": "Asia/Kolkata",
            "is_active": True, "valid_from": at(days=1)[:10], "valid_to": at(days=60)[:10]}
    for name, who, body in (("", "ig_m", slot), (" no ig", "ig_m", {**slot, "ig": None, "weekday": 5}),
                            (" other ig", "ig_m", {**slot, "ig": ig2}),
                            (" bad weekday", "ig_m", {**slot, "weekday": 8}),
                            (" bad timezone", "ig_m", {**slot, "timezone": "Mars/Base"}),
                            (" ends first", "ig_m", {**slot, "start_time": "16:00"}),
                            (" deactivated", "off_m", slot), (" learner", "stranger", slot)):
        add(f"w slot{name}", "POST", "availability/", who, body, mask=MASK)
    s1 = f"availability/{i['sl1']}/"
    add("w slot get", "GET", s1, "ig_m", mask=MASK)
    add("w slot patch", "PATCH", s1, "ig_m", {"weekday": 6, "start_time": "09:00", "end_time": "10:30"}, mask=MASK)
    add("w slot patch other ig", "PATCH", s1, "ig_m", {"ig": ig2}, mask=MASK)
    add("w slot patch other's", "PATCH", f"availability/{i['sl_ca']}/", "ig_m", {"weekday": 1})
    add("w slot delete", "DELETE", f"availability/{i['sl2']}/", "ig_m", mask=MASK)
    add("w slot delete other's", "DELETE", f"availability/{i['sl_ca']}/", "ig_m")
    add("w slot delete again", "DELETE", f"availability/{i['sl2']}/", "ig_m")
    add("w slots", "GET", "availability/?sortBy=weekday", "ig_m", mask=MASK)
    add("w public availability", "GET", f"public/availability/{fx['um']['ig_m']}/", "stranger", mask=MASK)
    add("w public availability deactivated", "GET", f"public/availability/{fx['um']['off_m']}/", "stranger", mask=MASK)
    # 3.8 student requests
    ask = {"session_type": "IG_SESSION", "entity_id": ig, "title": f"{t} please teach", "description": f"{t} request",
           "mode": "ONLINE", "starts_at": iso(days=12), "ends_at": iso(days=12, hours=1), "max_participants": 5}
    for name, who, body in (("", "req", ask), (" again", "req", ask),
                            (" no ig link", "stranger", {**ask, "title": f"{t} stranger asks"}),
                            (" past", "req", {**ask, "title": f"{t} past ask", "starts_at": iso(days=-1),
                                              "ends_at": iso(days=-1, hours=1)}),
                            (" campus", "req", {**ask, "title": f"{t} campus ask", "session_type": "CAMPUS_SESSION",
                                                "entity_id": o["col"]}),
                            (" anon", None, {**ask, "title": f"{t} anon ask"})):
        add(f"w request{name}", "POST", "session/student/request/", who, body, mask=MASK)
    add("w my requests", "GET", "session/student/my-requests/?status=REQUESTED&sortBy=starts_at", "req", mask=MASK)
    add("w student requests", "GET", f"session/student-requests/?search={t}&sortBy=starts_at", "ig_m", mask=MASK)
    add("w student requests global", "GET", f"session/student-requests/?search={t}&sortBy=starts_at", "g_m",
        mask=MASK)
    sv = lambda key: f"session/student-requests/{i[key]}/verify/"  # noqa: E731
    add("w approve request", "PATCH", sv("s_req"), "ig_m",
        {"status": "APPROVED", "meeting_link": "https://meet.parity.example/req"}, mask=MASK)
    add("w approve request again", "PATCH", sv("s_req"), "ig_m", {"status": "APPROVED"})
    add("w reject request by campus mentor", "PATCH", sv("s_req2"), "ca_m", {"status": "REJECTED"})
    add("w reject request deactivated", "PATCH", sv("s_req2"), "off_m", {"status": "REJECTED"})
    add("w verify request bad status", "PATCH", sv("s_req2"), "ig_m", {"status": "MAYBE"})
    add("w reject request", "PATCH", sv("s_req2"), "ig_m", {"status": "REJECTED"}, mask=MASK)
    add("w verify request unknown", "PATCH", f"session/student-requests/{nope}/verify/", "ig_m", {"status": "APPROVED"})
    # 3.9 task proposals
    task = {"hashtag": f"{h}new", "title": f"{t} new task", "karma": 40, "usage_count": 1, "description": f"{t} task",
            "type": fx["type"], "level": fx["level"], "ig": ig, "skill_ids": fx["skills"]}
    for name, who, body in (("", "ig_m", task), (" same hashtag", "ig_m", task),
                            (" no hash", "ig_m", {**task, "hashtag": f"{slug(seed)}mx-nohash"}),
                            (" other ig", "ig_m", {**task, "hashtag": f"{h}other", "ig": ig2}),
                            (" no ig", "ig_m", {k2: v2 for k2, v2 in {**task, "hashtag": f"{h}noig"}.items()
                                                if k2 != "ig"}),
                            (" huge karma", "ig_m", {**task, "hashtag": f"{h}karma", "karma": 1000000}),
                            (" deactivated", "off_m", {**task, "hashtag": f"{h}off"}),
                            (" learner", "stranger", {**task, "hashtag": f"{h}learner"})):
        add(f"w task{name}", "POST", "tasks/", who, body, mask=MASK)
    add("w tasks", "GET", "tasks/?sortBy=hashtag", "ig_m", mask=MASK)  # Django's lists define no order
    add("w tasks pending", "GET", "tasks/?approval_status=pending&sortBy=hashtag", "ig_m", mask=MASK)
    tp, ta = f"tasks/{i['t_pend']}/", f"tasks/{i['t_appr']}/"
    add("w task get", "GET", tp, "ig_m", mask=MASK)
    add("w task delete approved", "DELETE", ta, "ig_m")
    add("w task put", "PUT", tp, "ig_m", {**task, "hashtag": f"{h}pend", "title": f"{t} pending edited", "karma": 60},
        mask=MASK)
    add("w task put approved", "PUT", ta, "ig_m", {**task, "hashtag": f"{h}appr", "title": f"{t} approved edited"},
        mask=MASK)
    add("w task put other's", "PUT", tp, "ca_m", {**task, "hashtag": f"{h}pend", "title": f"{t} not mine"})
    add("w task delete", "DELETE", tp, "ig_m", mask=MASK)
    add("w task delete again", "DELETE", tp, "ig_m")
    add("w ig dropdown", "GET", "tasks/ig-dropdown/", "ig_m", mask=MASK)
    # 3.10 opportunities
    opp = {"ig": ig, "type": "INTERNSHIP", "title": f"{t} internship", "description": f"{t} a parity internship",
           "eligibility": "Anyone", "application_url": "https://apply.parity.example/w4b", "starts_at": iso(days=1),
           "ends_at": iso(days=30)}
    for name, who, body in (("", "ig_m", opp),
                            (" javascript url", "ig_m", {**opp, "title": f"{t} js", "application_url":
                                                         "javascript:alert(1)"}),
                            (" ftp url", "ig_m", {**opp, "title": f"{t} ftp", "application_url":
                                                  "ftp://files.parity.example/x"}),
                            (" text url", "ig_m", {**opp, "title": f"{t} text",
                                                   "application_url": "apply at the desk"}),
                            (" ends first", "ig_m", {**opp, "title": f"{t} backwards", "starts_at": iso(days=30),
                                                     "ends_at": iso(days=1)}),
                            (" no scope", "ig_m", {k2: v2 for k2, v2 in opp.items() if k2 != "ig"}),
                            (" other ig", "ig_m", {**opp, "ig": ig2, "title": f"{t} other"}),
                            (" bad type", "ig_m", {**opp, "type": "GIG", "title": f"{t} gig"}),
                            (" campus", "ca_m", {**opp, "ig": None, "org": o["col"], "type": "CHALLENGE",
                                                 "title": f"{t} campus challenge"}),
                            (" ig and org", "ig_m", {**opp, "org": o["col"], "title": f"{t} both"}),
                            (" deactivated", "off_m", {**opp, "title": f"{t} off"}),
                            (" learner", "stranger", {**opp, "title": f"{t} learner"})):
        add(f"w opportunity{name}", "POST", "opportunities/", who, body, mask=MASK)
    op = lambda key, tail="": f"opportunities/{i[key]}/{tail}"  # noqa: E731
    add("w opportunity get", "GET", op("o_draft"), "ig_m", mask=MASK)
    add("w opportunity patch", "PATCH", op("o_draft"), "ig_m",
        {"title": f"{t} o_draft edited", "eligibility": "Second years"}, mask=MASK)
    add("w opportunity patch url", "PATCH", op("o_draft"), "ig_m", {"application_url": "mailto:x@parity.example"},
        mask=MASK)
    add("w opportunity publish", "POST", op("o_draft", "publish/"), "ig_m", mask=MASK)
    add("w opportunity publish again", "POST", op("o_draft", "publish/"), "ig_m")
    add("w opportunity close", "POST", op("o_pub", "close/"), "ig_m", mask=MASK)
    add("w opportunity close draft", "POST", op("o_arch", "close/"), "ig_m")
    add("w opportunity delete", "DELETE", op("o_arch"), "ig_m", mask=MASK)
    add("w opportunity other's", "PATCH", op("o_draft"), "ca_m", {"title": f"{t} not mine"})
    add("w opportunity after revoke", "GET", op("o_rev"), "rev_m", mask=MASK)
    add("w opportunity patch after revoke", "PATCH", op("o_rev"), "rev_m", {"title": f"{t} o_rev edited"}, mask=MASK)
    add("w opportunity publish after revoke", "POST", op("o_rev", "publish/"), "rev_m", mask=MASK)
    add("w opportunity delete after revoke", "DELETE", op("o_rev"), "rev_m", mask=MASK)
    add("w opportunities", "GET", f"opportunities/?search={t}", "ig_m", mask=MASK)
    add("w public opportunities", "GET", f"opportunities/public/?ig_id={ig}", None, mask=MASK)
    add("w public opportunities search", "GET", f"opportunities/public/?search={t}", None, mask=MASK)
    add("w admin cancel", "PATCH", v("s_sched"), "boss", {"status": "CANCELLED"}, mask=MASK)
    add("w join cancelled", "POST", j("s_sched"), "add_t")
    reqs[-1]["after"] = lambda args: forget_mx(args, fx, seed)
    return reqs
