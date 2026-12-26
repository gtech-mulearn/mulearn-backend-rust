"""Wave 5a karma vouchers (`kv:`): `/api/v1/dashboard/karma-voucher/` on both servers.

The parity seed holds no voucher, so the reads see an empty table: the list, the export and the template, each
refused to a learner and to a caller with no token, and Django's eight method and path pairs that always fail.
The setup then adds, in both copies with fixed ids, an Associate role link, two marked tasks (`#w5c<seed>-live`
and `#w5c<seed>-gone`, the second deleted) and four vouchers: three with marked codes and one with the first code
of today (`P<ddmmyy>0001`, UTC, as both servers date codes), so every voucher the writes create is numbered from
0002 alike and deleting that one shows how each server numbers the next (`c_vouchers_writes`).

Rows (`kv`): every voucher (code, holder, task, karma, month, week, claimed, event, description, creator, editor)
and every audit row naming a voucher (`sal`: code, action|actor). The seed copy has neither, so the whole tables
are the seed's. The last write removes the seed's vouchers, audit rows, tasks and role link from both copies.
"""

from __future__ import annotations

import datetime as dt

from ..core import sql
from .c_common import WHEN, admin, adder, broken, forget, insert, mark, fixed, people, role, upload

BASE = "/api/v1/dashboard/karma-voucher/"
HEADERS = ["muid", "karma", "hashtag", "month", "week", "description", "event"]
CREATED = ("2026-12-05 09:00:00", "2026-12-05 09:01:00", "2026-12-05 09:02:00", "2026-12-05 09:03:00")
assert CREATED[0] == WHEN


def today_code(serial: int) -> str:
    """The `serial`-th code of today (UTC): `P<ddmmyy><serial:04>`."""
    return f"P{dt.datetime.now(dt.timezone.utc).strftime('%d%m%y')}{serial:04d}"


def missing(seed: int) -> str:
    """A voucher id neither copy holds."""
    return fixed(seed, "kv", "missing")


# ---------------------------------------------------------------- reads

def kv_read_fixtures(db: str, seed: int) -> dict:
    return {"admin": admin(db), "learner": people(db, "kv", seed, 1)[0]}


def kv_read_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "kv:", BASE, fx, seed)
    add("r list", "GET", "", "admin")
    add("r list page", "GET", "?perPage=5&pageIndex=1&sortBy=-created_at", "admin")
    add("r list no token", "GET", "")
    add("r list learner", "GET", "", "learner")
    add("r export empty", "GET", "export/", "admin")
    add("r export learner", "GET", "export/", "learner")
    add("r template learner", "GET", "base-template/", "learner")
    add("r template no token", "GET", "base-template/")
    add("r import learner", "POST", "import/", "learner", **upload([HEADERS]))
    add("r create learner", "POST", "create/", "learner", {"user": "x", "task": "#x", "karma": 1,
                                                             "month": "May", "week": "W1"})
    add("r delete no token", "DELETE", f"delete/{missing(seed)}/")
    one = f"{missing(seed)}/"
    broken(add, [("PATCH", "", "''"), ("DELETE", "", "''"), ("PATCH", "create/", "create/"),
                 ("DELETE", "create/", "create/"), ("GET", "update/" + one, "update/{id}/"),
                 ("POST", "update/" + one, "update/{id}/"), ("GET", "delete/" + one, "delete/{id}/"),
                 ("POST", "delete/" + one, "delete/{id}/")], "admin")
    return reqs


# ---------------------------------------------------------------- writes: fixtures, setup, rows, cleanup

def kv_write_fixtures(db: str, seed: int) -> dict:
    users = people(db, "kv", seed, 6)
    return {"admin": admin(db), "h1": users[1], "h2": users[2], "h3": users[3], "assoc": users[4],
            "learner": users[5], "type": sql(db, "SELECT id FROM task_type ORDER BY id LIMIT 1")[0][0],
            "live": f"#w5c{seed}-live", "gone": f"#w5c{seed}-gone",
            "task_live": fixed(seed, "kv", "task-live"), "task_gone": fixed(seed, "kv", "task-gone"),
            "v": [fixed(seed, "kv", f"v{n}") for n in range(1, 5)], "coded": today_code(1)}


def vouchers(fx: dict, seed: int) -> list[dict]:
    """The setup's four vouchers: unclaimed, claimed with an event, unclaimed with no week, today's first code."""
    m, by = mark(seed), fx["admin"][0]
    rows = [(f"{m}V1", "h1", 10, "W1", "January", 0, None, f"{m} first"),
            (f"{m}V2", "h2", 20, "W2", "February", 1, f"{m} meetup", f"{m} second"),
            (f"{m}V3", "h3", 30, None, "March", 0, None, None),
            (fx["coded"], "h1", 40, "W4", "December", 0, None, f"{m} coded")]
    return [{"id": fx["v"][n], "code": code, "user_id": fx[who][0], "task_id": fx["task_live"], "karma": karma,
             "week": week, "month": month, "claimed": claimed, "event": event, "description": text,
             "updated_by": by, "updated_at": CREATED[n], "created_by": by, "created_at": CREATED[n]}
            for n, (code, who, karma, week, month, claimed, event, text) in enumerate(rows)]


def kv_setup(args, fx: dict, seed: int) -> None:
    m, by = mark(seed), fx["admin"][0]
    role(args, seed, "kv", "assoc", fx["assoc"][0], "Associate")
    for key, deleted in (("live", 0), ("gone", 1)):
        insert(args, "task_list", {"id": fx[f"task_{key}"], "hashtag": fx[key], "title": f"{m} {key} task",
                                   "karma": 10, "type_id": fx["type"], "updated_by": by, "updated_at": WHEN,
                                   "created_by": by, "created_at": WHEN, "is_deleted": deleted,
                                   "deleted_at": WHEN if deleted else None, "deleted_by": by if deleted else None})
    for v in vouchers(fx, seed):
        insert(args, "voucher_log", v)


def kv_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    return sql(db, """SELECT 'v', code, user_id, task_id, karma, month, week, claimed, event, description,
                             created_by, updated_by FROM voucher_log""") + \
        sql(db, """SELECT 'sal', entity_id, CONCAT(action_type, '|', actor_user_id) FROM system_action_log
                   WHERE entity_name = 'voucher_log'""")


def forget_kv(args, fx: dict, seed: int) -> None:
    """Everything the seed made, in both copies (the seed copy has no voucher and no voucher audit row)."""
    forget(args, "DELETE FROM voucher_log",
           "DELETE FROM system_action_log WHERE entity_name = 'voucher_log'",
           f"DELETE FROM task_list WHERE id IN ('{fx['task_live']}', '{fx['task_gone']}')",
           f"DELETE FROM user_role_link WHERE id = '{fixed(seed, 'kv', 'role-assoc')}'")


def drop_dj(where: str):
    """An `after` hook removing the voucher Django alone made (`where`, and of two the one with the higher code)."""
    def after(args) -> None:
        sql(args.dj_db, f"DELETE FROM voucher_log WHERE {where} ORDER BY code DESC LIMIT 1")
    return after
