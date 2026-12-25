"""Wave 4a rules: problem statements (`ps:`), written from the 2026-12-25 run (bde206e, seeds 1 and 2) and, for the
reads of the repaired seed (`tools/parity_seed_fix.py`), from the code and the copies.

Read phase, checked against the copies:
- `W4-PRJ-8-feed` the learner feed: each server's page (rows, order, pagination) recomputed from its copy with the
  feed's filters; every statement Django lists and Rust does not is of another source than the one `?source=` names
  in another case (`W4-PRJ-9`) or a company's while that company is not verified or deleted (`W4-PRJ-8`); a
  statement both pages show is shown alike;
- `W4-PRJ-9` the admin's interactions with `?status=trying`: Rust lists the Trying ones, Django ignores the value
  and lists all; Rust's rows are Django's Trying rows, in the same order, and each count is the copy's.
Write phase:
- `W4-PRJ-8` the statement of the pending company: a learner's read and try are 404 and change nothing (Django
  added the interaction), and the admin list afterwards counts one Trying fewer on it;
- `W4-PRJ-16` the company's list: the same rows, in Rust's order (`updated_at` newest first, then id).
"""

from __future__ import annotations

import re

from ..core import sql
from ..wave3.rules_regions import page, path_query
from .rules_answers import envelope_only, mark_of, ok, rs_unchanged_dj_changed, says, unmasked

NOT_FOUND = "Problem statement not found."
UUID = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")
SOURCES = ("company", "mulearn", "community")
FROM = """FROM problem_statement ps LEFT JOIN company co ON co.id = ps.company_id
          LEFT JOIN organization org ON org.id = ps.community_id"""
LIVE = "(ps.source <> 'company' OR (co.id IS NOT NULL AND co.status = 'verified' AND co.deleted_at IS NULL))"
SORTS = {"published_at": "ps.published_at", "deadline": "ps.deadline", "title": "ps.title"}


def lit(v: str) -> str:
    """A quoted SQL literal (values go in whole: core.sql would read a `%s` inside a LIKE pattern)."""
    return "'" + v.replace("\\", "\\\\").replace("'", "''") + "'"


def like_exact(text: str) -> str:
    return "".join("\\" + c if c in "\\%_" else c for c in text)


def feed(db: str, q: dict, rust: bool) -> list[str]:
    """The feed's statement ids for `q`: Rust's (live only, `source` in any case) in its order, or Django's."""
    w = ["ps.status = 'Published'"] + ([LIVE] if rust else [])
    src = q.get("source")
    src = src.lower() if rust and src else src
    if src in SOURCES:
        w.append(f"ps.source = {lit(src)}")
    if q.get("category"):
        w.append(f"ps.category LIKE {lit(like_exact(q['category']))}")
    if q.get("skill"):
        w.append(f"""(EXISTS (SELECT 1 FROM JSON_TABLE(ps.skills, '$[*]' COLUMNS (skill VARCHAR(50) PATH '$')) AS s
                     WHERE LOWER(s.skill) = LOWER({lit(q['skill'].strip())}))) = 1""")
    for key in ("company_id", "community_id"):
        if q.get(key):
            w.append(f"ps.{key} = {lit(q[key])}")
    if q.get("open_only") == "true":
        w.append("(ps.deadline IS NULL OR ps.deadline > UTC_TIMESTAMP())")
    if q.get("search"):
        pattern = lit("%" + like_exact(q["search"]) + "%")
        terms = [f"{c} LIKE {pattern}" for c in ("ps.title", "ps.description", "ps.category", "co.name", "org.title")]
        if "mulearn" in q["search"].lower():
            terms.append("ps.source = 'mulearn'")
        w.append("(" + " OR ".join(terms) + ")")
    sort = q.get("sortBy") or ""
    key = SORTS.get(sort.lstrip("-"))
    order = f"{key} {'DESC' if sort.startswith('-') else 'ASC'}, ps.id ASC" if key else "ps.published_at DESC, ps.id ASC"
    return [r[0] for r in sql(db, f"SELECT ps.id {FROM} WHERE {' AND '.join(w)} ORDER BY {order}")]


def hidden_company(db: str, sid: str) -> bool:
    """A company's statement whose company is missing, not verified or deleted (W4-PRJ-8)."""
    rows = sql(db, f"SELECT ps.source, NOT {LIVE} {FROM} WHERE ps.id = {lit(sid)}")
    return bool(rows) and rows[0] == ["company", "1"]


