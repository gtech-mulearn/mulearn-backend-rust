"""Wave 4c, the intern's own workspace (`in:`, `/api/v1/dashboard/intern/`): fixtures, the read phase, the setup
and the rows a write checks. The write requests are in `interns_self_writes`.

The parity copy's memberships belong to accounts it does not hold, so the read phase only sends what needs no
intern: anonymous and plain learner refusals and the Admin's views (team list, leaderboard, guild minutes, with
bad pages and a bad `?date=`, W4-INT-7, W4-INT-16, W4-INT-24). The write phase runs on `setup_in`'s rows:
teams A and B (codes `W4C<seed>NA`, `W4C<seed>NB`) and G, named like a legacy guild (seed 1 `Design Guild`,
seed 2 `Mobile Guild`) so a minutes write can pass on both servers (W4-INT-28); interns `a` (with an earlier
stint in B), `b`, `rev`, Lead `lead` of A and `glead` of G, `c` in B, `off` (INACTIVE), `soon` (starts in five
days), `away` (ON_LEAVE), `norole` (a membership but no Intern link) and `plain` (a learner); tasks, timesheets,
leave of every type and status, last month's reviews, minutes of A, G and the legacy `Frontend Guild`, and Quest
Log rows. Writes check `in` (`interns_setup.ROWS` for the write users and the seed's `in` teams). The last
request removes it all.
"""

from __future__ import annotations

import json

from .c_common import adder, admin, cast, day, fixed, last_month, mark, nth, people, servers
from .interns_setup import (code_of, hashtag, leave, member, minute, quest, review, task, team, timesheet,
                            wallets, world_rows)

P = "/api/v1/dashboard/intern/"
NAMES = ("a", "b", "lead", "glead", "c", "off", "soon", "away", "rev", "plain", "norole")
GUILDS = ("Frontend Guild", "Backend Guild", "Design Guild", "Mobile Guild")
# The setup's rows the rules recompute answers from (the last request removes them).
# Memberships: (key, user, team, `member` options).
MEMBERS = (("a-old", "a", "b", {"status": "INACTIVE", "current": 0, "join": -120, "end": -61}),
           ("a", "a", "a", {"end": 150}), ("b", "b", "a", {"join": -30}), ("lead", "lead", "a", {"lead": True}),
           ("glead", "glead", "g", {"lead": True}), ("c", "c", "b", {}), ("off", "off", "a", {"status": "INACTIVE"}),
           ("soon", "soon", "a", {"join": 5, "end": 90}), ("away", "away", "a", {"status": "ON_LEAVE"}),
           ("rev", "rev", "a", {}), ("norole", "norole", "a", {"roles": False}))
# Tasks: (key, assignee, team or None, maker, `task` options).
TASKS = (("a1", "a", "a", "lead", {"deadline": 3}),
         ("a2", "a", "a", "lead", {"status": "IN_PROGRESS", "complexity": "MEDIUM"}),
         ("a3", "a", "a", "lead", {"status": "COMPLETED", "verified": 1, "karma": 10, "deadline": -5}),
         ("old", "a", "b", "admin", {"status": "COMPLETED", "deadline": -70}),
         ("none", "a", None, "admin", {"status": "IN_PROGRESS"}), ("c1", "c", "b", "admin", {}),
         ("r1", "rev", "a", "lead", {}))
# Leave of team A: (key, user, type, first and last day from today, status; reviewed by `lead` unless PENDING).
LEAVES = (("pend", "a", "CASUAL", 10, 11, "PENDING"), ("appr", "a", "SICK", -20, -19, "APPROVED"),
          ("rej", "a", "EMERGENCY", -15, -15, "REJECTED"), ("wfh", "a", "WFH", -10, -9, "APPROVED"),
          ("b", "b", "CASUAL", 20, 20, "PENDING"))


def in_read_fixtures(db: str, seed: int) -> dict:
    return {"learner": people(db, "in", seed, 1)[0], "admin": admin(db), "nope": fixed(seed, "in", "nope")}


