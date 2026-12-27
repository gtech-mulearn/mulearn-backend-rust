"""Wave 4c, manage-interns (`im:`), the write phase on `interns_manage.setup_im`'s rows: the Lead's and the Admin's
reads of the set-up state (`interns_manage.im_reads_after`), then tasks (create, edit, verify with karma, delete),
leave review, timesheet and monthly review, interns (onboard, status, Lead, end date, deactivate, reassign, the
XLSX import), teams (create, edit, deactivate, activate) and the nine method/path pairs Django always failed on
(Rust answers 405).

A Lead acts only on their own team (A); the Admin acts on any team. The import workbook is built here (columns
muid, team, lead, join_date, end_date). A verify adds karma to the intern's wallet; the cleanup puts it back.
Every request checks `im`; the last one removes what the seed made.
"""

from __future__ import annotations

from .c_common import adder, broken, chain, csv_bytes, day, last_month, mark, multipart, nth, workbook
from .interns_manage import M, im_reads_after
from .interns_setup import forget_world, hashtag, titled

NEW_ID = ("\\.response(.*\\.)?(id|created_at|updated_at|user_id|link_id)",)
# A review's answer also carries the times of the review each server wrote.
REVIEWED = ("\\.response\\.(reviewed_at|updated_at)",)
STAMPED = ("\\.response\\.(updated_at|deactivated_at)",)  # the time of the write: two requests, two seconds


