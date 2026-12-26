"""Wave 5a `dd:`: the Discord moderation pages (Django `api/dashboard/discord_moderator/`, Rust `admin::discord`)
under `/api/v1/dashboard/discord-moderator/`: the karma activity list, the pending counts and the approvers'
leaderboard.

The read phase pages and searches the seed's karma activity log as the Admin, counts the pending rows (overall,
on the seed's busiest day, W5-DMO-1, and with an unreadable date), and sends the leaderboard options; the seed
holds no approval, so the leaderboard is empty there. `setup_dd` gives one of the seed's people the "Discord
Moderation" capability, gives two others one full name (`W5B<seed> Approver`) and adds five karma rows (fixed ids)
those two approved, two of them at midnight of a day the seed has no row on. The write phase reads every page as
the capability holder, counts that day, and ranks the approvers (W5-DMO-3, W5-DMO-4). The last request removes the
rows and the grant and puts the two names back.
"""

from __future__ import annotations

from ..core import sql
from .b_common import (DASH, VERSION, WHEN, adder, admin, both, capability, drop_cache, fixed, forget, insert, mark,
                       people, quoted)

DD = DASH + "discord-moderator/"
DAY = "2026-11-20"
# key -> (approver index for peer, approver index for appraiser, peer approved, created at)
KARMA = {"k1": (0, None, 1, f"{DAY} 00:00:00"), "k2": (0, 0, 1, f"{DAY} 10:00:00"),
         "k3": (1, None, 1, f"{DAY} 23:59:59"), "k4": (None, None, 0, f"{DAY} 00:00:00"),
         "k5": (None, None, 0, f"{DAY} 08:30:00")}


def first(name: str) -> str:
    """The first word of a name, to search by."""
    return (name.split() or ["Thomas"])[0]


def dd_read_fixtures(db: str, seed: int) -> dict:
    row = sql(db, f"""SELECT u.full_name, t.title FROM karma_activity_log k JOIN user u ON u.id = k.user_id
                     JOIN task_list t ON t.id = k.task_id ORDER BY k.id LIMIT 1 OFFSET {17 * seed}""")[0]
    busiest = sql(db, "SELECT DATE(created_at) FROM karma_activity_log GROUP BY 1 ORDER BY COUNT(*) DESC, 1 LIMIT 1")
    return {"admin": admin(db), "learner": people(db, "dd", seed, 1)[0], "name": row[0], "task": row[1],
            "day": busiest[0][0]}


def dd_read_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "dd:", DD, fx, seed)
    word = fx["task"].split()[-1]
    for q, name in (("", "default"), ("?pageIndex=3&perPage=5", "page 3"), (f"?search={word}", "search task"),
                    (f"?search={first(fx['name'])}&perPage=20", "search name"), ("?perPage=1000", "big page")):
        add(f"r tasklist {name}", "GET", f"tasklist/{q}", "admin")
    for q, name in (("", "all"), (f"?date={fx['day']}", "day"), ("?date=15-12-2026", "bad date")):
        add(f"r pendingcounts {name}", "GET", f"pendingcounts/{q}", "admin")  # W5-DMO-1
    for q, name in (("", "peer"), ("?option=appraiser", "appraiser"), ("?option=mentor", "bad option")):
        add(f"r leaderboard {name}", "GET", f"leaderboard/{q}", "admin")
    for page in ("tasklist", "pendingcounts", "leaderboard"):
        add(f"r {page} learner", "GET", f"{page}/", "learner")
        add(f"r {page} anon", "GET", f"{page}/")
    return reqs


def dd_write_fixtures(db: str, seed: int) -> dict:
    p = people(db, "dd", seed, 5)
    task = sql(db, "SELECT id FROM task_list ORDER BY id LIMIT 1")[0][0]
    return {"admin": admin(db), "learner": p[0], "moderator": p[1], "approvers": p[2:4], "doer": p[4], "task": task,
            "ids": {k: fixed(seed, "dd", f"karma-{k}") for k in KARMA}, "same": f"{mark(seed)} Approver"}


def setup_dd(args, fx: dict, seed: int) -> None:
    by = fx["admin"][0]
    capability(args, seed, "dd", "mod", fx["moderator"][0], "Discord Moderation", by)
    both(args, f"UPDATE user SET full_name = %s WHERE id IN ({quoted(a[0] for a in fx['approvers'])})", fx["same"])
    ap = fx["approvers"]
    for n, (key, (peer, appraiser, ok, at)) in enumerate(KARMA.items()):
        insert(args, "karma_activity_log", {
            "id": fx["ids"][key], "user_id": fx["doer"][0], "karma": 10 + n, "task_id": fx["task"],
            "task_message_id": f"{mark(seed)}-{key}", "peer_approved": ok,
            "peer_approved_by": ap[peer][0] if peer is not None else None,
            "appraiser_approved": int(appraiser is not None),
            "appraiser_approved_by": ap[appraiser][0] if appraiser is not None else None,
            "updated_by": by, "updated_at": at, "created_by": by, "created_at": at, "mentor_review_status": "PENDING"})


def dd_write_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "dd:", DD, fx, seed)
    add("w tasklist moderator", "GET", "tasklist/", "moderator")
    add("w tasklist search doer", "GET", f"tasklist/?search={first(fx['doer'][3])}&perPage=50", "moderator")
    add("w pendingcounts moderator", "GET", "pendingcounts/", "moderator")
    add("w pendingcounts day", "GET", f"pendingcounts/?date={DAY}", "admin")  # W5-DMO-1
    add("w leaderboard", "GET", "leaderboard/", "moderator")  # W5-DMO-4
    add("w leaderboard appraiser", "GET", "leaderboard/?option=appraiser", "admin")
    add("w leaderboard search", "GET", "leaderboard/?search=zzz&perPage=1", "admin")  # W5-DMO-3
    add("w leaderboard learner", "GET", "leaderboard/", "learner")
    reqs[-1]["after"] = lambda args: forget_dd(args, fx, seed)
    return reqs


def dd_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    return []


def forget_dd(args, fx: dict, seed: int) -> None:
    forget(args, f"DELETE FROM karma_activity_log WHERE id IN ({quoted(fx['ids'].values())})",
           f"DELETE FROM dynamic_user WHERE id = '{fixed(seed, 'dd', 'cap-mod')}'")
    for a in fx["approvers"]:
        both(args, "UPDATE user SET full_name = %s WHERE id = %s", a[3], a[0])
    drop_cache(VERSION)


assert WHEN  # the karma rows carry their own times (KARMA)
