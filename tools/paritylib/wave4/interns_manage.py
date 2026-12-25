"""Wave 4c, manage-interns (`im:`, `/api/v1/dashboard/manage-interns/`): fixtures, the read phase, the setup and
the rows a write checks. The write requests are in `interns_manage_writes`.

The read phase reads the parity copy's own interns, teams, tasks, leave and reviews as the Admin (pages 1 and 2,
search, sort, every filter, the missing lists and the exports, bad months and dates) and is refused for anonymous
callers and a plain learner. The copy's tasks, leave and timesheets belong to accounts it does not hold, so their
paged lists and review pages are read in the write phase, on team A. The write phase runs on `setup_im`'s rows:
teams A, B (codes `W4C<seed>MA`, `W4C<seed>MB`), an inactive X and an empty E; Leads `lead` (A) and `lead_b` (B);
interns `a1`-`a3` and `risk` (AT_RISK) in A, `b1` in B, `former` (an ended stint in A); learners `new1`, `new2`
(onboarded), `imp1`, `imp2` (imported) and `plain`; tasks waiting for review, open and verified; yesterday's
timesheets; PENDING and APPROVED leave; last month's PENDING and APPROVED reviews. Writes check `im`
(`interns_setup.ROWS` for the write users and the seed's `im` teams); the last request removes it all and puts the
wallets back.
"""

from __future__ import annotations

from ..core import sql
from .c_common import adder, admin, cast, day, fixed, last_month, nth, people, servers
from .interns_setup import code_of, hashtag, leave, member, quest, review, task, team, timesheet, wallets, world_rows

M = "/api/v1/dashboard/manage-interns/"
NAMES = ("lead", "lead_b", "a1", "a2", "a3", "risk", "b1", "former", "new1", "new2", "imp1", "imp2", "plain")
TEAMS = ("a", "b", "x", "e")


def im_read_fixtures(db: str, seed: int) -> dict:
    pick = lambda q: nth(sql(db, q), seed)[0]  # noqa: E731
    return {"learner": people(db, "im", seed, 1)[0], "admin": admin(db), "nope": fixed(seed, "im", "nope"),
            "team": pick("SELECT id FROM intern_teams WHERE is_active = 1 ORDER BY code"),
            "task": pick("SELECT id FROM intern_task ORDER BY id"),
            "leave": pick("SELECT id FROM intern_leave_request ORDER BY id"),
            "intern": pick("SELECT user_id FROM user_intern_team_link WHERE is_current = 1 ORDER BY user_id")}


