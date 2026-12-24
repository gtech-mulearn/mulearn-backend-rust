"""Wave 3 rules: the campus staff pages (`campus::college`, discovery B ops #1-#12, #14-#18).

Rust's answer is checked against the port's definitions, computed here from the Rust copy:
- the caller's college: the newest verified College link (owner default Q-B1, W3-CMP-18); without one, 404
  `CAMPUS_NOT_FOUND` on the home pages and 400 "User have no organization" on the others;
- staff pages refuse a caller who is not staff with 403 and Django's text, where Django answered 400 (owner
  default B-Q9, W3-CMP-17);
- members: verified College links to the college, active accounts, each once; active: an approved karma log
  in the last 30 days, its delta the change from the 30 days before (W3-CMP-10);
- the rank card: 1 + the colleges with members ahead on the cached totals, older first (W3-CMP-10);
- levels by `level_order`, members only (W3-ZD-4, W3-ZD-7); the week chart sums the members' approved karma
  per UTC day (W3-ZD-4); the lead is a member holding a verified, active Campus Lead link, by link id (W3-CMP-8);
- ranks: 1 + the members strictly ahead on (karma, later update, earlier creation) (W3-ZD-9); rows carry
  `user_id` and ties are broken by id (W3-CMP-3); the leaderboard hides the staff fields from other callers
  and ignores their filters (owner default B-Q3);
- `student-list/` answers 405 (W3-CMP-2).
Django's rows must hold the same people with the same values, but for the fields above.
"""

from __future__ import annotations

import collections
import datetime as dt
import json

from ..core import placeholders, sql
from .rules_regions import ok, page, path_query, wallets

C = "/api/v1/dashboard/campus/"
ACTIVE = "COALESCE(u.suspended_at, u.suspended_by) IS NULL"
HELD = "rl.verified = 1 AND rl.is_active = 1 AND rl.revoked_at IS NULL"
HOME = ("home-summary/", "member-funnel/", "circle-health/", "recent-activity/")
STAFF_FIELDS = ("join_date", "last_karma_gained", "graduation_year", "department", "is_alumni")
NOT_STAFF = "You do not have the required role to access this page."
SORT_SQL = {"full_name": "u.full_name", "muid": "u.muid", "karma": "w.karma"}
CLOCK_BACK_MINUTES = 0  # an offline replay of saved bodies sets the minutes since the run


def _general(res: dict) -> list | None:
    j = res["json"]
    return (j.get("message") or {}).get("general") if isinstance(j, dict) else None


def college(db: str, uid: str) -> str | None:
    rows = sql(db, """SELECT l.org_id FROM user_organization_link l JOIN organization o ON o.id = l.org_id
                      WHERE l.user_id = %s AND o.org_type = 'College' AND l.verified = 1
                      ORDER BY l.created_at DESC, l.id DESC LIMIT 1""", uid)
    return rows[0][0] if rows else None


def members(db: str, org: str) -> list[str]:
    return [r[0] for r in sql(db, f"""SELECT DISTINCT u.id FROM user_organization_link m
                                      JOIN organization mo ON mo.id = m.org_id JOIN `user` u ON u.id = m.user_id
                                      WHERE mo.id = %s AND mo.org_type = 'College' AND m.verified = 1 AND {ACTIVE}""", org)]


def _now() -> dt.datetime:
    return dt.datetime.now(dt.timezone.utc) - dt.timedelta(minutes=CLOCK_BACK_MINUTES)


def _ago(days: int) -> str:
    return (_now() - dt.timedelta(days=days)).strftime("%Y-%m-%d %H:%M:%S")


def active(db: str, ids: list[str], since: int = 30, until: int = 0) -> int:
    if not ids:
        return 0
    rows = sql(db, f"""SELECT COUNT(DISTINCT user_id) FROM karma_activity_log WHERE appraiser_approved = 1
                       AND created_at >= %s AND created_at < %s AND user_id IN ({placeholders(len(ids))})""",
               _ago(since), _ago(until) if until else "9999-12-31 00:00:00", *ids)
    return int(rows[0][0])


def earned(db: str, ids: list[str], since: int) -> int:
    if not ids:
        return 0
    rows = sql(db, f"""SELECT COALESCE(SUM(karma), 0) FROM karma_activity_log WHERE appraiser_approved = 1
                       AND created_at >= %s AND user_id IN ({placeholders(len(ids))})""", _ago(since), *ids)
    return int(rows[0][0])


def figures(db: str, ids: list[str], details: bool = False) -> dict:
    out = {"total_members": len(ids), "total_karma": sum(w[0] for w in wallets(db, ids).values()),
           "active_members": active(db, ids)}
    if details:
        out |= {"karma_last_7_days": earned(db, ids, 7), "karma_last_30_days": earned(db, ids, 30)}
    return out


