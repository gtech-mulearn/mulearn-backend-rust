"""Wave 2 writes: read, archive and delete marks on the notification feed, then the team, push, task and
interest-group cases.

`setup_writes` inserts the same rows, with the same ids, into both copies: personal notifications
of two users per seed (`main` and `side`) and broadcasts of every target type, all in the seed's
category (`W2P{seed}`). Requests that leave an intended difference behind (W2-NTF-1 on a bulk call,
W2-NTF-21) run last and only on `side`, so the main user's later answers still compare exactly.
The team announcement cases follow them (team.py), then the push cases (push.py); the task, group,
achievement and user cases come last.
"""

from __future__ import annotations

import datetime as dt
import uuid

from ..core import mint, sql
from .requests import ACTIVE, N, feed, forget_badge, reader_requests
from .push import ADMIN, PUSH_CHECKS, push_requests, push_rows, setup_push
from .achievements import ACH_CHECKS, ach_rows, achievement_fixtures, achievement_requests, setup_achievements
from .groups import GROUP_CHECKS, group_fixtures, group_requests, group_rows, setup_groups
from .tasks import TASK_CHECKS, setup_tasks, task_fixtures, task_requests, task_rows
from .accounts import WRITE_CHECKS as ACCOUNT_CHECKS, account_writes, writer_rows
from .signup import SIGNUP_CHECKS, setup_signup, signup_rows, signup_writes
from .erase import ERASE_CHECKS, erase_rows, erase_writes, setup_erase
from .users import USER_CHECKS, setup_users, user_rows, user_writes
from .team import CHECKS as TEAM_CHECKS
from .team import setup_team, team_requests

WHEN = dt.datetime(2026, 12, 1)
FAR = "2030-01-01 00:00:00"
PAST = "2026-01-01 00:00:00"
READ_AT = (r"\.response\.results\[\d+\]\.read_at",)


def cat(seed: int) -> str:
    return f"W2P{seed}"


def fixed(seed: int, name: str) -> uuid.UUID:
    return uuid.uuid5(uuid.NAMESPACE_URL, f"mulearn-parity-w2/{seed}/{name}")


def hx(seed: int, name: str) -> str:
    return fixed(seed, name).hex


def at(secs: int) -> str:
    return (WHEN + dt.timedelta(seconds=secs)).strftime("%Y-%m-%d %H:%M:%S")


def lit(value: str | None) -> str:
    """A SQL literal for a value the test chose (never user input); None is NULL."""
    return "NULL" if value is None else "'" + value.replace("'", "''") + "'"


def write_fixtures(db: str, seed: int) -> dict:
    """Three members per seed (a verified organisation and a LEARNER IG each), never shared by seeds."""
    users = sql(db, f"""SELECT u.id, u.muid,
          (SELECT l.org_id FROM user_organization_link l WHERE l.user_id = u.id AND l.verified = 1
           ORDER BY l.org_id LIMIT 1),
          (SELECT g.ig_id FROM user_ig_link g WHERE g.user_id = u.id AND g.assignment_type = 'LEARNER'
             AND g.is_active = 1 ORDER BY g.ig_id LIMIT 1)
        FROM user u WHERE {ACTIVE}
          AND EXISTS (SELECT 1 FROM user_organization_link l WHERE l.user_id = u.id AND l.verified = 1)
          AND EXISTS (SELECT 1 FROM user_ig_link g WHERE g.user_id = u.id AND g.assignment_type = 'LEARNER'
                      AND g.is_active = 1)
        ORDER BY u.id LIMIT 3 OFFSET {3 * seed}""")
    main = users[0]
    other_ig = sql(db, """SELECT id FROM interest_group WHERE id NOT IN (SELECT ig_id FROM user_ig_link
                          WHERE user_id = %s AND assignment_type = 'LEARNER' AND is_active = 1)
                          ORDER BY id LIMIT 1""", main[0])[0][0]
    return {"main": main, "side": users[1], "reader": users[2], "other_ig": other_ig, "admin": sql(db, ADMIN)[0],
            "tasks": task_fixtures(db, seed), "groups": group_fixtures(db, seed),
            "achievements": achievement_fixtures(db, seed)}


# name -> (seconds after WHEN, is_read, is_archived, expired)
PERSONAL = {"unread": (1, 0, 0, False), "read": (2, 1, 0, False), "archived": (3, 0, 1, False),
            "expired": (4, 0, 0, True), "tie_a": (10, 0, 0, False), "tie_b": (10, 1, 0, False),
            "bulk": (12, 0, 0, False)}
# name -> (seconds after WHEN, target type, target key, expired)
BROADCASTS = {"global": (5, "global", None, False), "campus": (6, "campus", "org", False),
              "ig": (7, "interest_group", "ig", False), "other_ig": (8, "interest_group", "other_ig", False),
              "expired": (9, "global", None, True), "tie": (10, "global", None, False),
              "read": (11, "global", None, False), "archived": (13, "global", None, False),
              "bulk": (14, "global", None, False)}


