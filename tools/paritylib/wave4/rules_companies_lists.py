"""INTENDED rules for wave 4b's `co:` write-phase reads (lists, details and view counts after the writes); named in
`rules_companies_writes`' docstring. The setup's rows are gone at replay time, so these compare the two answers
with what the earlier writes left (`companies_core` tables, the request bodies).
"""

from __future__ import annotations

from ..core import norm
from .b_common import mark
from .companies_core import JOBS, LINKS
from .rules_answers import canon, delta, ok, says, unchanged, unmasked

JOB_TYPES = ("Hybrid", "Full-Time", "Remote", "Part-Time", "Internship", "Gig")


def short(req: dict) -> str:
    return req["name"].removeprefix("co:")


def data(res: dict) -> list[dict]:
    return (ok(res) or {}).get("data") or []


def count(res: dict) -> int:
    return (ok(res) or {}).get("pagination", {}).get("count", -1)


# `companies_core_writes.MASK` beyond `common.NEW`: values each server makes for itself
MASKED = ("company_id", "verified_at", "revoked_at", "approved_at", "verification_requested_at", "verified_since",
          "deleted_at")


def plain(row: dict, **fix) -> str:
    return canon(norm(unmasked({k: v for k, v in {**row, **fix}.items() if k not in MASKED})))


def by_title(rows: list[dict]) -> dict[str, dict]:
    return {r["title"]: r for r in rows}


def newest_first(rows: list[dict], at: str) -> bool:
    keys = [(r[at], r["id"]) for r in rows]
    return all(a[0] > b[0] or (a[0] == b[0] and a[1] < b[1]) for a, b in zip(keys, keys[1:]))


def company_jobs(req, dj, rs, m: str) -> str | None:
    """`w jobs` (by title) and `w jobs unordered` (newest first): Django's rows but the job Rust refused."""
    refused = f"{m} co job bad rule"  # W4-COM-7: Rust refused it
    theirs, mine = by_title(data(dj)), by_title(data(rs))
    if count(dj) - count(rs) != 1 or refused in mine or any(plain(theirs[t]) != plain(r) for t, r in mine.items()
                                                             if t in theirs):
        return None
    if short(req) == "w jobs":  # sortBy=title: Rust's page is Django's without the refused job, then the next title
        left = [r for r in data(dj) if r["title"] != refused]
        titles = [r["title"] for r in data(rs)]
        fine = refused in theirs and titles[:len(left)] == [r["title"] for r in left] and titles == sorted(titles)
        return "W4-COM-22, W4-COM-7: by title, then id; the refused job is not there" if fine else None
    rows = data(rs)  # Django's page is any 5 jobs: the ones it shows and Rust does not are older than Rust's last
    last = (rows[-1]["created_at"], rows[-1]["id"]) if rows else None
    after = lambda r: r["created_at"] < last[0] or (r["created_at"] == last[0] and r["id"] > last[1])  # noqa: E731
    older = all(t == refused or after(r) for t, r in theirs.items() if t not in mine)
    fine = last is not None and newest_first(rows, "created_at") and older and len(rows) == len(data(dj))
    return "W4-COM-22: newest first, then id" if fine else None


