"""INTENDED rules for wave 4b's `co:` requests (companies part 1), written from the 2026-12-25 4b run (45c97ed,
seeds 1 and 2). The write phase's rules are in `rules_companies_writes` (its reads in `rules_companies_lists`);
`r_summary` and `r_detail` here serve both phases.

Each rule explains the WHOLE request and checks the data behind the answer (docs/adr/0009); the code is the bug
number. Numbers the README marks confidential are named, never described. Read phase (seed rows, `seed_db`):
- `W4-COM-24` (confidential notes): `r profile idle`, `r jobs idle`, `r job idle`, `r analytics idle`,
  `r job mentor hidden`, `r applicants mentor`; the caller's mentor row and the job are read back;
- `W4-COM-8` the applicants of a deleted job (`r applicants deleted job`) answer 404 "Job not found or access
  denied."; the job is deleted in the seed;
- `W1-B12`, `W1-B41`, `W4-COM-4` the public company jobs and the job board (`r public jobs*`, `r jobs all*`) are
  the listed postings (`platform::jobs::LISTED`, recomputed with the query's search, sort and page), newest first
  then by id; Django's count is larger by the expired postings, and rows both show are equal (Rust's
  `rejection_reason` null);
- `W4-COM-22` the company job list (`r jobs`, `r jobs page 2`, `r jobs mentor`) is the company's jobs that are
  not deleted (a mentor: active ones and their own), newest first then by id, recomputed; Django's are the same
  rows in its own order (or, paged, the same count);
- `W4-COM-15` the summary's `total_jobs` (`r summary admin`, `w summary`) leaves out the deleted jobs: the seed's
  (and in the write phase the setup's) deleted jobs are Django's surplus, nothing else differs;
- `W4-COM-5` the Admin detail (`r detail`, `r detail pending`, `w detail verified`) adds
  `verification_document_url`, `legal_name`, `registration_number`, `tax_id`, each the stored value.
Left REGRESSION (Rust bugs in `crates/companies` and `crates/mentors`, written up for the coordinator):
`r analytics learner`, `w mentor apply` (lane C fixes both).
"""

from __future__ import annotations

from ..core import norm, sql
from ..wave3.rules_regions import path_query
from .companies_core import COMPANIES, JOBS
from .rules_answers import canon, ok, says
from . import rules_career_lab, rules_companies_more, rules_companies_more_writes, rules_companies_writes

IDLE = "Your mentor account is deactivated. Please contact an administrator."
OWNER_ONLY = "Only the company owner or a co-admin can do this."
JOB_GONE = "Job not found or access denied."
JOBS_FROM = "FROM company_jobs j JOIN company c ON c.id = j.company_id"
LISTED = "j.status = 'Active' AND j.is_deleted = 0 AND c.status = 'verified'"
FRESH = "(j.expires_at IS NULL OR j.expires_at >= UTC_TIMESTAMP())"
BOARD_SEARCH = ("j.title", "j.location", "j.job_type", "c.name")
COMPANY_SEARCH = ("j.title", "j.location", "j.job_type")


def short(req: dict) -> str:
    return req["name"].removeprefix("co:")


def seed_db(ctx: dict) -> str:
    """Django's copy: the clean seed in a replay (the read phase ran on the seed)."""
    return ctx["args"].dj_db


