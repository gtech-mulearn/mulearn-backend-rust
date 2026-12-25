"""Wave 4c, the intern's own workspace (`in:`), the write phase on `interns_self.setup_in`'s rows: reads of the
set-up state by every kind of caller (`interns_self.in_read_after`), then timesheet submits and edits, task
updates and submits, leave requests and cancels, monthly reviews, guild minutes and the ten method/path pairs
Django always failed on (W4-INT-11, W4-INT-12).

Numbered cases sent: W4-INT-3 (output links), -6 (a wrong `duration_days`), -13 (a task entry status an intern may
not set), -16, -17 (leave limits on the UTC day), -22 (overlap), -24, -28 (minutes under a team name, a legacy
guild name and another team's name), -29 (`task: null`). Timesheet days are IST days (today and yesterday only);
leave days are UTC days. A monthly review is accepted only while the review window is open (the last two days of a
month and the first two of the next), so on other days both servers refuse the submit and the resubmit. Every
request checks `in`; the last one removes what the seed made.
"""

from __future__ import annotations

from .c_common import NEW, adder, broken, chain, day, mark, nth
from .interns_self import P, in_read_after
from .interns_setup import forget_world


def in_write_requests(fx: dict, seed: int) -> list[dict]:
    reqs = in_read_after(fx, seed)
    add = adder(reqs, "in:", P, fx, seed, check=("in",))
    m, t, ts, lv, mr, mn, g = mark(seed), fx["task"], fx["ts"], fx["leave"], fx["mr"], fx["min"], fx["names"]
    today, yesterday = day(0, ist=True), day(-1, ist=True)
    text = f"{m} built the profile form, wrote its unit tests and fixed two review comments"
    sheet = {"entry_date": today, "description": text, "hours": nth((5.5, 7), seed), "blockers": "",
             "end_of_day_note": f"{m} tests tomorrow",
             "task": [{"task_id": t["a1"], "status": nth(("IN_PROGRESS", "ON_HOLD"), seed), "remark": f"{m} started"}]}
    plain = {k: v for k, v in sheet.items() if k != "task"}
    # timesheets: submit
    add("w ts create", "POST", "timesheets/", "a", sheet)
    add("w ts create again", "POST", "timesheets/", "a", sheet)
    add("w ts create yesterday", "POST", "timesheets/", "a", {**sheet, "entry_date": yesterday})
    add("w ts create two days ago", "POST", "timesheets/", "a", {**plain, "entry_date": day(-2, ist=True)})
    add("w ts create tomorrow", "POST", "timesheets/", "a", {**plain, "entry_date": day(1, ist=True)})
    add("w ts short description", "POST", "timesheets/", "b", {**plain, "description": f"{m} short"})
    add("w ts zero hours", "POST", "timesheets/", "b", {**plain, "hours": 0})
    add("w ts too many hours", "POST", "timesheets/", "b", {**plain, "hours": 25})
    add("w ts other's task", "POST", "timesheets/", "b",
        {**plain, "task": [{"task_id": t["c1"], "status": "IN_PROGRESS"}]})
    add("w ts duplicate task", "POST", "timesheets/", "rev",
        {**plain, "task": [{"task_id": t["r1"], "status": "IN_PROGRESS"}, {"task_id": t["r1"], "status": "COMPLETED"}]})
    add("w ts not an intern status", "POST", "timesheets/", "rev",
        {**plain, "task": [{"task_id": t["r1"], "status": nth(("NOT_STARTED", "OVERDUE"), seed)}]})
    add("w ts create no task", "POST", "timesheets/", "b", plain)
    for who in ("soon", "away", "off", "norole", "plain"):
        add(f"w ts create {who}", "POST", "timesheets/", who, plain)
    add("w ts today after", "GET", "timesheets/today/", "a", mask=NEW)  # the sheet "w ts create" made
    # timesheets: edit
    edit = {"description": f"{text} and the docs", "hours": 7.25, "edit_reason": f"{m} wrong hours",
            "task": [{"task_id": t["a2"], "status": "COMPLETED", "remark": f"{m} done"}]}
    add("w ts edit", "PATCH", f"timesheets/{ts['a']}/", "a", edit)
    add("w ts edit no reason", "PATCH", f"timesheets/{ts['a']}/", "a", {"hours": 6})
    add("w ts edit date", "PATCH", f"timesheets/{ts['a']}/", "a", {"entry_date": day(-2, ist=True),
                                                                  "edit_reason": f"{m} date"})
    add("w ts edit task null", "PATCH", f"timesheets/{ts['a']}/", "a", {"task": None, "edit_reason": f"{m} no task"})
    add("w ts edit other's", "PATCH", f"timesheets/{ts['b']}/", "a", {"hours": 2, "edit_reason": f"{m} x"})
    add("w ts edit old stint", "PATCH", f"timesheets/{ts['old']}/", "a", {"hours": 2, "edit_reason": f"{m} old"})
    add("w ts edit unknown", "PATCH", f"timesheets/{fx['nope']}/", "a", {"hours": 2, "edit_reason": f"{m} x"})
    # tasks
    link = f"https://github.com/w4c/parity/pull/{seed}"
    add("w task progress", "PATCH", f"tasks/{t['a1']}/", "a", {"status": "IN_PROGRESS"})
    add("w task submit", "PATCH", f"tasks/{t['a1']}/submit/", "a", {"status": "WAITING_FOR_REVIEW", "output_link": link})
    add("w task script link", "PATCH", f"tasks/{t['a2']}/", "a", {"status": "COMPLETED", "output_link": "javascript:alert(1)"})
    add("w task relative link", "PATCH", f"tasks/{t['a2']}/", "a", {"output_link": "github.com/w4c/parity"})
    add("w task long link", "PATCH", f"tasks/{t['a2']}/", "a", {"output_link": "https://x.example/" + "a" * 600})
    add("w task not editable status", "PATCH", f"tasks/{t['a2']}/", "a", {"status": "NOT_STARTED"})
    add("w task bad status", "PATCH", f"tasks/{t['a2']}/", "a", {"status": "DONE"})
    add("w task verified", "PATCH", f"tasks/{t['a3']}/", "a", {"status": "IN_PROGRESS"})
    add("w task other's", "PATCH", f"tasks/{t['c1']}/", "a", {"status": "IN_PROGRESS"})
    add("w task no team", "PATCH", f"tasks/{t['none']}/submit/", "a", {"status": "COMPLETED", "output_link": link})
    add("w task unknown", "PATCH", f"tasks/{fx['nope']}/", "a", {"status": "IN_PROGRESS"})
    add("w task by plain", "PATCH", f"tasks/{t['a2']}/", "plain", {"status": "IN_PROGRESS"})
    # leave
    kind = nth(("CASUAL", "SICK"), seed)
    req = lambda start, end, k=kind: {"leave_type": k, "start_date": day(start), "end_date": day(end),  # noqa: E731
                                      "reason": f"{m} family function"}
    add("w leave create", "POST", "leave/", "a", {**req(30, 31), "duration_days": 5})
    add("w leave overlap", "POST", "leave/", "a", req(10, 10))
    add("w leave overlap new", "POST", "leave/", "a", req(31, 33))
    add("w leave too far back", "POST", "leave/", "a", req(-40, -40))
    add("w leave too far ahead", "POST", "leave/", "a", req(100, 100))
    add("w leave too long", "POST", "leave/", "a", req(40, 75))
    add("w leave backwards", "POST", "leave/", "a", req(50, 45))
    add("w leave wfh", "POST", "leave/", "a", req(35, 35, "WFH"))
    add("w leave earlier stint", "POST", "leave/", "a", req(-25, -25, "EMERGENCY"))
    add("w leave before program", "POST", "leave/", "b", req(-35, -35))
    add("w leave past tenure", "POST", "leave/", "b", req(55, 65))
    add("w leave bad type", "POST", "leave/", "b", req(3, 3, "HOLIDAY"))
    add("w leave no reason", "POST", "leave/", "b", {k: v for k, v in req(3, 3).items() if k != "reason"})
    for who in ("off", "soon", "plain"):
        add(f"w leave {who}", "POST", "leave/", who, req(3, 3))
    add("w leave cancel", "PATCH", f"leave/{lv['pend']}/", "a", {"action": "cancel"})
    add("w leave cancel again", "PATCH", f"leave/{lv['pend']}/cancel/", "a", {"action": "cancel"})
    add("w leave cancel approved", "PATCH", f"leave/{lv['appr']}/", "a", {"action": "cancel"})
    add("w leave cancel other's", "PATCH", f"leave/{lv['b']}/", "a", {"action": "cancel"})
    add("w leave bad action", "PATCH", f"leave/{lv['b']}/", "b", {"action": "approve"})
    add("w leave balance after", "GET", "leave/balance/", "a")
    # monthly reviews (refused on both servers outside the window)
    body = {"monthly_review": f"{m} I shipped the profile form and learnt testing", "rating": 4,
            "learnings": f"{m} tests", "challenges_faced": f"{m} time", "next_month_plan": f"{m} the dashboard",
            "blockers": "", "suggestions": f"{m} more reviews"}
    add("w review create", "POST", "monthly-reviews/", "b", body)
    add("w review bad rating", "POST", "monthly-reviews/", "b", {**body, "rating": 9})
    add("w review resubmit", "PATCH", f"monthly-reviews/{mr['rev']}/", "rev", {**body, "rating": 3})
    add("w review edit approved", "PATCH", f"monthly-reviews/{mr['a']}/", "a", body)
    add("w review edit other's", "PATCH", f"monthly-reviews/{mr['b']}/", "a", body)
    add("w review plain", "POST", "monthly-reviews/", "plain", body)
    # guild minutes
    note = lambda guild, d, title: {"guild": guild, "date": d, "title": f"{m} in {title}",  # noqa: E731
                                    "minutes": f"{m} we planned the sprint and split the work"}
    add("w minutes create", "POST", "minutes/", "glead", note(g["g"], day(-1), "sync new"), mask=("\\.response\\.id",))
    add("w minutes create again", "POST", "minutes/", "glead", note(g["g"], day(-1), "sync twice"))
    add("w minutes team name", "POST", "minutes/", "lead", note(g["a"], day(-1), "sync team"),
        mask=("\\.response\\.id",))
    add("w minutes other team", "POST", "minutes/", "lead", note(g["g"], day(-5), "sync other"),
        mask=("\\.response\\.id",))
    add("w minutes by intern", "POST", "minutes/", "a", note(g["g"], day(-6), "sync intern"))
    add("w minutes legacy by admin", "POST", "minutes/", "admin",
        note(nth(("Backend Guild", "Frontend Guild"), seed), day(-1), "sync legacy"), mask=("\\.response\\.id",))
    add("w minutes blank", "POST", "minutes/", "glead", {**note(g["g"], day(-7), "sync blank"), "minutes": "   "})
    add("w minutes bad date", "POST", "minutes/", "glead", note(g["g"], "2026-13-01", "sync bad"))
    add("w minutes unknown guild", "POST", "minutes/", "admin", note("No Such Guild", day(-1), "sync none"))
    add("w minutes update", "PUT", f"minutes/{mn['g']}/", "glead", note(g["g"], day(-3), "sync g edited"))
    add("w minutes update other team", "PUT", f"minutes/{mn['a']}/", "glead", note(g["g"], day(-8), "sync moved"))
    add("w minutes update by intern", "PUT", f"minutes/{mn['g']}/", "a", note(g["g"], day(-3), "sync x"))
    add("w minutes update unknown", "PUT", f"minutes/{fx['nope']}/", "glead", note(g["g"], day(-9), "sync y"))
    add("w minutes list after", "GET", "minutes/", "glead")
    add("w minutes delete", "DELETE", f"minutes/{mn['g']}/", "glead")
    add("w minutes delete again", "DELETE", f"minutes/{mn['g']}/", "glead")
    add("w minutes delete legacy by lead", "DELETE", f"minutes/{mn['leg']}/", "lead")
    add("w minutes delete by intern", "DELETE", f"minutes/{mn['a']}/", "a")
    # always failed on Django (W4-INT-11, W4-INT-12): Rust answers 405
    broken(add, (("PATCH", "timesheets/", "timesheets/"), ("POST", f"timesheets/{ts['a']}/", "timesheets/{id}/"),
                 ("POST", f"leave/{lv['appr']}/", "leave/{id}/"),
                 ("POST", f"leave/{lv['appr']}/cancel/", "leave/{id}/cancel/"), ("PATCH", "leave/", "leave/"),
                 ("PATCH", "monthly-reviews/", "monthly-reviews/"),
                 ("POST", f"monthly-reviews/{mr['a']}/", "monthly-reviews/{id}/")), "a")
    broken(add, (("PUT", "minutes/", "minutes/"), ("DELETE", "minutes/", "minutes/"),
                 ("POST", f"minutes/{mn['a']}/", "minutes/{id}/")), "glead")
    reqs[-1]["after"] = chain(reqs[-1].get("after"),
                              lambda args: forget_world(args, seed, "in", fx["users"], fx["snap"]))
    return reqs
