"""Wave 3 rules: campus activity reads (`campus::activity`, requests `cs:`).

Each page is checked against the Rust copy by an independent query: the college's members are active accounts
with a verified link to it, each once (W3-CMP-9). A group's count is its distinct active learners among them;
a group's or a circle's member list is paged by its sort, then the user id; the karma trend sums their approved
logs per UTC day; the tag distribution leaves drafts out (W3-CMP-17). Rows Django also listed must match it
field for field (the group count apart), and Django's counts may only be larger, since it counted links. A
learner of another college gets 403 where Django said 400 (owner default B-Q9), and a date `events/` cannot
read is DRF's 400 where Django failed with a 500 (W3-CMP-25).
"""

from __future__ import annotations

import collections
import datetime as dt
import json

from ..core import placeholders, sql
from . import rules_campus
from .campus_reads import C
from .rules_campus import NOT_STAFF, _general, members
from .rules_regions import ok, path_query

BAD_DATE = "Date has wrong format. Use one of these formats instead: YYYY-MM-DD."
PER_PAGE = 10
WINDOW_SLACK = dt.timedelta(minutes=20)  # the trend's window starts when Rust answered, a little before the check

PERSON = """SELECT u.id, u.full_name, u.muid, CAST(COALESCE(w.karma, 0) AS SIGNED), lv.name FROM `user` u
    LEFT JOIN wallet w ON w.user_id = u.id LEFT JOIN user_lvl_link ul ON ul.user_id = u.id
    LEFT JOIN level lv ON lv.id = ul.level_id WHERE u.id IN ({ids}) AND (u.full_name LIKE %s OR u.muid LIKE %s)
    ORDER BY {order}, u.id LIMIT {limit} OFFSET {offset}"""
LEARNERS = """SELECT DISTINCT l.user_id FROM user_ig_link l WHERE l.ig_id = %s AND l.is_active = 1
    AND l.assignment_type = 'LEARNER'"""
ACCEPTED = """SELECT DISTINCT ucl.user_id FROM user_circle_link ucl JOIN learning_circle c ON c.id = ucl.circle_id
    WHERE ucl.circle_id = %s AND c.org_id = %s AND ucl.accepted = 1"""
GROUPS = """SELECT ig.id, ig.name, ig.code, c.n FROM (SELECT l.ig_id, COUNT(DISTINCT l.user_id) AS n
    FROM user_ig_link l WHERE l.is_active = 1 AND l.assignment_type = 'LEARNER' AND l.user_id IN ({ids})
    GROUP BY l.ig_id) c JOIN interest_group ig ON ig.id = c.ig_id WHERE (ig.name LIKE %s OR ig.code LIKE %s)
    ORDER BY {order}, ig.id LIMIT {limit} OFFSET {offset}"""
TAGS = """SELECT CAST(e.tags AS CHAR) FROM events e WHERE e.deleted_at IS NULL AND e.scope IN ('campus', 'campus_ig')
    AND e.scope_org_id = %s AND e.status <> 'draft' ORDER BY e.id"""
TREND = """SELECT DATE(created_at), CAST(SUM(karma) AS SIGNED) FROM karma_activity_log WHERE appraiser_approved = 1
    AND created_at >= %s AND user_id IN ({ids}) GROUP BY DATE(created_at)"""

PEOPLE_SORT = {"full_name": "u.full_name", "karma": "w.karma"}
GROUP_SORT = {"name": "ig.name", "member_count": "c.n"}


def _order(q: dict, keys: dict, default: str) -> str:
    key = q.get("sortBy", "")
    col = keys.get(key.lstrip("-"))
    return f"{col} {'DESC' if key.startswith('-') else 'ASC'}" if col else default


def _window(q: dict) -> tuple[int, int]:
    size = int(q["perPage"]) if q.get("perPage", "").isdigit() and int(q["perPage"]) > 0 else PER_PAGE
    index = int(q["pageIndex"]) if q.get("pageIndex", "").isdigit() and int(q["pageIndex"]) > 0 else 1
    return size, (index - 1) * size


def _ids(db: str, query: str, *args: str) -> list[str]:
    return [r[0] for r in sql(db, query, *args)]


def people(db: str, ids: list[str], q: dict) -> list[list[str]]:
    """The page of `ids` a member list answers for `q`, as strings (NULL for a missing level)."""
    if not ids:
        return []
    limit, offset = _window(q)
    like = f"%{q.get('search', '').strip()}%"
    query = PERSON.format(ids=placeholders(len(ids)), order=_order(q, PEOPLE_SORT, "u.id"), limit=limit, offset=offset)
    return sql(db, query, *ids, like, like)


def groups(db: str, ids: list[str], q: dict) -> list[list[str]]:
    """The page of groups the members `ids` learn in, with their distinct learner counts."""
    if not ids:
        return []
    limit, offset = _window(q)
    like = f"%{q.get('search', '').strip()}%"
    query = GROUPS.format(ids=placeholders(len(ids)), order=_order(q, GROUP_SORT, "ig.id"), limit=limit, offset=offset)
    return sql(db, query, *ids, like, like)


