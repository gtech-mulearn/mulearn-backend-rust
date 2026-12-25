"""INTENDED rules for wave 4b's `cx:` read phase (companies part 2, `companies_more`), written from the 2026-12-25
4b run 2 (b6179f8, seeds 1 and 2); the write phase's rules are in `rules_companies_more_writes`, which reuses the
directory and lookup helpers here. Each rule explains the WHOLE request and checks the data behind the answer
(docs/adr/0009); the code is the bug number. Numbers the README marks confidential are named, never described. The
seed copy is `ctx["args"].dj_db`.

- `W4-COM-24` (confidential notes): `r dir idle`, `r home idle`, `r impact idle`, `r tasks idle`; the caller's
  `user_mentor` row is read back.
- `W4-COM-1` the three shortlist method/path pairs Django routes and always fails on (`cx:405 ...`): Django's 500,
  Rust's 405 envelope.
- `W4-COM-7` a directory or talent number that is not an integer (`r dir bad karma`, `r home bad karma`): Django's
  500, Rust's 400 `INVALID_FILTER_VALUE`.
- `W4-COM-22, W4-COM-25` the directory (`r dir ...`, and `w directory co-admin` of the write phase): Rust's page is
  recomputed from the copy (active public learners, the filters, `search` over name and μID, names then id without
  `sortBy`) row by row, with no `email`; Django's page is recomputed with its own rules (`search` over the email
  too, id order without `sortBy`), and each of its rows is the same learner with the stored email.
- `W4-COM-15` the home summary (`r home`, `7d`, `90d`, `bad period`, `talent`): the four cards recomputed from the
  company's jobs and applications for both servers: Rust's views delta is null, an unknown period is 30 days, and a
  card is `increase` only when its delta is above 0; Django echoes the period (an unknown one counts everything),
  repeats the views total and says `increase`. Nothing else differs.
- `W4-COM-14, W4-COM-7` the campus trend (`r trend`, `2`, `50`, `bad quarters`): each quarter's learners and
  karma recomputed, approved logs for Rust and every log for Django; Rust holds `quarters` to 1..20 (4 when it does
  not parse); the other columns are Django's.
- `order-top` (the port's choice, as the circles README's "Every list breaks ties by id"; the companies README does
  not say it yet): the talent insights (`r insights`, `r insights csv`) list the top colleges by learners, ties by
  id, recomputed; Django's list has the same counts and, in each tie, the same colleges (MySQL ordered the tie).
"""

from __future__ import annotations

import datetime as dt

from ..core import sql
from ..wave3.rules_regions import path_query
from .rules_answers import NOT_ALLOWED, canon, django_failed, ok, says

IDLE = "Your mentor account is deactivated. Please contact an administrator."
BAD_NUMBER = {"general": ["Invalid numeric filter value"], "error_code": "INVALID_FILTER_VALUE"}
ACTIVE = "COALESCE(u.suspended_at, u.suspended_by) IS NULL"
PUBLIC = "EXISTS (SELECT 1 FROM user_settings us WHERE us.user_id = u.id AND us.is_public = 1)"
JOINS = ("FROM `user` u LEFT JOIN wallet w ON w.user_id = u.id LEFT JOIN user_lvl_link ul ON ul.user_id = u.id "
         "LEFT JOIN level lv ON lv.id = ul.level_id")
CONTAINS = {"college": """EXISTS (SELECT 1 FROM user_organization_link l JOIN organization o ON o.id = l.org_id
                          WHERE l.user_id = u.id AND o.org_type = 'College' AND o.title LIKE {})""",
            "department": """EXISTS (SELECT 1 FROM user_organization_link l JOIN department d ON d.id = l.department_id
                             WHERE l.user_id = u.id AND d.title LIKE {})""",
            "ig": """EXISTS (SELECT 1 FROM user_ig_link g JOIN interest_group i ON i.id = g.ig_id
                     WHERE g.user_id = u.id AND i.name LIKE {})"""}