def r_lists(req, dj, rs, diffs, ctx):
    name, fx, seed = short(req), req["meta"]["fx"], req["meta"]["seed"]
    m = mark(seed)
    if ok(dj) is None or ok(rs) is None or req["method"] != "GET" or not unchanged(diffs, "co"):
        return None
    if name in ("w jobs", "w jobs unordered"):
        return company_jobs(req, dj, rs, m)
    if name == "w applicants unordered":
        rows = data(rs)
        fine = sorted(map(plain, data(dj))) == sorted(map(plain, rows)) and newest_first(rows, "applied_at") \
            and count(dj) == count(rs)
        return "W4-COM-22: newest first, then id" if fine else None
    if name == "w public acme jobs":
        # W4-COM-8: the expired job is not listed; W4-COM-24: Rust kept `edit` active and `delm` (the mentor's edit
        # and delete were refused); W4-COM-4: no revision note on a public list
        theirs, mine = by_title(data(dj)), by_title(data(rs))
        want = sorted((set(theirs) - {f"{m} co job expired"}) | {f"{m} co job edit", f"{m} co job delm"})
        fine = (expired_setup("expired") and [r["title"] for r in data(rs)] == want
                and all(plain(theirs[t], rejection_reason=None) == plain(r) for t, r in mine.items() if t in theirs)
                and all(r["rejection_reason"] is None and r["status"] == "Active" for r in data(rs)))
        return "W4-COM-8, W4-COM-24, W4-COM-4: the listed jobs Rust kept, by title" if fine else None
    if name == "w job detail co-admin":
        note = f"{m} co add the stipend"  # `w job changes`, cleared by `w job approve revised`
        fine = ok(dj).get("rejection_reason") == note and ok(rs).get("rejection_reason") is None \
            and plain(ok(dj), rejection_reason=None) == plain(ok(rs)) and ok(rs)["id"] == fx["jobs"]["p3"]
        return "W4-COM-4: approval cleared the revision note" if fine else None
    if name == "w profile dual":
        links = [(n, k) for n, k in enumerate(LINKS) if LINKS[k][1] == "dual" and LINKS[k][2] == "Accepted"]
        newest = LINKS[max(links)[1]][0]  # answered at 10:<n>: the highest n answered last
        mine = {LINKS[k][0] for _, k in links}
        fine = (req["meta"]["user"] == fx["dual"][0] and ok(rs).get("name") == f"{m} co {newest}"
                and ok(dj).get("name") in {f"{m} co {c}" for c in mine})
        return "W4-COM-2: the newest answered co-admin link's company" if fine else None
    return None


def expired_setup(key: str) -> bool:
    return JOBS[key][3] is not None and JOBS[key][3] < 0


def r_lowercase(req, dj, rs, diffs, ctx):
    if short(req) != "w job lowercase type" or ok(dj) is None or ok(rs) is None:
        return None
    sent = req["body"]
    kind = [t for t in JOB_TYPES if t.lower() == sent["job_type"].lower()]
    fine = (kind and ok(rs)["job_type"] == kind[0] and ok(rs)["duration_unit"] == sent["duration_unit"].lower()
            and ok(dj)["job_type"] == sent["job_type"] and ok(dj)["duration_unit"] == sent["duration_unit"]
            and {d["path"] for d in diffs} == {".response.job_type", ".response.duration_unit"})
    return "W4-COM-6: stored and echoed in canonical form" if fine else None


TRACKED, AGAIN = "Job view tracked successfully.", "Job view already tracked recently."


def r_views(req, dj, rs, diffs, ctx):
    """W4-COM-27 (confidential notes)."""
    name, seed = short(req), req["meta"]["seed"]
    hop = f"10.7{seed}.2.5"
    if name == "w view forwarded again":
        got = delta(diffs, "co")
        if got is None or not unchanged(diffs, "co") or not says(dj, 200, TRACKED) or not says(rs, 200, AGAIN):
            return None
        before, after = got[0]["removed"], got[0]["added"]
        bump = (len(before) == len(after) == 1 and before[0][1] == after[0][1] == f"{mark(seed)} co job open"
                and int(after[0][2].split("/")[3]) == int(before[0][2].split("/")[3]) + 1)
        return "W4-COM-27" if bump and req["client"].split(",")[-1].strip() == hop else None
    if name in ("w analytics", "w analytics mentor"):
        a, b = ok(dj), ok(rs)
        if a is None or b is None:
            return None
        rate = lambda r: (round(r["total_applications"] / r["total_views"] * 100, 2)  # noqa: E731
                          if r["total_views"] else 0.0)
        rest = {k: v for k, v in a.items() if k not in ("total_views", "conversion_rate_percentage")} == {
            k: v for k, v in b.items() if k not in ("total_views", "conversion_rate_percentage")}
        # the setup's count, then the three views of the run Rust counted; Django's is one more
        start = list(JOBS).index("open")
        fine = (rest and b["total_views"] == start + 3 and a["total_views"] == b["total_views"] + 1
                and a["conversion_rate_percentage"] == rate(a) and b["conversion_rate_percentage"] == rate(b))
        return "W4-COM-27" if fine else None
    return None