def im_write_requests(fx: dict, seed: int) -> list[dict]:
    reqs = im_reads_after(fx, seed)
    add = adder(reqs, "im:", M, fx, seed, check=("im",))
    m, t, ts, lv, mr, tm, code = mark(seed), fx["task"], fx["ts"], fx["leave"], fx["mr"], fx["team"], fx["code"]
    muid = lambda k: fx[k][1]  # noqa: E731
    # tasks
    tag = hashtag(code["a"], f"login-page-{seed}")
    job = {"assigned_to": muid("a1"), "title": f"{titled(seed, 'im')} new task", "category": "Frontend",
           "description": f"{m} build the login page", "hashtag": tag, "complexity": nth(("MEDIUM", "HIGH"), seed),
           "deadline": day(7)}
    add("w task create", "POST", "tasks/", "lead", job, mask=NEW_ID)
    add("w task bad hashtag", "POST", "tasks/", "lead", {**job, "hashtag": "#intern-wrong-login"})
    add("w task no hashtag", "POST", "tasks/", "lead", {k: v for k, v in job.items() if k != "hashtag"})
    add("w task past deadline", "POST", "tasks/", "lead", {**job, "deadline": day(-1)})
    add("w task bad complexity", "POST", "tasks/", "lead", {**job, "complexity": "EPIC"})
    add("w task other team", "POST", "tasks/", "lead",
        {**job, "assigned_to": muid("b1"), "hashtag": hashtag(code["b"], "x")})
    add("w task other team by admin", "POST", "tasks/", "admin",
        {**job, "assigned_to": muid("b1"), "hashtag": hashtag(code["b"], f"api-{seed}"),
         "title": f"{titled(seed, 'im')} admin task"}, mask=NEW_ID)
    add("w task verified flag", "POST", "tasks/", "lead", {**job, "is_verified": True})
    add("w task former intern", "POST", "tasks/", "lead", {**job, "assigned_to": muid("former")})
    add("w task by pk", "POST", "tasks/", "lead",
        {**job, "assigned_to": fx["a3"][0], "title": f"{titled(seed, 'im')} pk task"}, mask=NEW_ID)
    add("w task update", "PATCH", f"tasks/{t['a2']}/", "lead",
        {"status": "IN_PROGRESS", "remark": f"{m} keep going", "deadline": day(12)}, mask=NEW_ID)
    add("w task reassign", "PATCH", f"tasks/{t['a2']}/", "lead", {"assigned_to": muid("a3")}, mask=NEW_ID)
    add("w task verified hashtag", "PATCH", f"tasks/{t['a3']}/", "lead", {"hashtag": hashtag(code["a"], "new")})
    add("w task patch other team", "PATCH", f"tasks/{t['b1']}/", "lead", {"status": "IN_PROGRESS"})
    add("w task patch verify flag", "PATCH", f"tasks/{t['a2']}/", "lead", {"is_verified": True})
    add("w task verify", "POST", f"tasks/{t['a1']}/verify/", "lead", {"karma_awarded": nth((15, 20), seed)})
    add("w task verify again", "POST", f"tasks/{t['a1']}/verify/", "lead", {"karma_awarded": 5})
    add("w task verify negative", "POST", f"tasks/{t['a2']}/verify/", "lead", {"karma_awarded": -5})
    add("w task verify not a number", "POST", f"tasks/{t['a2']}/verify/", "lead", {"karma_awarded": "lots"})
    add("w task verify other team", "POST", f"tasks/{t['b1']}/verify/", "lead", {"karma_awarded": 5})
    add("w task verify by intern", "POST", f"tasks/{t['a2']}/verify/", "a1", {"karma_awarded": 5})
    add("w task delete verified", "DELETE", f"tasks/{t['a3']}/", "lead")
    add("w task delete", "DELETE", f"tasks/{t['a2']}/", "lead")
    add("w task delete again", "DELETE", f"tasks/{t['a2']}/", "lead")
    add("w tasks by intern after", "GET", f"tasks/by-intern/{muid('a1')}/", "lead", mask=NEW_ID)
    add("w plain task", "POST", "tasks/", "plain", job)
    # leave review
    rv = lambda k: f"leave/{lv[k]}/review/"  # noqa: E731
    add("w leave approve", "PATCH", rv("a1"), "lead", {"action": "approve", "review_note": f"{m} enjoy"})
    add("w leave approve again", "PATCH", rv("a1"), "lead", {"action": "approve"})
    add("w leave reject", "PATCH", rv("a2"), "lead", {"action": "reject", "review_note": f"{m} sprint week"})
    add("w leave bad action", "PATCH", rv("a3"), "lead", {"action": "maybe"})
    add("w leave not pending", "PATCH", rv("a3"), "lead", {"action": "approve"})
    add("w leave other team", "PATCH", rv("b1"), "lead", {"action": "approve"})
    add("w leave note not text", "PATCH", rv("b1"), "admin", {"action": "reject", "review_note": 5})
    add("w leave by admin", "PATCH", rv("b1"), "admin", {"action": "approve", "review_note": f"{m} ok"})
    add("w leave by intern", "PATCH", rv("a2"), "a3", {"action": "approve"})
    # timesheet and monthly review
    tr = lambda k: f"reviews/timesheets/{ts[k]}/review/"  # noqa: E731
    add("w ts review", "PATCH", tr("a1"), "lead", {"review_note": f"{m} good day"})
    add("w ts review long note", "PATCH", tr("a2"), "lead", {"review_note": "x" * 400})
    add("w ts review other team", "PATCH", tr("b1"), "lead", {"review_note": f"{m} x"})
    add("w ts review get", "GET", tr("a1"), "lead")
    mv = lambda k: f"reviews/monthly/{mr[k]}/review/"  # noqa: E731
    add("w mr approve", "PATCH", mv("a1"), "lead", {"action": "approve", "review_note": f"{m} great month"},
        mask=REVIEWED)
    add("w mr reject", "PATCH", mv("a2"), "lead", {"action": "reject", "review_note": f"{m} add detail"}, mask=REVIEWED)
    add("w mr reject no note", "PATCH", mv("b1"), "admin", {"action": "reject"}, mask=REVIEWED)
    add("w mr bad action", "PATCH", mv("b1"), "admin", {"action": "close"})
    add("w mr already approved", "PATCH", mv("a3"), "lead", {"action": "approve"})
    add("w mr other team", "PATCH", mv("b1"), "lead", {"action": "approve"})
    add("w mr get", "GET", mv("a1"), "lead")
    year, month = last_month()
    add("w mr missing after", "GET", f"reviews/monthly/missing/?year={year}&month={month}", "lead")
    # interns
    join, end = day(0), day(90)
    add("w onboard", "POST", "interns/", "admin", {"mu_id": muid("new1"), "team_id": tm["a"], "join_date": join,
                                                   "end_date": end}, mask=NEW_ID)
    add("w onboard again", "POST", "interns/", "admin", {"mu_id": muid("new1"), "team_id": tm["a"],
                                                         "join_date": join, "end_date": end})
    add("w onboard by lead", "POST", "interns/", "lead", {"user_id": fx["new2"][0], "team_id": tm["a"],
                                                          "join_date": day(1), "end_date": day(60)}, mask=NEW_ID)
    add("w onboard other team by lead", "POST", "interns/", "lead", {"mu_id": muid("plain"), "team_id": tm["b"],
                                                                      "join_date": join, "end_date": end})
    add("w onboard inactive team", "POST", "interns/", "admin", {"mu_id": muid("plain"), "team_id": tm["x"],
                                                                 "join_date": join, "end_date": end})
    add("w onboard end before join", "POST", "interns/", "admin", {"mu_id": muid("plain"), "team_id": tm["a"],
                                                                   "join_date": day(10), "end_date": day(5)})
    add("w onboard no end", "POST", "interns/", "admin", {"mu_id": muid("plain"), "team_id": tm["a"], "join_date": join})
    add("w onboard unknown", "POST", "interns/", "admin", {"mu_id": "nobody-w4c@mulearn", "team_id": tm["a"],
                                                           "join_date": join, "end_date": end})
    add("w plain onboard", "POST", "interns/", "plain", {"mu_id": muid("plain"), "team_id": tm["a"],
                                                         "join_date": join, "end_date": end})
    p = lambda k: f"interns/{fx[k][0]}/"  # noqa: E731
    add("w status at risk", "PATCH", p("a1"), "lead", {"status": "AT_RISK", "reason": f"{m} missed standups"},
        mask=NEW_ID)
    add("w status no reason", "PATCH", p("a2"), "lead", {"status": "AT_RISK"})
    add("w status active", "PATCH", p("risk"), "lead", {"status": "ACTIVE", "reason": f"{m} back on track"},
        mask=NEW_ID)
    add("w status on leave", "PATCH", p("a2"), "lead", {"status": "ON_LEAVE", "reason": f"{m} x"})
    add("w lead by lead", "PATCH", p("a3"), "lead", {"is_lead": True})
    add("w lead by admin", "PATCH", p("a3"), "admin", {"is_lead": True}, mask=NEW_ID)
    add("w unlead by admin", "PATCH", p("a3"), "admin", {"is_lead": False}, mask=NEW_ID)
    add("w end date", "PATCH", p("a2"), "lead", {"end_date": day(120)}, mask=NEW_ID)
    add("w end date past", "PATCH", p("a2"), "admin", {"end_date": day(-200)})
    add("w patch team", "PATCH", p("a2"), "lead", {"team_id": tm["b"]})
    add("w patch role", "PATCH", p("a2"), "admin", {"role": "Intern Lead"})
    add("w patch other team", "PATCH", p("b1"), "lead", {"status": "AT_RISK", "reason": f"{m} x"})
    add("w patch former", "PATCH", p("former"), "lead", {"status": "ACTIVE", "reason": f"{m} x"})
    add("w deactivate no reason", "DELETE", p("a2"), "lead", {})
    add("w deactivate", "DELETE", p("a2"), "lead", {"reason": f"{m} left the program"})
    add("w deactivate again", "DELETE", p("a2"), "lead", {"reason": f"{m} again"})
    add("w deactivate other team", "DELETE", p("b1"), "lead", {"reason": f"{m} x"})
    move = {"user_ids": [fx["a3"][0]], "team_id": tm["b"], "end_date": day(100)}
    add("w reassign by lead", "POST", "interns/reassign/", "lead", move)
    add("w reassign", "POST", "interns/reassign/", "admin", move, mask=NEW_ID)
    add("w reassign inactive team", "POST", "interns/reassign/", "admin", {**move, "user_ids": [fx["b1"][0]],
                                                                           "team_id": tm["x"]})
    add("w reassign not an intern", "POST", "interns/reassign/", "admin", {**move, "user_ids": [fx["plain"][0]]})
    add("w reassign empty", "POST", "interns/reassign/", "admin", {**move, "user_ids": []})
    add("w status after", "GET", f"status/?team_id={tm['b']}", "admin")
    # the XLSX import
    head = ["muid", "team", "lead", "join_date", "end_date"]
    sheet = lambda *rows: multipart({}, {"excel_file": (  # noqa: E731
        "interns.xlsx", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", workbook([head, *rows]))})
    add("w import", "POST", "interns/import/", "admin",
        **sheet([muid("imp1"), code["a"], "", day(0), day(90)],
                [muid("imp2"), code["b"], nth(("TRUE", "yes"), seed), day(0), day(60)],
                ["nobody-w4c@mulearn", code["a"], "", day(0), day(30)], [muid("plain"), "ZZQX9", "", day(0), day(30)],
                [muid("plain"), "", "", day(0), day(30)], [muid("imp1"), code["a"], "", day(0), day(90)]), mask=NEW_ID)
    add("w import by lead", "POST", "interns/import/", "lead",
        **sheet([muid("plain"), code["b"], "", day(0), day(30)]), mask=NEW_ID)
    add("w import missing column", "POST", "interns/import/", "admin", **multipart({}, {"excel_file": (
        "interns.xlsx", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        workbook([["muid", "lead"], [muid("plain"), "no"]]))}))
    add("w import not xlsx", "POST", "interns/import/", "admin", **multipart({}, {"excel_file": (
        "interns.csv", "text/csv", csv_bytes([head, [muid("plain"), code["a"], "", day(0), day(30)]]))}))
    add("w import no file", "POST", "interns/import/", "admin", **multipart({"note": "none"}, {}))
    # teams
    made = {"name": f"{m} im new", "code": f"{code['a'][:-1]}N", "description": f"{m} a new team"}
    add("w team create", "POST", "teams/", "admin", made, mask=NEW_ID)
    add("w team create same code", "POST", "teams/", "admin", {**made, "name": f"{m} im new twice"})
    add("w team create bad code", "POST", "teams/", "admin", {**made, "code": "w-4"})  # not 2-10 letters or digits
    add("w team create lower code", "POST", "teams/", "admin", {**made, "code": f"{code['a'][:-1]}l".lower(),
                                                                "name": f"{m} im lower"}, mask=NEW_ID)
    add("w team create by lead", "POST", "teams/", "lead", {**made, "code": f"{code['a'][:-1]}Q"})
    add("w team create by plain", "POST", "teams/", "plain", {**made, "code": f"{code['a'][:-1]}Q"})
    add("w team edit own", "PATCH", f"teams/{tm['a']}/", "lead", {"description": f"{m} edited by the lead"},
        mask=STAMPED)
    add("w team edit other", "PATCH", f"teams/{tm['b']}/", "lead", {"description": f"{m} x"})
    add("w team rename", "PATCH", f"teams/{tm['b']}/", "admin", {"name": f"{m} im b renamed"}, mask=STAMPED)
    add("w team code clash", "PATCH", f"teams/{tm['b']}/", "admin", {"code": code["a"]})
    add("w team deactivate with members", "DELETE", f"teams/{tm['a']}/", "admin")
    add("w team deactivate by lead", "DELETE", f"teams/{tm['e']}/", "lead")
    add("w team deactivate", "DELETE", f"teams/{tm['e']}/", "admin", mask=STAMPED)
    add("w team deactivate again", "DELETE", f"teams/{tm['e']}/", "admin")
    add("w team activate by lead", "POST", f"teams/{tm['e']}/activate/", "lead")
    add("w team activate", "POST", f"teams/{tm['x']}/activate/", "admin", mask=STAMPED)
    add("w team activate again", "POST", f"teams/{tm['x']}/activate/", "admin")
    add("w team activate unknown", "POST", f"teams/{fx['nope']}/activate/", "admin")
    add("w teams after", "GET", "teams/?include_inactive=true&sortBy=code", "admin", mask=NEW_ID)  # names repeat
    # always failed on Django (400 or 500): Rust answers 405
    i, k = fx["a1"][0], t["a1"]
    broken(add, (("POST", f"interns/{i}/", "interns/{id}/"), ("PATCH", "interns/", "interns/"),
                 ("DELETE", "interns/", "interns/"), ("POST", f"teams/{tm['a']}/", "teams/{id}/"),
                 ("PATCH", "teams/", "teams/"), ("DELETE", "teams/", "teams/"), ("POST", f"tasks/{k}/", "tasks/{id}/"),
                 ("PATCH", "tasks/", "tasks/"), ("DELETE", "tasks/", "tasks/")), "admin")
    reqs[-1]["after"] = chain(reqs[-1].get("after"),
                              lambda args: forget_world(args, seed, "im", fx["users"], fx["snap"]))
    return reqs