def in_read_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "in:", P, fx, seed)
    for path in ("timesheets/", "teams/", "leaderboard/", "minutes/"):
        add(f"anon {path}", "GET", path)
    for path in ("timesheets/", "timesheets/prefill/", "timesheets/today/", "teams/", "leaderboard/",
                 "leaderboard/me/", "minutes/", "overview/status/", "overview/activity/", "overview/leaderboard/top/",
                 "team/members/", "tasks/mine/", "leave/", "leave/balance/", "monthly-reviews/",
                 "monthly-reviews/current/"):
        add(f"learner {path}", "GET", path, "learner")
    guild = nth(GUILDS, seed)
    for path in ("teams/", "leaderboard/", f"leaderboard/?page=2&page_size={seed}", "leaderboard/?page=x",
                 "leaderboard/?page_size=500", "leaderboard/?page=0", "leaderboard/me/", "minutes/",
                 f"minutes/?guild={guild.replace(' ', '%20')}", "minutes/?date=2026-12-01", "minutes/?date=bad",
                 "minutes/?search=sync", "minutes/?sortBy=-date", "minutes/?perPage=1&pageIndex=2",
                 f"minutes/{fx['nope']}/", "timesheets/", "overview/status/", "tasks/mine/"):
        add(f"admin {path}", "GET", path, "admin")
    return reqs


def in_write_fixtures(db: str, seed: int) -> dict:
    crowd = people(db, "in", seed, len(NAMES) + 1)[1:]
    f = lambda name: fixed(seed, "in", name)  # noqa: E731
    keys, guild = ("a1", "a2", "a3", "old", "none", "c1", "r1"), nth(("Design Guild", "Mobile Guild"), seed)
    return {**cast(NAMES, crowd), "users": [c[0] for c in crowd], "admin": admin(db),
            "snap": wallets(db, [c[0] for c in crowd]), "guild": guild,
            "codes": {k: f"{code_of(seed, 'in')}{k.upper()}" for k in ("a", "b", "g")},
            "names": {"a": f"{mark(seed)} in a", "b": f"{mark(seed)} in b", "g": guild},
            "team": {k: f(f"team-{k}") for k in ("a", "b", "g")}, "task": {k: f(f"task-{k}") for k in keys},
            "ts": {k: f(f"ts-{k}") for k in ("a", "old", "b")},
            "leave": {k: f(f"leave-{k}") for k in ("pend", "appr", "rej", "wfh", "b")},
            "mr": {k: f(f"mr-{k}") for k in ("a", "rev", "b")}, "min": {k: f(f"min-{k}") for k in ("a", "g", "leg")},
            "nope": f("nope")}


def setup_in(args, fx: dict, seed: int) -> None:
    servers(args, fx)
    by, lead = fx["admin"][0], fx["lead"][0]
    ta, tb = team(args, seed, "in", "a", by), team(args, seed, "in", "b", by)
    tg = team(args, seed, "in", "g", by, name=fx["guild"])
    u, teams = {**{k: fx[k][0] for k in NAMES}, "admin": by}, {"a": ta, "b": tb, "g": tg, None: None}
    for key, who, tk, opts in MEMBERS:
        member(args, seed, "in", key, u[who], teams[tk]["id"], by, **opts)
    t = fx["task"]
    for key, who, tk, maker, opts in TASKS:
        task(args, seed, "in", key, u[who], teams[tk], u[maker], **opts)
    entry = json.dumps([{"task_id": t["a2"], "status": "IN_PROGRESS", "remark": f"W4C{seed} half way"}])
    timesheet(args, seed, "in", "a", u["a"], ta["id"], day(-1, ist=True), tasks=entry)
    timesheet(args, seed, "in", "old", u["a"], tb["id"], day(-70))
    timesheet(args, seed, "in", "b", u["b"], ta["id"], day(-1, ist=True))
    for key, who, kind, start, end, status in LEAVES:
        leave(args, seed, "in", key, u[who], ta["id"], kind, start, end, status, lead if status != "PENDING" else None)
    year, month = last_month()
    review(args, seed, "in", "a", u["a"], ta["id"], year, month, "APPROVED", lead)
    review(args, seed, "in", "rev", u["rev"], ta["id"], year, month, "REJECTED", lead)
    review(args, seed, "in", "b", u["b"], ta["id"], year, month)
    minute(args, seed, "in", "a", ta["name"], day(-2), lead)
    minute(args, seed, "in", "g", tg["name"], day(-3), u["glead"])
    minute(args, seed, "in", "leg", "Frontend Guild", day(-4), by)
    quest(args, seed, "in", "a1", u["a"], 0, "DAILY_LOG", "#intern-daily-log", ta["id"], u["a"])
    quest(args, seed, "in", "a2", u["a"], 10, "TASK_VERIFIED", hashtag(ta["code"], "a3-screen"), ta["id"], lead,
          t["a3"])
    quest(args, seed, "in", "b", u["b"], 5, "TASK_VERIFIED", "#intern-task-verified", ta["id"], lead)