def im_read_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "im:", M, fx, seed)
    for path in ("interns/", "teams/", "tasks/", "leave/", "reviews/timesheets/", "status/"):
        add(f"anon {path}", "GET", path)
    for path in ("interns/", "status/", "teams/", "tasks/", "leave/", "reviews/timesheets/", "reviews/monthly/",
                 "reviews/monthly/missing/", "reviews/timesheets/missing/", "interns/import/template/",
                 "interns/export/"):
        add(f"learner {path}", "GET", path, "learner")
    tm, size = fx["team"], nth((5, 3), seed)
    # The copy's own tasks, leave and timesheets belong to accounts it does not hold: Django counts them in a page
    # it cannot fill, Rust neither (with the accounts there both agree). Their lists and review pages are read in
    # the write phase, on `setup_im`'s team A (`im_reads_after`).
    for path in ("interns/", f"interns/?perPage={size}&pageIndex=2", "interns/?search=a", "interns/?sortBy=full_name",
                 "interns/?sortBy=-created_at", "interns/?sortBy=status", "interns/?status=ACTIVE",
                 f"interns/?team_id={tm}", "interns/?include_former=true", f"interns/{fx['intern']}/",
                 f"interns/{fx['nope']}/", "status/", f"status/?team_id={tm}", "interns/export/",
                 "interns/import/template/", "teams/", "teams/?include_inactive=true&sortBy=code", f"teams/{tm}/",
                 f"teams/{fx['nope']}/", "tasks/?search=a", f"tasks/{fx['task']}/", f"tasks/{fx['nope']}/",
                 f"tasks/by-intern/{fx['admin'][1]}/", "tasks/by-intern/nobody-w4c@mulearn/",
                 f"leave/{fx['leave']}/", f"leave/{fx['nope']}/", "reviews/timesheets/?date_from=bad",
                 "reviews/monthly/", "reviews/monthly/?year=2026&month=11",
                 "reviews/monthly/?status=PENDING", "reviews/monthly/?month=13",
                 "reviews/monthly/missing/", "reviews/monthly/missing/?year=2026&month=11",
                 "reviews/monthly/missing/?month=13", "reviews/monthly/missing/export/?from=2026-10&to=2026-11",
                 "reviews/monthly/missing/export/?from=bad", "reviews/timesheets/missing/",
                 "reviews/timesheets/missing/?date=2026-12-01", "reviews/timesheets/missing/?date=bad",
                 "reviews/timesheets/missing/?date=2026-12-01&on_leave=true", "reviews/timesheets/missing/?date=2099-01-01",
                 "reviews/timesheets/missing/export/?from=2026-12-01&to=2026-12-07",
                 "reviews/timesheets/missing/export/?from=2026-12-07&to=2026-12-01"):
        add(f"admin {path}", "GET", path, "admin")
    return reqs


def im_write_fixtures(db: str, seed: int) -> dict:
    crowd = people(db, "im", seed, len(NAMES) + 1)[1:]
    f = lambda name: fixed(seed, "im", name)  # noqa: E731
    ids = [c[0] for c in crowd]
    return {**cast(NAMES, crowd), "users": ids, "admin": admin(db), "snap": wallets(db, ids), "nope": f("nope"),
            "team": {k: f(f"team-{k}") for k in TEAMS}, "code": {k: f"{code_of(seed, 'im')}{k.upper()}" for k in TEAMS},
            "task": {k: f(f"task-{k}") for k in ("a1", "a2", "a3", "b1")},
            "ts": {k: f(f"ts-{k}") for k in ("a1", "a2", "b1")},
            "leave": {k: f(f"leave-{k}") for k in ("a1", "a2", "a3", "b1")},
            "mr": {k: f(f"mr-{k}") for k in ("a1", "a2", "a3", "b1")}}


def setup_im(args, fx: dict, seed: int) -> None:
    servers(args, fx)
    by = fx["admin"][0]
    t = {k: team(args, seed, "im", k, by, active=0 if k == "x" else 1) for k in TEAMS}
    u = {k: fx[k][0] for k in NAMES}
    lead, a, b = u["lead"], t["a"]["id"], t["b"]["id"]
    member(args, seed, "im", "lead", lead, a, by, lead=True)
    member(args, seed, "im", "lead_b", u["lead_b"], b, by, lead=True)
    for k in ("a1", "a2", "a3"):
        member(args, seed, "im", k, u[k], a, by)
    member(args, seed, "im", "risk", u["risk"], a, by, status="AT_RISK")
    member(args, seed, "im", "b1", u["b1"], b, by)
    member(args, seed, "im", "former", u["former"], a, by, status="INACTIVE", current=0, join=-120, end=-30)
    task(args, seed, "im", "a1", u["a1"], t["a"], lead, status="WAITING_FOR_REVIEW")
    task(args, seed, "im", "a2", u["a2"], t["a"], lead, deadline=10)
    task(args, seed, "im", "a3", u["a1"], t["a"], lead, status="COMPLETED", verified=1, karma=10, deadline=-3)
    task(args, seed, "im", "b1", u["b1"], t["b"], u["lead_b"])
    yesterday = day(-1, ist=True)
    timesheet(args, seed, "im", "a1", u["a1"], a, yesterday)
    timesheet(args, seed, "im", "a2", u["a2"], a, day(-3, ist=True))
    timesheet(args, seed, "im", "b1", u["b1"], b, yesterday)
    leave(args, seed, "im", "a1", u["a1"], a, "CASUAL", 5, 6)
    leave(args, seed, "im", "a2", u["a2"], a, "SICK", 8, 8)
    leave(args, seed, "im", "a3", u["a3"], a, "EMERGENCY", -10, -10, "APPROVED", lead)
    leave(args, seed, "im", "b1", u["b1"], b, "CASUAL", 9, 9)
    year, month = last_month()
    for k in ("a1", "a2", "b1"):
        review(args, seed, "im", k, u[k], b if k == "b1" else a, year, month)
    review(args, seed, "im", "a3", u["a3"], a, year, month, "APPROVED", lead)
    quest(args, seed, "im", "a1", u["a1"], 10, "TASK_VERIFIED", hashtag(fx["code"]["a"], "a3-screen"), a,
          lead, fx["task"]["a3"])