def distribution(db: str, org: str) -> list[list]:
    """Tags of the college's live, non-draft events, most used first, ties in first-seen order."""
    counts: collections.Counter = collections.Counter()
    for (text,) in sql(db, TAGS, org):
        try:
            tags = json.loads(text) if text != "NULL" else None
        except ValueError:
            tags = None
        if isinstance(tags, list):
            counts.update(t for t in tags if isinstance(t, str))
    return [[tag, n] for tag, n in counts.most_common()]


def trend_days(q: dict) -> int:
    raw = q.get("days")
    try:
        n = int(raw.strip()) if raw is not None else 7
    except ValueError:
        return 7
    return min(max(n, 1), 365)


def trend(db: str, ids: list[str], since: dt.datetime) -> dict[str, int]:
    if not ids:
        return {}
    rows = sql(db, TREND.format(ids=placeholders(len(ids))), since.strftime("%Y-%m-%d %H:%M:%S"), *ids)
    return {day: int(total) for day, total in rows}


def _person(r: dict) -> list[str]:
    return [r["user_id"], r["full_name"], r["muid"], str(r["karma"]), "NULL" if r["level"] is None else r["level"]]


def _same_overlap(rows: list, theirs: list, key: str, skip: tuple = ()) -> bool:
    dj = {r[key]: r for r in theirs}
    trim = lambda r: {k: v for k, v in r.items() if k not in skip}  # noqa: E731
    return all(trim(r) == trim(dj[r[key]]) for r in rows if r[key] in dj)


def _members(db: str, fx: dict, tail: str, q: dict, got: dict, theirs: dict) -> str | None:
    if tail.startswith("igs/"):
        ids = sorted(set(members(db, fx["org"])) & set(_ids(db, LEARNERS, fx["ig"])))
    else:
        ids = _ids(db, ACCEPTED, fx["circle"], fx["org"])
    rows = got.get("data", [])
    if [_person(r) for r in rows] != people(db, ids, q) or not _same_overlap(rows, theirs.get("data", []), "user_id"):
        return None
    return "W3-CMP-9: each member once, paged by the sort, then the user id"


def _groups(db: str, fx: dict, q: dict, got: dict, theirs: dict) -> str | None:
    rows = got.get("data", [])
    mine = [[r["id"], r["name"], r["code"], str(r["campus_member_count"])] for r in rows]
    if mine != groups(db, members(db, fx["org"]), q):
        return None
    dj = {r["id"]: r for r in theirs.get("data", [])}
    if any(r["id"] in dj and r["campus_member_count"] > dj[r["id"]]["campus_member_count"] for r in rows):
        return None
    if not _same_overlap(rows, list(dj.values()), "id", ("campus_member_count",)):
        return None
    return "W3-CMP-9: groups count each member once, over verified links of active accounts"


def _distribution(db: str, fx: dict, got: dict, theirs: dict) -> str | None:
    mine = [[r["tag"], r["event_count"]] for r in got.get("data", [])]
    if mine != distribution(db, fx["org"]):
        return None
    dj = {r["tag"]: r["event_count"] for r in theirs.get("data", [])}
    return "W3-CMP-17: drafts left out, as the list does" if all(dj.get(t, 0) >= n for t, n in mine) else None


def _trend(db: str, fx: dict, q: dict, got: list, theirs: list) -> str | None:
    ids = members(db, fx["org"])
    late = rules_campus._now().replace(tzinfo=None) - dt.timedelta(days=trend_days(q))
    hi, lo = trend(db, ids, late - WINDOW_SLACK), trend(db, ids, late)
    mine = {r["date"]: r["total_karma"] for r in got}
    dj = {r["date"]: r["total_karma"] for r in theirs}
    if [r["date"] for r in got] != sorted(mine) or not set(lo) <= set(mine) <= set(hi):
        return None
    if any(not lo.get(d, 0) <= n <= hi[d] or n > dj.get(d, 0) for d, n in mine.items()):
        return None
    return "W3-CMP-9: each member's karma once, over verified links of active accounts"


def r_campus_more(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("cs:"):
        return None
    db, fx = ctx["args"].rs_db, req["meta"]["fx"]
    path, q = path_query(req)
    tail = path.split(C + "/", 1)[1]
    if dj["status"] == 400 and rs["status"] == 403 and req["meta"]["user"] == fx["learner"][0]:
        only = {d["path"] for d in diffs} <= {".status", ".statusCode"}
        return "B-Q9, W3-CMP-17: not staff" if only and _general(rs) == [NOT_STAFF] else None
    if tail == "events/" and ("date_from" in q or "date_to" in q) and dj["status"] == 500 and rs["status"] == 400:
        return "W3-CMP-25: an unreadable date is DRF's 400" if _general(rs) == [BAD_DATE] else None
    got, theirs = ok(rs), ok(dj)
    if got is None or theirs is None:
        return None
    if tail.endswith("/members/") and (fx["ig"] if tail.startswith("igs/") else fx["circle"]):
        return _members(db, fx, tail, q, got, theirs)
    if tail == "igs/":
        return _groups(db, fx, q, got, theirs)
    if tail == "events/distribution/":
        return _distribution(db, fx, got, theirs)
    if tail == "analytics/karma-trend/":
        return _trend(db, fx, q, got, theirs)
    return None


RULES = [("W3-CMP-activity", r_campus_more)]
