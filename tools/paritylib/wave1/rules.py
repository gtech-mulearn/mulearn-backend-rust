"""Wave 1 rules: each explains one intended difference (a W1 bug fixed in Rust) after checking the
data behind it. Event and calendar rules are in `rules_cal`; the write rules in `rules_writes`.
"""

from __future__ import annotations

import urllib.parse

from ..core import canon, norm, only_paths, placeholders, sql
from . import rules_cal, rules_writes
from .oracle import (column, db, ids, is_error, ok, page_of, query_of, reordered, response,
                     same_rows)


def page_sql(req: dict, default_per: int = 10) -> str:
    q = query_of(req)
    per = int(q.get("perPage", default_per))
    index = max(int(q.get("pageIndex", 1)), 1)
    return f" LIMIT {per} OFFSET {per * (index - 1)}"


def r_b34_private(req, dj, rs, diffs, ctx):
    user = req["meta"].get("user")
    if req["name"] != "external-user" or not user or dj["status"] != 403:
        return None
    public = column("SELECT is_public FROM user_settings WHERE user_id = %s", ctx, user)
    if public != ["1"] and is_error(rs, 404, "User not found", 400):
        return "private profile answered as a missing one (ADR 0033)"
    return None


TOP100 = """SELECT k.user_id, CAST(SUM(k.karma) AS SIGNED) FROM karma_activity_log k JOIN task_list t ON t.id = k.task_id
            WHERE t.event = 'TOP100' AND k.appraiser_approved = 1 AND k.user_id IN (
                SELECT p.user_id FROM karma_activity_log p JOIN task_list pt ON pt.id = p.task_id
                WHERE pt.hashtag = '#thc-realworld-problem-proposal' AND p.appraiser_approved = 1)
            GROUP BY k.user_id ORDER BY 2 DESC, MAX(k.created_at), k.user_id"""


def r_b18_top100(req, dj, rs, diffs, ctx):
    if req["name"] != "top100" or dj["status"] != 500 or rs["status"] != 200:
        return None
    want = [[u, float(k)] for u, k in sql(db(ctx), TOP100)]
    got = [[r["id"], r["total_karma"]] for r in response(rs)]
    return f"Django 500 (ONLY_FULL_GROUP_BY); Rust lists {len(got)} recomputed rows" if want and got == want else None


LISTS = {
    "public-states": [("states", "SELECT id FROM state WHERE country_id = %s ORDER BY name, id", "country_id")],
    "public-districts": [("districts", "SELECT d.id FROM district d JOIN zone z ON z.id = d.zone_id "
                                       "WHERE z.state_id = %s ORDER BY d.name, d.id", "state_id")],
    "public-colleges": [("colleges", "SELECT id FROM organization WHERE org_type = 'College' AND district_id = %s "
                                     "ORDER BY title, id", "district_id"),
                        ("departments", "SELECT id FROM department ORDER BY title, id", None)],
}
LISTS["public-colleges:missing"] = LISTS["public-colleges"]


def r_b16_lists(req, dj, rs, diffs, ctx):
    parts = LISTS.get(req["name"])
    if not parts or not ok(dj, rs):
        return None
    q = query_of(req)
    for key, query, param in parts:
        a, b = response(dj)[key], response(rs)[key]
        if param and param not in q:
            if a or b:
                return None
            continue
        if not reordered(a, b, column(query, ctx, *([q[param]] if param else []))):
            return None
    return "same rows, ordered by name then id"


IGS = "SELECT {} FROM interest_group WHERE status = 'active' ORDER BY name, id"


def unordered(v):
    """Inner lists compared as sets of rows (W1-B40: Django gave them no order)."""
    if isinstance(v, dict):
        return {k: unordered(x) for k, x in v.items()}
    if isinstance(v, list):
        return sorted((unordered(x) for x in v), key=canon)
    return v