def in_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    return world_rows(db, meta["seed"], "in", meta["fx"]["users"])


def in_read_after(fx: dict, seed: int):
    """The write phase's reads of the new state, by every kind of caller (no row changes)."""
    reqs: list[dict] = []
    add = adder(reqs, "in:", P, fx, seed, check=("in",))
    t, ts, lv, mr, mn = fx["task"], fx["ts"], fx["leave"], fx["mr"], fx["min"]
    for path in ("overview/status/", "overview/activity/", "overview/leaderboard/top/", "leaderboard/",
                 f"leaderboard/?page=2&page_size={seed}", "leaderboard/?page=-1", "leaderboard/me/", "team/members/",
                 "teams/", "tasks/mine/", "tasks/mine/?all=true", "tasks/mine/?search=task", "tasks/mine/?sortBy=status",
                 "tasks/mine/?perPage=2&pageIndex=2", f"tasks/{t['a1']}/detail/", f"tasks/{t['old']}/detail/",
                 f"tasks/{t['c1']}/detail/", f"tasks/{fx['nope']}/detail/", "timesheets/", "timesheets/?scope=previous",
                 "timesheets/?scope=all", "timesheets/?scope=bad", f"timesheets/{ts['a']}/", f"timesheets/{ts['old']}/",
                 f"timesheets/{ts['b']}/", "timesheets/prefill/", "timesheets/today/", "timesheets/history/",
                 "timesheets/history/?scope=all&perPage=1&pageIndex=2", "leave/", "leave/?status=PENDING",
                 "leave/?sortBy=status", "leave/history/", "leave/balance/", f"leave/{lv['pend']}/",
                 f"leave/{lv['b']}/", "monthly-reviews/", "monthly-reviews/prefill/", "monthly-reviews/current/",
                 "monthly-reviews/history/", f"monthly-reviews/{mr['a']}/", f"monthly-reviews/{mr['b']}/", "minutes/",
                 f"minutes/{mn['a']}/", f"minutes/{mn['g']}/", f"minutes/{mn['leg']}/"):
        add(f"w a {path}", "GET", path, "a")
    for who, path in (("b", "leaderboard/me/"), ("c", "team/members/"), ("c", "minutes/"), ("c", f"minutes/{mn['a']}/"),
                      ("lead", "team/members/"), ("lead", "minutes/"), ("glead", "minutes/"),
                      ("glead", f"minutes/{mn['g']}/"), ("off", "overview/status/"), ("off", "team/members/"),
                      ("off", "timesheets/prefill/"), ("soon", "timesheets/prefill/"), ("soon", "overview/status/"),
                      ("away", "timesheets/prefill/"), ("away", "leaderboard/me/"), ("norole", "overview/status/"),
                      ("norole", "minutes/"), ("plain", "timesheets/"), ("plain", "minutes/"),
                      ("admin", "minutes/"), ("admin", f"minutes/{mn['leg']}/"), ("admin", f"minutes/{mn['a']}/"),
                      ("admin", "leaderboard/"), ("admin", "teams/"),
                      ("rev", "monthly-reviews/current/"), ("rev", "monthly-reviews/prefill/")):
        add(f"w {who} {path}", "GET", path, who)
    return reqs