EXACT = {"graduation_year": "EXISTS (SELECT 1 FROM user_organization_link l WHERE l.user_id = u.id AND "
                            "l.graduation_year = {})",
         "skill": "EXISTS (SELECT 1 FROM user_skill_progress p WHERE p.user_id = u.id AND p.skill_id = {})",
         "achievement": "EXISTS (SELECT 1 FROM user_achievements_log a WHERE a.user_id = u.id "
                        "AND a.achievement_id = {})",
         "task": "EXISTS (SELECT 1 FROM karma_activity_log k WHERE k.user_id = u.id AND k.task_id = {})"}
NUMBERS = {"min_karma": "COALESCE(w.karma, 0) >= {}", "max_karma": "COALESCE(w.karma, 0) <= {}",
           "level": "lv.level_order = {}"}
SORTS = {"full_name": "u.full_name", "created_at": "u.created_at", "karma": "w.karma"}


def short(req: dict) -> str:
    return req["name"].removeprefix("cx:")


def lit(v: str) -> str:
    """A SQL string literal (no `%s`, so `core.sql` leaves the query as it is)."""
    return "'" + v.replace("\\", "\\\\").replace("'", "''") + "'"


def like(v: str) -> str:
    return lit("%" + v.replace("\\", "\\\\").replace("%", "\\%").replace("_", "\\_") + "%")


def value(v: str):
    return None if v == "NULL" else v


def mentor_row(db: str, user_id: str) -> list | None:
    found = sql(db, f"SELECT is_active FROM user_mentor WHERE user_id = {lit(user_id)}")
    return found[0] if found else None


def r_refused_reads(req, dj, rs, diffs, ctx):
    name, fx = short(req), req["meta"]["fx"]
    if name in ("r dir idle", "r home idle", "r impact idle", "r tasks idle"):
        fine = (ok(dj) is not None and req["meta"]["user"] == fx["idle"][0] and says(rs, 400, IDLE)
                and rs["json"].get("statusCode") == 403 and mentor_row(ctx["args"].dj_db, fx["idle"][0]) == ["0"])
        return "W4-COM-24" if fine else None
    return None


BROKEN = {("DELETE", "mulearners/shortlist/"), ("GET", "mulearners/shortlist/<user_id>/"),
          ("POST", "mulearners/shortlist/<user_id>/")}