def im_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    return world_rows(db, meta["seed"], "im", meta["fx"]["users"])


def im_reads_after(fx: dict, seed: int) -> list[dict]:
    """The write phase's reads of the set-up state: a Lead sees their own team only, the Admin every team."""
    reqs: list[dict] = []
    add = adder(reqs, "im:", M, fx, seed, check=("im",))
    t, ts, lv, mr, tm = fx["task"], fx["ts"], fx["leave"], fx["mr"], fx["team"]
    for who, path in (("lead", "interns/"), ("lead", f"interns/?team_id={tm['b']}"), ("lead", "interns/?status=AT_RISK"),
                      ("lead", "interns/?include_former=true"), ("lead", f"interns/{fx['a1'][0]}/"),
                      ("lead", f"interns/{fx['b1'][0]}/"), ("lead", f"interns/{fx['former'][0]}/"), ("lead", "status/"),
                      ("lead", "teams/"), ("lead", f"teams/{tm['b']}/"), ("lead", "tasks/"),
                      ("lead", f"tasks/{t['b1']}/"), ("lead", f"tasks/by-intern/{fx['a1'][1]}/"),
                      ("lead", f"tasks/by-intern/{fx['b1'][1]}/"), ("lead", "leave/"), ("lead", f"leave/{lv['b1']}/"),
                      ("lead", "reviews/timesheets/"), ("lead", f"reviews/timesheets/{ts['b1']}/review/"),
                      ("lead", "reviews/monthly/"), ("lead", f"reviews/monthly/{mr['b1']}/review/"),
                      ("lead", f"reviews/timesheets/missing/?date={day(-1, ist=True)}"),
                      ("lead", "reviews/monthly/missing/"), ("lead", "interns/export/"),
                      ("admin", f"interns/?team_id={tm['a']}&sortBy=full_name"), ("admin", f"status/?team_id={tm['a']}"),
                      ("admin", "teams/?include_inactive=true&sortBy=code"), ("admin", f"tasks/?team_id={tm['a']}"),
                      ("admin", f"tasks/?team_id={tm['a']}&perPage=2&pageIndex=2"),
                      ("admin", f"tasks/?team_id={tm['a']}&sortBy=-created_at"),
                      ("admin", f"leave/?team_id={tm['a']}&include_former=true"),
                      ("admin", f"leave/?team_id={tm['a']}&sortBy=status"),
                      ("admin", f"reviews/timesheets/?team_id={tm['a']}"),
                      ("admin", f"reviews/timesheets/?team_id={tm['a']}&date_from={day(-3)}&date_to={day(0)}"),
                      ("admin", f"reviews/timesheets/{ts['a2']}/review/"),
                      ("admin", f"reviews/monthly/{mr['a3']}/review/"),
                      ("admin", f"reviews/monthly/?team_id={tm['a']}"), ("a1", "interns/"), ("plain", "teams/")):
        add(f"w {who} {path}", "GET", path, who)
    return reqs