def alumni(db: str, org: str, ids: list[str], flag: str) -> list[str]:
    """The members the `is_alumni` filter keeps: `true` (any case) the alumni, anything else the others."""
    want = "1" if flag.lower() == "true" else "0"
    rows = sql(db, f"""SELECT DISTINCT m.user_id FROM user_organization_link m WHERE m.org_id = %s AND m.verified = 1
                       AND m.is_alumni = %s AND m.user_id IN ({placeholders(len(ids))})""", org, want, *ids) if ids else []
    keep = {r[0] for r in rows}
    return [u for u in ids if u in keep]


def funnel(db: str, org: str, ids: list[str]) -> dict:
    """The member funnel: registered accounts, then members onboarded, active, at level 2 or more, leading
    one of the college's circles; each with its share of `registered`."""
    reg = int(sql(db, f"""SELECT COUNT(DISTINCT u.id) FROM user_organization_link r JOIN `user` u ON u.id = r.user_id
                          WHERE r.org_id = %s AND {ACTIVE}""", org)[0][0])
    marks = placeholders(len(ids)) if ids else "NULL"
    lvl2 = int(sql(db, f"""SELECT COUNT(DISTINCT ul.user_id) FROM user_lvl_link ul JOIN level lv ON lv.id = ul.level_id
                           WHERE lv.level_order >= 2 AND ul.user_id IN ({marks})""", *ids)[0][0])
    leads = int(sql(db, f"""SELECT COUNT(DISTINCT c.user_id) FROM user_circle_link c JOIN learning_circle lc ON lc.id = c.circle_id
                            WHERE lc.org_id = %s AND c.`lead` = 1 AND c.accepted = 1 AND c.user_id IN ({marks})""", org, *ids)[0][0])
    counts = [("registered", reg), ("onboarded", len(ids)), ("active", active(db, ids)), ("level_2_plus", lvl2),
              ("circle_lead", leads)]
    return {"max": reg, "stages": [(k, n, round(n * 100 / reg, 2) if reg else 0) for k, n in counts]}


def _funnel_fits(got: dict, want: dict) -> bool:
    mine = [(s["key"], s["count"], s["percentage"]) for s in got["stages"]]
    return got["max"] == want["max"] and mine == want["stages"]


def college_rank(db: str, org: str) -> int | None:
    row = sql(db, """SELECT o.cached_member_count, (SELECT COUNT(*) FROM organization a WHERE a.org_type = 'College'
                     AND a.cached_member_count > 0 AND (a.cached_total_karma > o.cached_total_karma
                     OR (a.cached_total_karma = o.cached_total_karma AND a.created_at < o.created_at)))
                     FROM organization o WHERE o.id = %s""", org)[0]
    return None if int(row[0]) == 0 else int(row[1]) + 1


def lead(db: str, ids: list[str]) -> str | None:
    if not ids:
        return None
    rows = sql(db, f"""SELECT rl.user_id FROM user_role_link rl JOIN role r ON r.id = rl.role_id
                       WHERE r.title = 'Campus Lead' AND {HELD} AND rl.user_id IN ({placeholders(len(ids))})
                       ORDER BY rl.id LIMIT 1""", *ids)
    return rows[0][0] if rows else None


def levels(db: str, ids: list[str]) -> list[dict]:
    if not ids:
        return []
    rows = sql(db, f"""SELECT lv.level_order, COUNT(DISTINCT ul.user_id) FROM user_lvl_link ul
                       JOIN level lv ON lv.id = ul.level_id WHERE ul.user_id IN ({placeholders(len(ids))})
                       GROUP BY lv.level_order ORDER BY lv.level_order""", *ids)
    return [{"students": int(n), "level": int(o)} for o, n in rows]


def week(db: str, ids: list[str]) -> dict[str, int]:
    today = _now().date()
    days = {str(today - dt.timedelta(days=i)): 0 for i in range(7)}
    if ids:
        for day, karma in sql(db, f"""SELECT DATE(created_at), SUM(karma) FROM karma_activity_log
                                      WHERE appraiser_approved = 1 AND created_at >= %s
                                      AND user_id IN ({placeholders(len(ids))}) GROUP BY DATE(created_at)""",
                              f"{today - dt.timedelta(days=6)} 00:00:00", *ids):
            if day in days:
                days[day] = int(karma)
    return days