def r_broken(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("cx:405 "):
        return None
    method, shape = req["name"].removeprefix("cx:405 ").split(" ", 1)
    fine = ((method, shape) in BROKEN and req["method"] == method and django_failed(dj)
            and says(rs, 405, NOT_ALLOWED.format(method)) and rs["json"].get("statusCode") == 405)
    return "W4-COM-1: Django's 500 is a 405" if fine else None


def r_bad_number(req, dj, rs, diffs, ctx):
    keys = {"r dir bad karma": "max_karma", "r home bad karma": "karma_min"}
    key = keys.get(short(req))
    if key is None:
        return None
    sent = path_query(req)[1].get(key, "")
    fine = (not sent.strip().lstrip("+-").isdigit() and django_failed(dj) and rs["status"] == 400
            and rs["json"].get("message") == BAD_NUMBER)
    return "W4-COM-7: a number that does not parse is a 400" if fine else None


def directory_where(q: dict, rust: bool) -> str:
    terms = [ACTIVE, PUBLIC]  # Django's `User.objects` leaves suspended users out too
    for key, term in NUMBERS.items():
        if q.get(key):
            terms.append(term.format(int(q[key])))
    terms += [t.format(like(q[k])) for k, t in CONTAINS.items() if q.get(k)]
    terms += [t.format(lit(q[k])) for k, t in EXACT.items() if q.get(k)]
    if q.get("search"):
        cols = ("u.full_name", "u.muid") if rust else ("u.full_name", "u.muid", "u.email")
        terms.append("(" + " OR ".join(f"{c} LIKE {like(q['search'])}" for c in cols) + ")")
    return " AND ".join(terms)


def per_index(q: dict, total: int) -> tuple[int, int]:
    per, index = max(1, min(int(q.get("perPage") or 10), 1000)), int(q.get("pageIndex") or 1)
    return per, max(1, min(index, -(-total // per)))


def page_of(q: dict, total: int) -> str:
    per, index = per_index(q, total)
    return f" LIMIT {per} OFFSET {(index - 1) * per}"


def pages(count: int, per: int, index: int) -> dict:
    """`CommonUtils.get_paginated_queryset`'s pagination block."""
    total = max(1, -(-count // per))
    return {"count": count, "totalPages": total, "isNext": index < total, "isPrev": index > 1,
            "nextPage": index + 1 if index < total else None}


def directory_ids(db: str, q: dict, rust: bool) -> tuple[list[str], int]:
    """The page's ids and the count, for Rust's or Django's rules."""
    where = directory_where(q, rust)
    total = int(sql(db, f"SELECT COUNT(DISTINCT u.id) {JOINS} WHERE {where}")[0][0])
    key = q.get("sortBy") or ""
    col = SORTS.get(key.lstrip("-"))
    order = (f"{col}{' DESC' if key.startswith('-') else ''}, u.id" if col
             else "u.full_name, u.id" if rust else "u.id")
    ids = [r[0] for r in sql(db, f"SELECT u.id {JOINS} WHERE {where} GROUP BY u.id ORDER BY {order}"
                                 f"{page_of(q, total)}")] if total else []
    return ids, total


def learners(db: str, ids: list[str]) -> dict[str, dict]:
    """Each learner's directory row (Rust's shape, no email) and the stored email."""
    if not ids:
        return {}
    marks = ", ".join(map(lit, ids))
    out = {r[0]: {"id": r[0], "full_name": r[1], "muid": r[2], "karma": int(r[3]), "level": int(r[4]),
                  "college": None, "department": None, "graduation_year": None, "@email": value(r[5])}
           for r in sql(db, f"""SELECT u.id, u.full_name, u.muid, COALESCE(w.karma, 0), COALESCE(lv.level_order, 0),
                                       COALESCE(u.email, 'NULL') {JOINS} WHERE u.id IN ({marks})""")}
    seen = set()
    for r in sql(db, f"""SELECT l.user_id, o.title, COALESCE(d.title, 'NULL'), COALESCE(l.graduation_year, 'NULL')
                         FROM user_organization_link l JOIN organization o ON o.id = l.org_id
                         LEFT JOIN department d ON d.id = l.department_id
                         WHERE o.org_type = 'College' AND l.user_id IN ({marks}) ORDER BY l.user_id, l.id"""):
        if r[0] in out and r[0] not in seen:
            seen.add(r[0])
            out[r[0]].update(college=r[1], department=value(r[2]), graduation_year=value(r[3]))
    return out


def directory(req, dj, rs, ctx) -> str | None:
    """Both pages recomputed, Rust's row by row; the shared code of the read and write phase."""
    got, theirs = ok(rs), ok(dj)
    if got is None or theirs is None:
        return None
    db, q = ctx["args"].dj_db, path_query(req)[1]
    mine, total = directory_ids(db, q, True)
    other, their_total = directory_ids(db, q, False)
    rows = learners(db, mine + other)
    want = [{k: v for k, v in rows[i].items() if k != "@email"} for i in mine]
    fine = (got["data"] == want and got["pagination"] == pages(total, *per_index(q, total))
            and [r["id"] for r in theirs["data"]] == other
            and theirs["pagination"] == pages(their_total, *per_index(q, their_total))
            and all(r == {**{k: v for k, v in rows[r["id"]].items() if k != "@email"}, "email": rows[r["id"]]["@email"]}
                    for r in theirs["data"]))
    default = "names, then id" if not q.get("sortBy") else f"by {q['sortBy']}, then id"
    return f"W4-COM-22, W4-COM-25: {default}, no email, no email search" if fine else None


def r_directory(req, dj, rs, diffs, ctx):
    name = short(req)
    if req["method"] != "GET" or not name.startswith("r dir ") or name in ("r dir idle", "r dir bad karma"):
        return None
    return directory(req, dj, rs, ctx)


PERIODS = {"7d": 7, "30d": 30, "90d": 90}
CARDS = (("jobs_posted", "Jobs posted"), ("total_views", "Total views"), ("applications", "Applications"),
         ("hired", "Hired"))


def figures(db: str, company: str, days: int | None) -> list[int]:
    """jobs, views, applications, hires, then the three counted since `days` ago (all when None)."""
    since = "1 = 1" if days is None else f"{{}} >= UTC_TIMESTAMP(6) - INTERVAL {days} DAY"
    c = lit(company)
    jobs = f"FROM company_jobs j WHERE j.company_id = {c} AND j.is_deleted = 0"
    apps = f"FROM user_job_application a JOIN company_jobs j ON j.id = a.job_id WHERE j.company_id = {c}"
    row = sql(db, f"""SELECT (SELECT COUNT(*) {jobs}), (SELECT COALESCE(SUM(j.total_views), 0) {jobs}),
                             (SELECT COUNT(*) {apps}), (SELECT COUNT(*) {apps} AND a.status = 'Selected'),
                             (SELECT COUNT(*) {jobs} AND {since.format('j.created_at')}),
                             (SELECT COUNT(*) {apps} AND {since.format('a.applied_at')}),
                             (SELECT COUNT(*) {apps} AND a.status = 'Selected' AND {since.format('a.applied_at')})""")
    return [int(v) for v in row[0]]


def card(key: tuple[str, str], val: int, delta, kind: str, period: str) -> dict:
    return {"key": key[0], "label": key[1], "value": val, "delta": delta, "delta_type": kind, "period": period}


def r_home(req, dj, rs, diffs, ctx):
    if short(req) not in ("r home", "r home 7d", "r home 90d", "r home bad period", "r home talent"):
        return None
    got, theirs = ok(rs), ok(dj)
    if got is None or theirs is None or got.get("company") != theirs.get("company"):
        return None
    asked = path_query(req)[1].get("period", "30d")
    period = asked if asked in PERIODS else "30d"
    db, cid = ctx["args"].dj_db, got["company"]["id"]
    total = figures(db, cid, None)
    mine, other = figures(db, cid, PERIODS[period]), figures(db, cid, PERIODS.get(asked))
    jobs, views, apps, hired = total[:4]
    deltas = (mine[4], None, mine[5], mine[6])
    want = [card(k, v, d, "increase" if d is not None and d > 0 else "neutral", period)
            for k, v, d in zip(CARDS, (jobs, views, apps, hired), deltas)]
    theirs_want = [card(k, v, d, "increase" if k[0] != "total_views" or views > 0 else "neutral", asked)
                   for k, v, d in zip(CARDS, (jobs, views, apps, hired), (other[4], views, other[5], other[6]))]
    rest = lambda b: canon({k: v for k, v in b.items() if k != "stat_cards"})  # noqa: E731
    fine = (got["stat_cards"] == want and theirs["stat_cards"] == theirs_want and rest(got) == rest(theirs)
            and got["quick_stats"] == dict(zip((k for k, _ in CARDS), (jobs, views, apps, hired))))
    return "W4-COM-15: the views delta is null, the period is checked, a card rises only above 0" if fine else None


def quarters(today: dt.date, n: int) -> list[tuple[int, int]]:
    now = today.year * 4 + (today.month - 1) // 3
    return [((now - back) // 4, (now - back) % 4 + 1) for back in range(n - 1, -1, -1)]


def karma_by_quarter(db: str, campus: str, start: str, approved: bool) -> dict[tuple[int, int], tuple[int, int]]:
    rows = sql(db, f"""SELECT YEAR(k.created_at), QUARTER(k.created_at), COUNT(DISTINCT k.user_id), SUM(k.karma)
                       FROM karma_activity_log k WHERE k.user_id IN (SELECT l.user_id FROM user_organization_link l
                       WHERE l.org_id = {lit(campus)}) AND k.created_at >= {lit(start)}
                       {'AND k.appraiser_approved = 1' if approved else ''} GROUP BY 1, 2""")
    return {(int(r[0]), int(r[1])): (int(r[2]), int(r[3])) for r in rows}


def trend(db: str, campus: str, n: int, approved: bool, today: dt.date) -> list[tuple]:
    window = quarters(today, n)
    found = karma_by_quarter(db, campus, f"{window[0][0]}-{(window[0][1] - 1) * 3 + 1:02d}-01", approved)
    return [(f"Q{q} {y}", *found.get((y, q), (0, 0))) for y, q in window]


def r_trend(req, dj, rs, diffs, ctx):
    if short(req) not in ("r trend", "r trend 2", "r trend 50", "r trend bad quarters"):
        return None
    got, theirs = ok(rs), ok(dj)
    if got is None or theirs is None or {k: v for k, v in got.items() if k != "trend"} != {
            k: v for k, v in theirs.items() if k != "trend"}:
        return None
    asked = path_query(req)[1].get("quarters", "4")
    n = int(asked) if asked.strip().lstrip("-").isdigit() else 4
    today = dt.datetime.now(dt.UTC).date()
    db, campus = ctx["args"].dj_db, got["campus_id"]
    mine, other = trend(db, campus, max(1, min(n, 20)), True, today), trend(db, campus, n, False, today)
    shape = lambda rows: [(r["quarter"], r["active_learners"], r["karma_earned"]) for r in rows]  # noqa: E731
    rest = lambda rows: [(r["quarter"], r["job_applicants"], r["sessions_held"]) for r in rows]  # noqa: E731
    fine = (shape(got["trend"]) == mine and shape(theirs["trend"]) == other
            and rest(got["trend"]) == rest(theirs["trend"])[len(theirs["trend"]) - len(got["trend"]):])
    return "W4-COM-14, W4-COM-7: approved karma only, at most 20 quarters" if fine else None


def top_colleges(db: str) -> list[tuple[str, str, int]]:
    """Rust's top colleges of the unfiltered talent pool: learners per College, ties by the organisation id."""
    return [(r[0], r[1], int(r[2])) for r in sql(db, f"""SELECT l.org_id, o.title, COUNT(DISTINCT u.id) AS n
               FROM `user` u
               JOIN user_organization_link l ON l.user_id = u.id JOIN organization o ON o.id = l.org_id
               WHERE o.org_type = 'College' AND {ACTIVE} AND {PUBLIC} AND NOT EXISTS (SELECT 1 FROM user_role_link rl
               JOIN role r ON r.id = rl.role_id WHERE rl.user_id = u.id AND r.title = 'Company')
               GROUP BY l.org_id, o.title ORDER BY n DESC, l.org_id LIMIT 10""")]


def same_ties(mine: list[tuple], theirs: list[tuple]) -> bool:
    """The same counts in order; inside each count the same colleges, but the last tie (the cut at the end)."""
    if [m[-1] for m in mine] != [t[-1] for t in theirs]:
        return False
    last = mine[-1][-1] if mine else None
    for n in {m[-1] for m in mine} - {last}:
        if sorted(m for m in mine if m[-1] == n) != sorted(t for t in theirs if t[-1] == n):
            return False
    return True


def r_top_colleges(req, dj, rs, diffs, ctx):
    name = short(req)
    if name not in ("r insights", "r insights csv"):
        return None
    want = top_colleges(ctx["args"].dj_db)
    if name == "r insights":
        got, theirs = ok(rs), ok(dj)
        if got is None or theirs is None or {k: v for k, v in got.items() if k != "top_colleges"} != {
                k: v for k, v in theirs.items() if k != "top_colleges"}:
            return None
        rows = lambda b: [(c["college_id"], c["college_name"], c["learner_count"])  # noqa: E731
                          for c in b["top_colleges"]]
        fine = rows(got) == want and same_ties(rows(got), rows(theirs))
    else:  # a plain CSV both servers send; the harness keeps its first 200 characters
        text = lambda r: (r["json"] or {}).get("<non-json>", "") if r["status"] == 200 else ""  # noqa: E731
        mine, theirs = text(rs), text(dj)
        head, _, tail = mine.partition("Top Colleges,Learner Count\r\n")
        split = lambda text: [line.rsplit(",", 1) for line in text.split("\r\n")[:-1]]  # noqa: E731
        lines, other = split(tail), split(theirs.partition("Top Colleges,Learner Count\r\n")[2])
        fine = (bool(tail) and len(mine) == len(theirs) and theirs.startswith(head)
                and lines == [[t, str(n)] for _, t, n in want[:len(lines)]]
                and same_ties([(t, int(n)) for t, n in lines], [(t, int(n)) for t, n in other]))
    return "order-top: ties by id (Django left them to MySQL)" if fine else None


RULES = (("W4-COM-24", r_refused_reads), ("W4-COM-1", r_broken), ("W4-COM-7", r_bad_number),
         ("W4-COM-22", r_directory), ("W4-COM-15", r_home), ("W4-COM-14", r_trend),
         ("order-top", r_top_colleges))