def r_feed(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("ps:list"):
        return None
    theirs, got, a = ok(dj), ok(rs), ctx["args"]
    if theirs is None or got is None:
        return None
    _, q = path_query(req)
    mine, django = feed(a.rs_db, q, rust=True), feed(a.dj_db, q, rust=False)
    chunk, pagination = page(mine, q)
    dj_chunk, dj_pagination = page(django, q)
    if not ([s["id"] for s in got["data"]] == chunk and got["pagination"] == pagination
            and [s["id"] for s in theirs["data"]] == dj_chunk and theirs["pagination"] == dj_pagination
            and set(mine) <= set(django)):
        return None
    src = q.get("source") or ""
    case = src not in SOURCES and src.lower() in SOURCES
    why = set()
    for sid in set(django) - set(mine):
        if case and sql(a.rs_db, f"SELECT source FROM problem_statement WHERE id = {lit(sid)}")[0][0] != src.lower():
            why.add("W4-PRJ-9")
        elif hidden_company(a.rs_db, sid):
            why.add("W4-PRJ-8")
        else:
            return None
    shared = {s["id"]: s for s in got["data"]}
    if not why or any(s != shared[s["id"]] for s in theirs["data"] if s["id"] in shared):
        return None
    return "; ".join(sorted(why)) + ": Rust lists the source named in any case and only verified companies' statements"


def statement_of(req: dict) -> str:
    """The statement id in the path (after `admin/` or `company/` when there)."""
    found = UUID.search(path_query(req)[0])
    return found.group(0) if found else ""


def r_interaction_status(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("ps:admin interactions?status=trying"):
        return None
    theirs, got, a = ok(dj), ok(rs), ctx["args"]
    if theirs is None or got is None:
        return None
    sid = statement_of(req)
    tried = [r[0] for r in sql(a.rs_db, f"""SELECT user_id FROM problem_statement_interaction
                                           WHERE problem_statement_id = {lit(sid)} AND status = 'Trying' ORDER BY id""")]
    everyone = int(sql(a.dj_db, f"""SELECT COUNT(*) FROM problem_statement_interaction
                                    WHERE problem_statement_id = {lit(sid)}""")[0][0])
    trying = [i for i in theirs["data"] if i["status"] == "Trying"]
    fine = (got["data"] == trying and [i["user_id"] for i in got["data"]] == tried
            and got["pagination"]["count"] == len(trying) != everyone == theirs["pagination"]["count"]
            and {k: v for k, v in got.items() if k not in ("data", "pagination")}
            == {k: v for k, v in theirs.items() if k not in ("data", "pagination")})
    return "W4-PRJ-9: `trying` names the Trying status" if fine else None


def r_pending_writes(req, dj, rs, diffs, ctx):
    name = req["name"]
    if name not in ("ps:w learner detail pending company", "ps:w learner try pending company"):
        return None
    fx = req["meta"]["fx"]
    pend = fx["ids"]["pend"]
    status = sql(ctx["args"].rs_db, f"SELECT status FROM company WHERE id = {lit(fx['pending'])}")
    if not (status and status[0][0] != "verified" and statement_of(req) == pend and dj["status"] == 200
            and says(rs, 404, NOT_FOUND) and envelope_only(diffs)):
        return None
    if name.endswith("detail pending company"):
        fine = not any(d["path"].startswith("<rows:") for d in diffs)
    else:
        got = [d for d in diffs if d["path"] == "<rows:ps>"]
        fine = rs_unchanged_dj_changed(diffs, "ps") and got[0]["dj"] == {
            "added": [["psi", f"{mark_of(req)} pend statement", f"{fx['solver'][0]}|Trying|-|1"]], "removed": []}
    return "W4-PRJ-8: the pending company's statement is not found" if fine else None


def r_after_writes(req, dj, rs, diffs, ctx):
    name = req["name"]
    if name not in ("ps:w company list", "ps:w admin list"):
        return None
    fx, theirs, got = req["meta"]["fx"], ok(dj), ok(rs)
    if theirs is None or got is None:
        return None
    if name == "ps:w company list":
        key = lambda s: s["id"]  # noqa: E731
        ordered = sorted(sorted(got["data"], key=key), key=lambda s: s["updated_at"], reverse=True)
        fine = (sorted(theirs["data"], key=key) == sorted(got["data"], key=key) and ordered == got["data"]
                and theirs["pagination"] == got["pagination"])
        return "W4-PRJ-16: the same rows, newest edit first, then id" if fine else None
    pend = fx["ids"]["pend"]
    fixed_up = [{**s, "interaction_counts": {**s["interaction_counts"], "Trying": s["interaction_counts"]["Trying"] - 1}}
                if s["id"] == pend else s for s in theirs["data"]]
    paths = {d["path"] for d in diffs}
    fine = (any(s["id"] == pend for s in got["data"]) and len(paths) == 1 and next(iter(paths)).endswith(
        "interaction_counts.Trying") and unmasked(fixed_up) == unmasked(got["data"]))
    return "W4-PRJ-8: no learner could try the pending company's statement" if fine else None


RULES = (("W4-PRJ-8-feed", r_feed), ("W4-PRJ-9", r_interaction_status), ("W4-PRJ-8-w", r_pending_writes),
         ("ps-after", r_after_writes))
