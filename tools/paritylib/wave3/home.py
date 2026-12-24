"""Wave 3, the learner home (`profile::home`) and the public enablers list (`site`): reads only.

Readers: the active learner with the most approved karma logs (offset by seed), one with none, an
Enabler, and the anonymous caller (refused on home, served on the public list).
"""

from __future__ import annotations

from ..core import mint, sql

H, P = "/api/v1/dashboard/home/learner", "/api/v1/public/enablers"
ACTIVE = "COALESCE(u.suspended_at, u.suspended_by) IS NULL"


def home_fixtures(db: str, seed: int) -> dict:
    busy = sql(db, f"""SELECT u.id, u.muid FROM user u JOIN karma_activity_log k ON k.user_id = u.id
                       WHERE {ACTIVE} AND k.appraiser_approved = 1 GROUP BY u.id, u.muid
                       ORDER BY COUNT(*) DESC, u.id LIMIT 1 OFFSET {seed - 1}""")[0]
    idle = sql(db, f"""SELECT u.id, u.muid FROM user u WHERE {ACTIVE} AND u.muid <> 'system@mulearn'
                       AND NOT EXISTS (SELECT 1 FROM karma_activity_log k WHERE k.user_id = u.id)
                       ORDER BY u.id LIMIT 1 OFFSET {seed - 1}""")[0]
    enabler = sql(db, f"""SELECT u.id, u.muid FROM user u JOIN user_role_link rl ON rl.user_id = u.id
                          JOIN role r ON r.id = rl.role_id WHERE r.title = 'Enabler' AND rl.verified = 1
                          AND {ACTIVE} ORDER BY u.id LIMIT 1 OFFSET {seed - 1}""")[0]
    return {"busy": busy, "idle": idle, "enabler": enabler}


def home_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []

    def add(name, path, who):
        user = fx[who] if who else None
        reqs.append({"name": f"h:{name}", "method": "GET", "path": path,
                     "token": mint(user[0], user[1]) if user else None,
                     "meta": {"seed": seed, "user": user[0] if user else None}})

    for page in ("summary", "streak"):
        for who in ("busy", "idle", "enabler", None):
            add(f"{page}-{who or 'anon'}", f"{H}/{page}/", who)
    for q in ("", "?perPage=5", "?pageIndex=2&perPage=5", "?search=a", "?sortBy=muid", "?sortBy=-full_name"):
        add(f"enablers{q}", f"{P}/{q}", None)
    add("enablers-login", f"{P}/", "busy")
    return reqs