def r_b37_igs(req, dj, rs, diffs, ctx):
    if not ok(dj, rs):
        return None
    if req["name"] == "list-ig":
        a, b = response(dj), response(rs)
        names = [r["name"] for r in b]
        return "same groups, by name then id" if names == column(IGS.format("name"), ctx) and same_rows(a, b) else None
    if req["name"] == "ig-list":
        a, b = response(dj)["interestGroups"], response(rs)["interestGroups"]
        if ids(b) != column(IGS.format("id"), ctx) or len(a) != len(b):
            return None
        by = {r["id"]: canon(unordered(norm(r))) for r in a}
        if all(by.get(r["id"]) == canon(unordered(norm(r))) for r in b):
            return "same groups by name then id; inner lists ordered (W1-B40)"
    return None


def r_b21_colleges(req, dj, rs, diffs, ctx):
    sort = query_of(req).get("sortBy")
    if not req["name"].startswith("colleges?") or sort not in ("org", "-org") or not ok(dj, rs):
        return None
    way = "DESC" if sort.startswith("-") else "ASC"
    want = column(f"SELECT c.id FROM college c JOIN organization o ON o.id = c.org_id ORDER BY o.title {way}, c.id"
                  + page_sql(req), ctx)
    a, b = response(dj), response(rs)
    if a["pagination"] == b["pagination"] and page_of(a["data"], b["data"], want):
        return f"sortBy={sort} sorts by the college name, then id"
    return None