def ranks(db: str, ids: list[str]) -> dict[str, int | None]:
    board = wallets(db, ids)
    out = {}
    for uid in ids:
        mine = board.get(uid)
        out[uid] = None if mine is None else 1 + sum(
            1 for k, u, c in board.values() if k > mine[0] or (k == mine[0] and (u > mine[1] or (u == mine[1] and c < mine[2]))))
    return out


def _canon(row: dict, drop: tuple) -> str:
    return json.dumps({k: v for k, v in row.items() if k not in drop}, sort_keys=True, default=str)


def _ordered(db: str, rows: list[dict], sort: str, rank: dict) -> bool:
    """The page in its sort's order, ties by id (MySQL orders the text columns, as its collation does)."""
    ids = [r["user_id"] for r in rows]
    col = SORT_SQL.get(sort.lstrip("-"))
    if col:
        order = f"{col} {'DESC' if sort.startswith('-') else 'ASC'}, u.id"
        want = [r[0] for r in sql(db, f"""SELECT u.id FROM `user` u LEFT JOIN wallet w ON w.user_id = u.id
                                          WHERE u.id IN ({placeholders(len(ids))}) ORDER BY {order}""", *ids)] if ids else []
        return ids == want
    if sort == "leaderboard":
        return ids == sorted(ids, key=lambda u: (rank[u] is None, rank[u] or 0, u))
    return ids == sorted(ids)


def _rows_fit(db: str, req: dict, dj_page: dict, rs_page: dict, org: str, ids: list[str], board: bool) -> bool:
    _, q = path_query(req)
    sort = "leaderboard" if board else (q.get("sortBy") or "")
    if not board and "is_alumni" in q:
        ids = alumni(db, org, ids, q["is_alumni"])  # the student list ranks within its filter, as Django did
    rank = ranks(db, ids)
    rows = rs_page["data"]
    if any(r.get("user_id") not in rank or r["rank"] != rank[r["user_id"]] for r in rows):
        return False
    if rows:
        known = {u: (n, m, None if k == "NULL" else int(k)) for u, n, m, k in sql(
            db, f"""SELECT u.id, u.full_name, u.muid, IFNULL(w.karma, 'NULL') FROM `user` u LEFT JOIN wallet w
                    ON w.user_id = u.id WHERE u.id IN ({placeholders(len(rows))})""", *[r["user_id"] for r in rows])}
        if any(known.get(r["user_id"]) != (r["full_name"], r["muid"], r["karma"]) for r in rows):
            return False
    if not _ordered(db, rows, sort, rank):
        return False
    if board:
        if any(r[k] is not None for r in rows for k in STAFF_FIELDS):
            return False
        chunk, pag = page(sorted(ids, key=lambda u: (rank[u] is None, rank[u] or 0, u)), q)
        if [r["user_id"] for r in rows] != chunk or rs_page["pagination"] != pag:
            return False
        drop = ("rank", "user_id", *STAFF_FIELDS) + (("lc_count",) if all(r.get("lc_count") == 0 for r in dj_page["data"]) else ())
        if q.get("is_alumni") or sort == "leaderboard":
            return True  # Django ordered and filtered by its own fields: the page holds other people
    else:
        if rs_page["pagination"] != dj_page["pagination"]:
            return False
        drop = ("rank", "user_id")
    a = collections.Counter(_canon(r, drop) for r in dj_page["data"])
    b = collections.Counter(_canon(r, drop) for r in rows)
    if a == b:
        return True
    if sort.lstrip("-") != "karma":
        return False
    edge = {_canon({"k": r.get("karma")}, ()) for r in (rows[:1] + rows[-1:])}
    odd = list((a - b).elements()) + list((b - a).elements())
    return all(_canon({"k": json.loads(x).get("karma")}, ()) in edge for x in odd)