READER_DAY = "2026-12-02"
TYPES = ("EVENT_PUBLISHED", "LC_INVITE", "ADMIN_BROADCAST", "PARITY_KIND")


def reader_rows(seed: int, uid: str) -> list[tuple]:
    """30 rows over four days, two per second, of every type, read, archived and expired mixed."""
    cats = ("MEDIA_CONTENT", "EVENTS", cat(seed))
    return [(hx(seed, f"rd_{i}"), uid, 86_400 * (i // 8) + 3_600 + 600 * (i % 8 // 2), int(i % 3 == 0),
             int(i % 7 == 6), i % 11 == 10, TYPES[i % 4], cats[i % 3]) for i in range(30)]


def setup_writes(args, fx: dict, seed: int) -> None:
    w, c = fx["writes"], cat(seed)
    main, side, reader = w["main"], w["side"], w["reader"]
    targets = {"org": main[2], "ig": main[3], "other_ig": w["other_ig"], "r_org": reader[2], "r_ig": reader[3]}
    broadcasts = {**BROADCASTS, "r_campus": (86_400 + 3_600, "campus", "r_org", False),
                  "r_ig": (86_400 + 4_200, "interest_group", "r_ig", False)}
    for db in (args.dj_db, args.rs_db):
        personal = [(hx(seed, f"p_{k}"), main[0], *v, "PARITY_KIND", c) for k, v in PERSONAL.items()]
        personal += [(hx(seed, "v_unread"), side[0], 1, 0, 0, False, "PARITY_KIND", c),
                     (str(fixed(seed, "v_legacy")), side[0], 2, 0, 0, False, "PARITY_KIND", c)]
        personal += reader_rows(seed, reader[0])
        for nid, uid, secs, read, archived, expired, kind, category in personal:
            sql(db, f"""INSERT INTO notification (id, user_id, title, description, created_at, created_by, type,
                          category, is_read, read_at, is_archived, expires_at, redirect_url, entity_type, entity_id)
                        VALUES (%s, %s, 'P own', 'parity row', %s, %s, %s, %s, {read},
                          {lit(at(0) if read else None)}, {archived}, {lit(PAST if expired else None)}, '/p',
                          'event', 'e1')""",
                nid, uid, at(secs), uid, kind, category)
        for k, (secs, kind, target, expired) in broadcasts.items():
            sql(db, f"""INSERT INTO broadcast_notification (id, title, description, url, target_type, target_id,
                          created_by, created_at, expires_at, notif_type, category)
                        VALUES (%s, %s, 'parity broadcast', '/b', %s, {lit(targets.get(target))}, %s, %s, %s,
                          'PARITY_KIND', %s)""",
                hx(seed, f"b_{k}"), f"B {k}", kind, main[0], at(secs), PAST if expired else FAR, c)
        for k, col in (("read", "read_at"), ("archived", "archived_at")):
            sql(db, f"""INSERT INTO broadcast_notification_read (id, broadcast_id, user_id, {col})
                        VALUES (%s, %s, %s, %s)""", hx(seed, f"r_{k}"), hx(seed, f"b_{k}"), main[0], at(0))
    setup_team(args, main[0], seed, hx, at, FAR)
    setup_push(args, w, seed)
    setup_tasks(args, w["tasks"], seed)
    setup_groups(args, w["groups"], seed)
    setup_achievements(args, w["achievements"], seed)
    setup_users(args, fx["users"], seed)
    setup_signup(args, fx["accounts"]["signup"], seed)
    setup_erase(args, seed)


def write_requests(fx: dict, seed: int) -> list[dict]:
    w, s = fx["writes"], seed
    main, side = w["main"], w["side"]
    tm, ts = mint(main[0], main[1]), mint(side[0], side[1])
    reqs: list[dict] = []
    rows = ("personal", "receipts")

    def add(name, method, path, body=None, token=tm, user=main[0], **kw):
        sent = {} if body is None else {"body": body}
        full = path if path.startswith("/api/") else N + path
        reqs.append({"name": name, "method": method, "path": full, "token": token, **sent,
                     "meta": {"seed": s, "user": user}, "check": rows, **kw})

    def badge(name):
        add(name, "GET", "/unread-count/", before=lambda: forget_badge(main[0]))

    reqs += reader_requests(w["reader"], READER_DAY, s)
    f = feed(f"category={cat(s)}")[len(N):]
    hy = lambda k: str(fixed(s, k))  # noqa: E731
    add("w:feed", "GET", f, mask=READ_AT)
    add("w:feed-unread", "GET", f + "&isRead=false", mask=READ_AT)
    add("w:feed-read", "GET", f + "&isRead=true", mask=READ_AT)
    badge("w:badge")
    add("w:read-own", "PATCH", f"/{hx(s, 'p_unread')}/read/")
    add("w:read-own-again", "PATCH", f"/{hy('p_unread')}/read/")
    add("w:read-broadcast", "PATCH", f"/{hy('b_global')}/read/")
    add("w:read-broadcast-again", "PATCH", f"/{hx(s, 'b_global')}/read/")
    add("w:read-braces", "PATCH", f"/%7B{hy('b_campus').upper()}%7D/read/")
    add("w:read-urn", "PATCH", f"/urn:uuid:{hy('b_ig')}/read/")
    add("w:archive-read-receipt", "PATCH", f"/{hx(s, 'b_read')}/archive/")
    add("w:archive-own", "PATCH", f"/{hx(s, 'p_read')}/archive/")
    add("w:delete-own", "DELETE", f"/{hx(s, 'p_tie_a')}/")
    add("w:delete-broadcast", "DELETE", f"/{hx(s, 'b_tie')}/")
    add("w:feed-after-marks", "GET", f, mask=READ_AT)
    add("w:expired-broadcast", "PATCH", f"/{hx(s, 'b_expired')}/read/")
    add("w:other-ig", "PATCH", f"/{hx(s, 'b_other_ig')}/read/")
    add("w:archived-receipt-read", "PATCH", f"/{hx(s, 'b_archived')}/read/")
    add("w:stranger", "PATCH", f"/{fx['stranger']}/read/")
    add("w:unknown", "PATCH", f"/{hx(s, 'nobody')}/archive/")
    add("w:not-uuid", "PATCH", "/not-a-uuid/read/")
    add("w:not-uuid-archive", "PATCH", "/123/archive/")
    add("w:not-uuid-delete", "DELETE", "/xyz/")
    add("w:bulk", "PATCH", "/read/", {"ids": [hx(s, "p_bulk"), hy("b_bulk"), hx(s, "b_bulk"), hx(s, "b_expired"),
                                             fx["stranger"]]})
    add("w:bulk-empty", "PATCH", "/read/", {"ids": []})
    add("w:bulk-string", "PATCH", "/read/", {"ids": hx(s, "p_tie_b")})
    add("w:bulk-missing", "PATCH", "/read/", {})
    add("w:bulk-form", "PATCH", "/read/", {"ids": [hx(s, "p_tie_b")]}, form=True)
    add("w:bulk-list-body", "PATCH", "/read/", [hx(s, "p_tie_b")])
    add("w:bulk-101", "PATCH", "/read/", {"ids": [hx(s, f"many{i}") for i in range(101)]})
    badge("w:badge-2")
    add("w:read-all", "PATCH", "/read-all/")
    add("w:read-all-again", "PATCH", "/read-all/")
    add("w:feed-after-read-all", "GET", f, mask=READ_AT)
    badge("w:badge-3")
    add("w:delete-all", "DELETE", "/delete/all/")
    add("w:delete-all-again", "DELETE", "/delete/all/")
    add("w:feed-final", "GET", f, mask=READ_AT)
    badge("w:badge-final")
    add("w:delete-list", "DELETE", "/")
    # Last, and on the side user only: each leaves an intended difference in the rows.
    add("v:bulk-mixed", "PATCH", "/read/", {"ids": [hx(s, "v_unread"), "nope", 5, None]}, token=ts, user=side[0])
    add("v:legacy-read", "PATCH", f"/{hx(s, 'v_legacy')}/read/", token=ts, user=side[0])
    add("v:legacy-archive", "PATCH", f"/{hy('v_legacy')}/archive/", token=ts, user=side[0])
    team_requests(add, s, main, ts, hx, hy)
    push_requests(add, s, w, w["admin"])
    reqs += task_requests(w["tasks"], s)
    reqs += group_requests(w["groups"], s)
    reqs += achievement_requests(w["achievements"], s)
    reqs += user_writes(fx["users"], s)
    reqs += account_writes(fx["accounts"], s)
    reqs += signup_writes(fx["accounts"]["signup"], s)
    reqs += erase_writes(s)
    return reqs


CHECKS = {
    "personal": """SELECT id, is_read, IF(read_at IS NULL, '-', 'set'), is_archived FROM notification
                   WHERE user_id = %s ORDER BY id""",
    "receipts": """SELECT broadcast_id, IF(read_at IS NULL, '-', 'set'), IF(archived_at IS NULL, '-', 'set')
                   FROM broadcast_notification_read WHERE user_id = %s ORDER BY 1, 2, 3""",
    **TEAM_CHECKS,
}


def rows_for(db: str, check: str, req: dict) -> list[list[str]]:
    if check in PUSH_CHECKS:
        return push_rows(db, check, req["meta"])
    if check in TASK_CHECKS:
        return task_rows(db, check, req["meta"])
    if check in GROUP_CHECKS:
        return group_rows(db, check, req["meta"])
    if check in ACH_CHECKS:
        return ach_rows(db, check, req["meta"])
    if check in USER_CHECKS:
        return user_rows(db, check, req["meta"])
    if check in ACCOUNT_CHECKS:
        return writer_rows(db, check, req["meta"])
    if check in SIGNUP_CHECKS:
        return signup_rows(db, check, req["meta"])
    if check in ERASE_CHECKS:
        return erase_rows(db, check, req["meta"])
    return sql(db, CHECKS[check], req["meta"]["user"])


def hook_view(db: str, messages: list[str], req: dict) -> list[str]:
    return sorted(messages)
