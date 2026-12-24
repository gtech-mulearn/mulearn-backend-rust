"""Wave 3 home rules: the learner summary and streak (W3-ENH-11, 12, 13) and the public enablers list
(W1-B31: only the throttle differs, and these few requests never reach it, so the list must MATCH).

Each differing field of Rust's answer is checked against the database or against Rust's own profile page:
- `rank` / `leaderboard_rank`: the rank `user-profile/` shows the same user (W3-ENH-12);
- `streak_days`, `last_activity_at`, `activity_dates`: UTC days with an appraiser-approved log, the 30
  newest, the run ending today or yesterday (W3-ENH-11);
- `weekly_karma`: approved karma of the last 7 days; `job_openings`: the postings `public/jobs/` lists
  (W3-ENH-13).
"""

from __future__ import annotations

import datetime as dt

from ..core import call, sql

H = "/api/v1/dashboard/home/learner"
PROFILE = "/api/v1/dashboard/profile/user-profile/"


def days(db: str, uid: str) -> list[str]:
    return [r[0] for r in sql(db, """SELECT DISTINCT DATE(created_at) d FROM karma_activity_log
                                     WHERE user_id = %s AND appraiser_approved = 1 ORDER BY d DESC LIMIT 30""", uid)]


def streak(ds: list[str], today: dt.date) -> int:
    got = [dt.date.fromisoformat(d) for d in ds if dt.date.fromisoformat(d) <= today]
    if not got or (today - got[0]).days > 1:
        return 0
    run, want = 0, got[0]
    for d in got:
        if d != want:
            break
        run, want = run + 1, d - dt.timedelta(days=1)
    return run


def weekly(db: str, uid: str) -> int:
    since = (dt.datetime.now(dt.timezone.utc).replace(tzinfo=None) - dt.timedelta(days=7)).strftime("%Y-%m-%d %H:%M:%S")
    return int(sql(db, """SELECT COALESCE(SUM(karma), 0) FROM karma_activity_log WHERE user_id = %s
                          AND appraiser_approved = 1 AND created_at >= %s""", uid, since)[0][0])


def jobs(db: str) -> int:
    now = dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%d %H:%M:%S")
    return int(sql(db, """SELECT COUNT(*) FROM company_jobs j JOIN company c ON c.id = j.company_id
                          WHERE j.status = 'Active' AND j.is_deleted = 0 AND c.status = 'verified'
                          AND (j.expires_at IS NULL OR j.expires_at >= %s)""", now)[0][0])


def profile_rank(ctx: dict, req: dict):
    res = call(ctx["args"].rust, {"method": "GET", "path": PROFILE, "token": req["token"]})
    return res["json"].get("response", {}).get("rank") if res["status"] == 200 else "<no profile>"


def r_home(req, dj, rs, diffs, ctx):
    """Every field Rust's learner summary or streak answers differently is the port's definition."""
    if not req["name"].startswith("h:") or rs["status"] != 200 or dj["status"] != 200:
        return None
    db, uid = ctx["args"].rs_db, req["meta"]["user"]
    today = dt.datetime.now(dt.timezone.utc).date()
    ds = days(db, uid)
    want = {
        ".response.stats.rank": lambda: profile_rank(ctx, req),
        ".response.quick_action_counts.leaderboard_rank": lambda: profile_rank(ctx, req),
        ".response.stats.streak_days": lambda: streak(ds, today),
        ".response.streak_days": lambda: streak(ds, today),
        ".response.last_activity_at": lambda: ds[0] if ds else None,
        ".response.stats.weekly_karma": lambda: weekly(db, uid),
        ".response.quick_action_counts.job_openings": lambda: jobs(db),
    }
    codes = set()
    for d in diffs:
        path = d["path"]
        if path.startswith(".response.activity_dates"):
            if rs["json"]["response"]["activity_dates"] != ds:
                return None
            codes.add("W3-ENH-11")
            continue
        check = want.get(path)
        if check is None or d["rs"] != check():
            return None
        codes.add("W3-ENH-12" if "rank" in path else "W3-ENH-13" if "weekly" in path or "job" in path else "W3-ENH-11")
    return ", ".join(sorted(codes)) + ": the port's definitions" if codes else None


RULES = [("W3-ENH", r_home)]