def r_campus(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("c:"):
        return None
    db, fx = ctx["args"].rs_db, req["meta"]["fx"]
    path, q = path_query(req)
    tail, uid = path.split(C, 1)[1], req["meta"]["user"]
    if tail == "student-list/":
        return "W3-CMP-2: no method" if dj["status"] == 500 and rs["status"] == 405 else None
    if fx["decoy"] and uid == fx["decoy"][0]:
        if college(db, uid) is not None or dj["status"] != 200:
            return None
        if tail in HOME:
            fine = rs["status"] == 404 and _general(rs) == ["User is not linked to a campus"] and rs["json"]["message"].get("error_code") == "CAMPUS_NOT_FOUND"
        else:
            fine = rs["status"] == 400 and _general(rs) == ["User have no organization"]
        return "Q-B1, W3-CMP-18: no verified college" if fine else None
    if dj["status"] == 400 and rs["status"] == 403:
        only = {d["path"] for d in diffs} <= {".status", ".statusCode"}
        staff = sql(db, """SELECT COUNT(*) FROM user_role_link rl JOIN role r ON r.id = rl.role_id
                           WHERE rl.user_id = %s AND r.title NOT IN ('Student', 'Mulearner')""", uid)[0][0]
        return "B-Q9, W3-CMP-17: not staff" if only and int(staff) == 0 and _general(rs) == [NOT_STAFF] else None
    got, theirs = ok(rs), ok(dj)
    if got is None or theirs is None:
        return None
    org = tail.split("/", 1)[0] if tail.split("/", 1)[0] not in ("home-summary", "member-funnel", "campus-details",
                                                                  "student-level", "weekly-karma", "student-details") else None
    if tail.startswith(("student-level/", "weekly-karma/")) and tail.count("/") == 2:
        org = tail.split("/")[1]
    org = org or college(db, uid)
    ids = members(db, org)
    paths = {d["path"] for d in diffs}
    if tail in ("home-summary/", "member-funnel/"):
        fine = _funnel_fits(got["member_funnel"] if tail == "home-summary/" else got, funnel(db, org, ids))
        if tail == "home-summary/":
            cards = {c["key"]: c for c in got["stat_cards"]}
            now, f = active(db, ids), figures(db, ids)
            fine = fine and (cards["active_members"]["value"], cards["active_members"]["delta"]) == (now, now - active(db, ids, 60, 30))
            fine = fine and (cards["total_karma"]["value"], cards["total_karma"]["delta"]) == (f["total_karma"], earned(db, ids, 30))
            fine = fine and cards["rank"]["value"] == college_rank(db, org)
            fine = fine and {d["path"].split("[", 1)[0] for d in diffs} <= {".response.stat_cards", ".response.member_funnel.stages", ".response.member_funnel.max"}
        else:
            fine = fine and {d["path"].split("[", 1)[0] for d in diffs} <= {".response.stages", ".response.max"}
        return "W3-CMP-10: members once, active over 30 days, the rank card" if fine else None
    if tail == "campus-details/" or (org and tail == f"{org}/"):
        f = figures(db, ids, details=tail == "campus-details/")
        fine = all(got[k] == v for k, v in f.items())
        allowed = {f".response.{k}" for k in f}
        if tail != "campus-details/":
            fine = fine and (got.get("campus_lead") or {}).get("user_id") == lead(db, ids)
            allowed.add(".response.campus_lead")
        return "W3-CMP-8, W3-CMP-10: members once, active over 30 days, the lead among members" if fine and {d["path"] for d in diffs} <= allowed else None
    if tail.startswith("student-level/"):
        return "W3-ZD-4, W3-ZD-7: members by level_order" if got == levels(db, ids) else None
    if tail.startswith("weekly-karma/"):
        want = week(db, ids)
        fine = {k: v for k, v in got.items() if k != "college_name"} == want and got.get("college_name") == theirs.get("college_name")
        return "W3-ZD-4: the members' approved karma per day" if fine else None
    if tail.startswith("student-details/") and not tail.endswith("csv/"):
        return "W3-ZD-9, W3-CMP-3: member ranks, user_id, ties by id" if _rows_fit(db, req, theirs, got, org, ids, False) else None
    if "/leaderboard/" in tail:
        return "W3-ZD-9, W3-CMP-3, B-Q3: member ranks, staff fields hidden" if _rows_fit(db, req, theirs, got, org, ids, True) else None
    return None


def r_campus_csv(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("c:") or not req["path"].endswith("student-details/csv/"):
        return None
    a, b = dj["json"].get("<csv>"), rs["json"].get("<csv>")
    if dj["status"] != 200 or rs["status"] != 200 or not a or not b or a[0] != b[0]:
        return None
    db, uid = ctx["args"].rs_db, req["meta"]["user"]
    ids = members(db, college(db, uid))
    by_muid = dict(sql(db, f"SELECT muid, id FROM `user` WHERE id IN ({placeholders(len(ids))})", *ids)) if ids else {}
    rank = ranks(db, ids)
    col = b[0].index("rank")
    if any(r[1] not in by_muid or r[col] != ("" if rank[by_muid[r[1]]] is None else str(rank[by_muid[r[1]]])) for r in b[1:]):
        return None
    strip = lambda rows: collections.Counter(tuple(c for i, c in enumerate(r) if i != col) for r in rows)  # noqa: E731
    return "W3-ZD-9, owner default: member ranks in the export" if strip(a[1:]) == strip(b[1:]) else None


RULES = [("W3-CMP", r_campus), ("W3-CMP-csv", r_campus_csv)]