def r_b14_career(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("career:") or "sortBy" in req["path"] or "search" in req["path"] or not ok(dj, rs):
        return None
    cmp = ">=" if "ongoing" in req["path"] else "<"
    want = column(f"SELECT id FROM hiring WHERE lastdate {cmp} UTC_DATE() ORDER BY posted_date DESC, id" + page_sql(req),
                  ctx)
    a, b = response(dj), response(rs)
    if a["pagination"] == b["pagination"] and page_of(a["data"], b["data"], want):
        return "posted date ties broken on the id"
    return None


JOBS = """FROM company_jobs j JOIN company c ON c.id = j.company_id
          WHERE j.status = 'Active' AND j.is_deleted = 0 AND c.status = 'verified'"""
FRESH = " AND (j.expires_at IS NULL OR j.expires_at >= UTC_TIMESTAMP())"


def r_b12_jobs(req, dj, rs, diffs, ctx):
    q = query_of(req)
    if not req["name"].startswith("jobs") or "search" in q or q.get("sortBy", "-created_at") != "-created_at" \
            or not ok(dj, rs) or not only_paths(diffs, ".response.data", ".response.pagination"):
        return None
    want = column(f"SELECT j.id {JOBS}{FRESH} ORDER BY j.created_at DESC, j.id" + page_sql(req), ctx)
    expired = int(column(f"SELECT COUNT(*) {JOBS} AND j.expires_at < UTC_TIMESTAMP()", ctx)[0])
    a, b = response(dj), response(rs)
    if a["pagination"]["count"] - b["pagination"]["count"] != expired or not page_of(a["data"], b["data"], want):
        return None
    return f"{expired} expired posting(s) left out (W1-B12); newest first, then id (W1-B41)"


def current_igs(ctx: dict, users: list[str]) -> dict[str, list[str]]:
    out: dict[str, list[str]] = {u: [] for u in users}
    if users:
        for u, name in sql(db(ctx), f"""SELECT l.user_id, ig.name FROM user_ig_link l JOIN interest_group ig ON ig.id = l.ig_id
                                       WHERE l.user_id IN ({placeholders(len(users))}) AND l.is_active = 1
                                       ORDER BY l.id""", *users):
            out[u].append(name)
    return out


BEKEN = """SELECT u.id FROM `user` u LEFT JOIN wallet w ON w.user_id = u.id
           WHERE u.suspended_at IS NULL AND u.suspended_by IS NULL AND NOT EXISTS (
               SELECT 1 FROM user_role_link l JOIN role r ON r.id = l.role_id
               WHERE l.user_id = u.id AND r.title IN ('Mentor', 'Enabler'))
           ORDER BY w.karma DESC, u.id LIMIT 100"""


def strip(rows: list, key: str) -> list:
    return [{k: v for k, v in r.items() if k != key} for r in rows]


IG_TOP = """SELECT k.user_id FROM karma_activity_log k JOIN task_list t ON t.id = k.task_id
            JOIN interest_group ig ON ig.id = t.ig_id WHERE ig.name IN ({}) AND k.appraiser_approved = 1
            GROUP BY k.user_id ORDER BY SUM(k.karma) DESC, k.user_id LIMIT 100"""


def before_cut(rows: list, score: str, cap: int = 100) -> list:
    """The rows above the last tie group when the list is full: that group may be cut by the cap,
    and Django, with no tiebreak, kept other members of it."""
    if len(rows) < cap:
        return rows
    last = rows[-1][score]
    return [r for r in rows if r[score] != last]


def r_b42_card(req, dj, rs, diffs, ctx):
    """The external card lists the groups the user is in now (W1-B42), by link id; Django listed every link,
    in the order the index gave."""
    user = req["meta"].get("user")
    if req["name"] != "external-user" or not user or not ok(dj, rs):
        return None
    if not only_paths(diffs, ".response.interest_groups"):
        return None
    want = column("SELECT ig_id FROM user_ig_link WHERE user_id = %s AND is_active = 1 ORDER BY id", ctx, user)
    theirs, mine = response(dj)["interest_groups"], response(rs)["interest_groups"]
    if ids(mine) == want and same_rows([g for g in theirs if g["id"] in set(want)], mine):
        return f"current groups only ({len(theirs) - len(mine)} left out), by link id"
    return None


def r_b42_boards(req, dj, rs, diffs, ctx):
    """Boards list only the groups a user is in now; ties end on the user id (W1-B17)."""
    if not ok(dj, rs):
        return None
    a, b = response(dj), response(rs)
    if req["name"] == "beken-top100":
        users, key, score = column(BEKEN, ctx), "interest_groups", "karma"
        names = [[n, int(k) if k != "NULL" else None] for n, k in sql(db(ctx), f"""
            SELECT u.full_name, w.karma FROM ({BEKEN}) o JOIN `user` u ON u.id = o.id
            LEFT JOIN wallet w ON w.user_id = u.id ORDER BY w.karma DESC, u.id""")]
        if [[r["full_name"], r["karma"]] for r in b] != names:
            return None
    elif req["name"].startswith("ig-top100"):
        groups = [urllib.parse.unquote(v) for k, v in
                  (p.partition("=")[::2] for p in req["path"].partition("?")[2].split("&")) if k == "ig_name"]
        users, key, score = column(IG_TOP.format(placeholders(len(groups))), ctx, *groups), "igs", "ig_karma"
        if [r["userid"] for r in b] != users:
            return None
    else:
        return None
    if len(users) != len(b) or not same_rows(strip(before_cut(a, score), key), strip(before_cut(b, score), key)):
        return None
    now = current_igs(ctx, users)
    if any(sorted(r[key]) != sorted(now[u]) for u, r in zip(users, b)):
        return None
    left = sum(len(x[key]) for x in a) - sum(len(x[key]) for x in b)
    return f"{left} group(s) the users have left dropped; same rows otherwise"


def campus_org(req: dict, ctx: dict) -> str | None:
    code = req["path"].rstrip("/").rsplit("/", 1)[1]
    found = column("SELECT id FROM organization WHERE code = %s AND org_type = 'College' ORDER BY id LIMIT 1", ctx, code)
    return found[0] if found else None


MEMBERS = "SELECT user_id FROM user_organization_link WHERE org_id = %s AND verified = 1"


def campus_checks(a: dict, b: dict, org: str, ctx: dict) -> dict:
    """Section -> whether Rust's section is what the documented rule gives."""
    def social():
        want = column("SELECT id FROM campus_social_link WHERE org_id = %s ORDER BY created_at, id", ctx, org)
        return reordered(a["campus_details"]["social_links"], b["campus_details"]["social_links"], want)

    def learners():
        want = column(f"""SELECT u.muid FROM wallet w JOIN `user` u ON u.id = w.user_id WHERE w.user_id IN ({MEMBERS})
                          ORDER BY w.karma DESC, w.created_at, w.user_id LIMIT 20""", ctx, org)
        return page_of(a["top_learners"], b["top_learners"], want, "muid")

    def igs():
        want = [{"ig_name": n, "ig_code": c, "members": int(m), "total_karma": int(k) if k != "NULL" else None}
                for n, c, m, k in sql(db(ctx), f"""
                    SELECT ig.name, ig.code, COUNT(*), CAST(SUM(w.karma) AS SIGNED)
                    FROM (SELECT DISTINCT ig_id, user_id FROM user_ig_link WHERE is_active = 1
                          AND user_id IN ({MEMBERS})) m
                    JOIN interest_group ig ON ig.id = m.ig_id LEFT JOIN wallet w ON w.user_id = m.user_id
                    GROUP BY ig.id ORDER BY 3 DESC, ig.name, ig.id""", org)]
        return canon(norm(b["ig_details"])) == canon(want) and len(a["ig_details"]) >= len(want)

    def chapters():
        want = column("SELECT id FROM campus_ig_chapter WHERE org_id = %s AND is_active = 1 ORDER BY created_at, id",
                      ctx, org)
        key = "active_ig_chapters"
        return reordered(a["campus_details"][key], b["campus_details"][key], want, "ig_chapter_id")

    def lead():
        want = column(f"""SELECT u.muid FROM user_role_link l JOIN role r ON r.id = l.role_id
                          JOIN `user` u ON u.id = l.user_id
                          WHERE l.user_id IN ({MEMBERS}) AND l.is_active = 1 AND r.title = 'Campus Lead'
                          ORDER BY l.id LIMIT 1""", ctx, org)
        return (b["campus_details"]["campus_lead"] or {}).get("muid") == (want[0] if want else None)

    def execom():
        # Active execom role links (W1-B45), by link id; Django's list has no order (it follows the index).
        want = column(f"""SELECT l.id FROM user_role_link l JOIN role r ON r.id = l.role_id
                          WHERE l.user_id IN ({MEMBERS}) AND l.is_active = 1 AND r.is_execom_role = 1
                          ORDER BY l.id""", ctx, org)
        mine, theirs = b["campus_details"]["execom"], a["campus_details"]["execom"]
        return ids(mine) == want and same_rows([r for r in theirs if r["id"] in set(want)], mine)

    def circles():
        # Most members first, then title, then id (W1-B44); Django's ties fell in the order the index gave.
        want = column("""SELECT lc.title FROM learning_circle lc WHERE lc.org_id = %s ORDER BY
                          (SELECT COUNT(*) FROM user_circle_link u WHERE u.circle_id = lc.id AND u.accepted = 1) DESC,
                          lc.title, lc.id""", ctx, org)
        return reordered(a["lc_details"], b["lc_details"], want, "title")

    return {".response.campus_details.social_links": social, ".response.top_learners": learners,
            ".response.lc_details": circles,
            ".response.ig_details": igs, ".response.campus_details.active_ig_chapters": chapters,
            ".response.campus_details.campus_lead": lead, ".response.campus_details.execom": execom}


def r_campus(req, dj, rs, diffs, ctx):
    """The campus page: social links oldest first (W1-B44), learner ties on wallet age then id (W1-B17),
    group counts of current members, each once (W1-B42), no revoked Campus Lead (W1-B45)."""
    if not req["name"].startswith("campus") or not ok(dj, rs):
        return None
    org = campus_org(req, ctx)
    if not org:
        return None
    checks = campus_checks(response(dj), response(rs), org, ctx)
    if not all(any(d["path"].startswith(p) for p in checks) for d in diffs):
        return None
    touched = {p for p in checks if any(d["path"].startswith(p) for d in diffs)}
    if all(checks[p]() for p in touched):
        return "campus sections: " + ", ".join(p.rsplit(".", 1)[1] for p in sorted(touched))
    return None


RULES = [("W1-B34", r_b34_private), ("W1-B18", r_b18_top100), ("W1-B16", r_b16_lists), ("W1-B37", r_b37_igs),
         ("W1-B21", r_b21_colleges), ("W1-B14", r_b14_career), ("W1-B12", r_b12_jobs), ("W1-B42", r_b42_boards), ("W1-B42", r_b42_card),
         ("W1-B44", r_campus)] + rules_cal.RULES + rules_writes.RULES