def limit(q: dict, total: int) -> str:
    """The page `q` asks for; past the last page, the last page (Django's `Paginator.get_page`, `platform::paged`)."""
    per, index = int(q.get("perPage") or 10), int(q.get("pageIndex") or 1)
    index = max(1, min(index, -(-total // per)))
    return f" LIMIT {per} OFFSET {(index - 1) * per}"


def order(q: dict) -> str:
    """`platform::paged::List`'s order: the `sortBy` column (title or created_at), then the id; else newest first."""
    key = q.get("sortBy") or "-created_at"
    col = {"title": "j.title", "created_at": "j.created_at"}[key.lstrip("-")]
    return f" ORDER BY {col}{' DESC' if key.startswith('-') else ''}, j.id"


def searched(q: dict, cols: tuple[str, ...]) -> tuple[str, list[str]]:
    text = q.get("search")
    if not text:
        return "", []
    pattern = "%" + text.replace("\\", "\\\\").replace("%", "\\%").replace("_", "\\_") + "%"
    return " AND (" + " OR ".join(f"{c} LIKE %s" for c in cols) + ")", [pattern] * len(cols)


def job_ids(db: str, where: str, args: list, tail: str = "") -> list[str]:
    return [r[0] for r in sql(db, f"SELECT j.id {JOBS_FROM} WHERE {where}{tail}", *args)]


def rows(res: dict) -> list[dict]:
    return (ok(res) or {}).get("data") or []


def count(res: dict) -> int:
    return (ok(res) or {}).get("pagination", {}).get("count", -1)


def alike(dj_rows: list[dict], rs_rows: list[dict], hidden_reason: bool) -> bool:
    """Rows both answers hold (by id) are equal; `hidden_reason`: Rust's `rejection_reason` is null (W4-COM-4)."""
    mine = {r["id"]: r for r in rs_rows}
    for r in dj_rows:
        if r["id"] in mine:
            theirs = {**r, "rejection_reason": None} if hidden_reason else r
            if canon(norm(theirs)) != canon(norm(mine[r["id"]])) or (hidden_reason and mine[r["id"]].get(
                    "rejection_reason") is not None):
                return False
    return True


def ordered(rs_rows: list[dict]) -> bool:
    """Newest first, then by id, by the rows' own fields."""
    keys = [(r["created_at"], r["id"]) for r in rs_rows]
    return all(a[0] > b[0] or (a[0] == b[0] and a[1] < b[1]) for a, b in zip(keys, keys[1:]))


def r_listed(req, dj, rs, diffs, ctx):
    name = short(req)
    if not name.startswith(("r public jobs", "r jobs all")) or ok(dj) is None or ok(rs) is None:
        return None
    db, (path, q) = seed_db(ctx), path_query(req)
    if name.startswith("r public jobs"):
        slugs = [r[0] for r in sql(db, "SELECT id FROM company WHERE slug = %s AND status = 'verified' ORDER BY id "
                                       "LIMIT 1", path.rstrip("/").split("/")[-2])]
        if not slugs:
            return None
        where, args = f"{LISTED} AND j.company_id = %s", [slugs[0]]
        extra, more = searched(q, COMPANY_SEARCH)
    else:
        where, args = LISTED, []
        extra, more = searched(q, BOARD_SEARCH)
    where, args = where + extra, args + more
    fresh = job_ids(db, f"{where} AND {FRESH}", args)
    want = job_ids(db, f"{where} AND {FRESH}", args, order(q) + limit(q, len(fresh)))
    expired = len(job_ids(db, f"{where} AND NOT {FRESH}", args))
    fine = ([r["id"] for r in rows(rs)] == want and count(dj) - count(rs) == expired
            and alike(rows(dj), rows(rs), True))
    return f"W1-B12, W1-B41, W4-COM-4: the listed postings ({expired} expired left out), newest first" if fine \
        else None


def r_company_jobs(req, dj, rs, diffs, ctx):
    name, fx = short(req), req["meta"]["fx"]
    if name not in ("r jobs", "r jobs page 2", "r jobs mentor") or ok(dj) is None or ok(rs) is None:
        return None
    db, q = seed_db(ctx), path_query(req)[1]
    where, args = "j.company_id = %s AND j.is_deleted = 0", [fx["company"]]
    if name == "r jobs mentor":
        where, args = where + " AND (j.status = 'Active' OR j.created_by = %s)", args + [fx["mentor"][0]]
    want = job_ids(db, where, args, " ORDER BY j.created_at DESC, j.id" + limit(q, len(job_ids(db, where, args))))
    got, theirs = [r["id"] for r in rows(rs)], [r["id"] for r in rows(dj)]
    same = sorted(theirs) == sorted(got) if "pageIndex" not in q else len(theirs) == len(got)
    fine = got == want and same and count(dj) == count(rs) and alike(rows(dj), rows(rs), False)
    return "W4-COM-22: newest first, then by id" if fine else None


def r_summary(req, dj, rs, diffs, ctx):
    name = short(req)
    if name not in ("r summary admin", "w summary") or ok(dj) is None or ok(rs) is None:
        return None
    setup = list((req["meta"]["fx"].get("jobs") or {}).values()) if name == "w summary" else []
    others = f" AND id NOT IN ({', '.join(['%s'] * len(setup))})" if setup else ""  # a run's copy holds the setup's
    gone = int(sql(seed_db(ctx), "SELECT COUNT(*) FROM company_jobs WHERE is_deleted = 1" + others, *setup)[0][0])
    if name == "w summary":  # the setup's deleted job; no job is deleted before the summary
        gone += sum(1 for v in JOBS.values() if v[4])
    rest = {k: v for k, v in ok(dj).items() if k != "total_jobs"} == {k: v for k, v in ok(rs).items()
                                                                      if k != "total_jobs"}
    fine = rest and ok(dj)["total_jobs"] - ok(rs)["total_jobs"] == gone and {d["path"] for d in diffs} == {
        ".response.total_jobs"}
    return f"W4-COM-15: the {gone} deleted jobs are not counted" if fine else None


DETAIL = ("verification_document_url", "legal_name", "registration_number", "tax_id")


def r_detail(req, dj, rs, diffs, ctx):
    name, fx = short(req), req["meta"]["fx"]
    if name not in ("r detail", "r detail pending", "w detail verified") or ok(dj) is None or ok(rs) is None:
        return None
    if name == "w detail verified":  # the setup's `copend` (b_common.company's columns)
        cols = {"verification_document_url": "https://docs.parity.example/registration.pdf",
                **{k: v for k, v in COMPANIES["copend"][3].items() if k in DETAIL}}
        stored = [cols.get(k) for k in DETAIL]
        cid = fx["companies"]["copend"]
    else:
        cid = fx["company"] if name == "r detail" else fx["pending_company"]
        found = sql(seed_db(ctx), f"SELECT {', '.join(DETAIL)} FROM company WHERE id = %s", cid)
        if not found:
            return None
        stored = [None if v == "NULL" else v for v in found[0]]
    fine = (ok(rs).get("id") == cid and [ok(rs).get(k) for k in DETAIL] == stored  # nothing else differs:
            and not any(k in ok(dj) for k in DETAIL)
            and {d["path"] for d in diffs} == {f".response.{k}" for k in DETAIL})
    return "W4-COM-5: the Admin detail adds the stored review fields" if fine else None


def mentor_row(db: str, user_id: str) -> list | None:
    found = sql(db, "SELECT is_active FROM user_mentor WHERE user_id = %s", user_id)
    return found[0] if found else None


def job_row(db: str, job_id: str) -> list | None:
    found = sql(db, "SELECT status, is_deleted, created_by, company_id FROM company_jobs WHERE id = %s", job_id)
    return found[0] if found else None


def r_refused_reads(req, dj, rs, diffs, ctx):
    """The seed's refusals: Django served the caller, Rust refuses, and the stored rows say why."""
    name, fx, user, db = short(req), req["meta"]["fx"], req["meta"]["user"], seed_db(ctx)
    if not name.startswith("r ") or ok(dj) is None:
        return None
    if name in ("r profile idle", "r jobs idle", "r job idle", "r analytics idle"):
        fine = user == fx["idle"][0] and mentor_row(db, user) == ["0"] and says(rs, 400, IDLE) \
            and rs["json"].get("statusCode") == 403
        return "W4-COM-24" if fine else None
    if name == "r applicants mentor":
        fine = user == fx["mentor"][0] and mentor_row(db, user) == ["1"] and says(rs, 400, OWNER_ONLY) \
            and rs["json"].get("statusCode") == 403
        return "W4-COM-24" if fine else None
    if name == "r job mentor hidden":
        job = job_row(db, fx["hidden_job"])
        fine = user == fx["mentor"][0] and job is not None and job[0] != "Active" and job[2] != user \
            and says(rs, 400, JOB_GONE) and rs["json"].get("statusCode") == 404 and ok(dj)["id"] == fx["hidden_job"]
        return "W4-COM-24" if fine else None
    if name == "r applicants deleted job":
        job = job_row(db, fx["deleted_job"])
        fine = user == fx["deleted_owner"][0] and job is not None and job[1] == "1" \
            and says(rs, 400, JOB_GONE) and rs["json"].get("statusCode") == 404
        return "W4-COM-8: the applicants of a deleted job are not found" if fine else None
    return None


RULES = (("W4-COM-24", r_refused_reads), ("W1-B12", r_listed), ("W4-COM-22", r_company_jobs),
         ("W4-COM-15", r_summary), ("W4-COM-5", r_detail)) + rules_companies_writes.RULES \
    + rules_companies_more.RULES + rules_companies_more_writes.RULES + rules_career_lab.RULES
