"""Wave 3 rules: campus role writes (`campus::manage`, requests `cr:`).

Reads are checked against the Rust copy: the execom lists the held Campus Lead, Lead Enabler and execom-flagged
links of the college's current members, by link id (W3-CMP-8); the member search takes current members, by name
then id; the role directory leaves out every fixed title and interest-group pattern and Lead Enabler; the IG
lead seats come in code order. A refusal Django answered otherwise (a 500, a 400 where Rust says 403, a method
combination Rust does not serve) is accepted only when Rust gave the documented answer and changed none of the
checked rows.
"""

from __future__ import annotations

import re
from pathlib import Path

from ..core import sql
from .campus_reads import C
from .rules_campus import NOT_STAFF, _general
from .rules_regions import ok, path_query

_ROLE_RS = Path(__file__).resolve().parents[3] / "crates" / "platform" / "src" / "permission_role.rs"
FIXED = set(re.findall(r'"([^"]+)"', _ROLE_RS.read_text().split("pub const FIXED")[1].split("];")[0]))
IG_SUFFIXES = (" iglead", " campusiglead", " campusigcolead", " campuslead", " clusteriglead")
assert "Campus Lead" in FIXED and len(FIXED) == 24, "FIXED parsed from permission_role.rs"

CURRENT = """u.id IN (SELECT m.user_id FROM user_organization_link m JOIN organization mo ON mo.id = m.org_id
    JOIN user mu ON mu.id = m.user_id WHERE mo.org_type = 'College' AND m.org_id = %s AND m.verified = 1
    AND m.is_alumni = 0 AND COALESCE(mu.suspended_at, mu.suspended_by) IS NULL AND NOT EXISTS (
      SELECT 1 FROM user_organization_link nl JOIN organization nlo ON nlo.id = nl.org_id
      WHERE nl.user_id = m.user_id AND nl.verified = 1 AND nlo.org_type = 'College'
      AND (nl.created_at > m.created_at OR (nl.created_at = m.created_at AND nl.id > m.id))))"""
HOLDERS = f"""SELECT rl.id, rl.user_id, u.full_name, u.muid, r.title FROM user_role_link rl
    JOIN role r ON r.id = rl.role_id JOIN user u ON u.id = rl.user_id
    WHERE (r.title IN ('Campus Lead', 'Lead Enabler') OR r.is_execom_role = 1)
    AND rl.verified = 1 AND rl.is_active = 1 AND rl.revoked_at IS NULL AND {CURRENT} ORDER BY rl.id"""
SEARCH = f"""SELECT u.id, u.full_name, u.muid FROM user u WHERE {CURRENT}
    AND (u.full_name LIKE %s OR u.muid LIKE %s) ORDER BY u.full_name, u.id LIMIT 20"""

# name -> (codes, Django's status or None for any, Rust's status, Rust's first general message)
REFUSALS = {
    "cr:execom delete bare": ("W3-CMP-1", 400, 405, None),
    "cr:execom get member": ("W3-CMP-1", 500, 405, None),
    "cr:student-type unknown": ("W3-CMP-3", 500, 400, "Student not found"),
    "cr:student-type outsider": ("W3-CMP-3", 500, 400, "Student not found"),
    "cr:roles long": ("W3-CMP-17, role writes", None, 400, "Ensure role_title has no more than 75 characters."),
}


def _rs_rows_changed(diffs: list) -> bool:
    return any(d["path"].startswith("<rows") and (d["rs"]["added"] or d["rs"]["removed"]) for d in diffs)


def _system(title: str) -> bool:
    folded = " ".join(title.split()).casefold()
    return folded in {t.casefold() for t in FIXED} or folded.endswith(IG_SUFFIXES)


def _same_overlap(rows: list, theirs: list) -> bool:
    dj = {r["id"]: r for r in theirs}
    return all(r == dj[r["id"]] for r in rows if r["id"] in dj)


def _execom(db: str, org: str, got: dict, theirs: dict) -> str | None:
    rows = got.get("data", [])
    want = sql(db, HOLDERS, org)
    if [[r["id"], r["user_id"], r["full_name"], r["muid"], r["role_title"]] for r in rows] != want:
        return None
    if not _same_overlap(rows, theirs.get("data", [])):
        return None
    return "W3-CMP-8: held offices of current members, by link id"


def _search(db: str, org: str, q: str, got: dict, theirs: dict) -> str | None:
    rows = got.get("data", [])
    like = f"%{q.strip()}%"
    if [[r["id"], r["full_name"], r["muid"]] for r in rows] != sql(db, SEARCH, org, like, like):
        return None
    return "W3-CMP-8: current members, by name then id" if _same_overlap(rows, theirs.get("data", [])) else None


def _directory(got: dict, theirs: dict) -> str | None:
    mine, dj = got.get("data", []), theirs.get("data", [])
    if mine != sorted(set(mine)) or "Enabler" not in mine or not set(mine) <= set(dj):
        return None
    left_out = set(dj) - set(mine)
    return "W3-CMP-20, -21: offices and seats change through their own routes" if all(map(_system, left_out)) else None


def r_campus_role_reads(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("cr:") or req["method"] != "GET":
        return None
    db, fx = ctx["args"].rs_db, req["meta"]["fx"]
    path, q = path_query(req)
    tail = path.split(C + "/", 1)[1]
    if req["name"] in REFUSALS:
        return _refusal(req, dj, rs, diffs)
    if dj["status"] == 400 and rs["status"] == 403 and req["meta"]["user"] == fx["learner"][0]:
        only = {d["path"] for d in diffs} <= {".status", ".statusCode"}
        return "B-Q9, W3-CMP-17: not staff" if only and _general(rs) == [NOT_STAFF] else None
    got, theirs = ok(rs), ok(dj)
    if got is None or theirs is None:
        return None
    if tail == "execom/":
        return _execom(db, fx["org"], got, theirs)
    if tail == "execom/search/" and q.get("q", "").strip():
        return _search(db, fx["org"], q["q"], got, theirs)
    if tail == "execom/roles/":
        return _directory(got, theirs)
    if tail == "transfer-ig-role/":
        codes = got.get("ig_list")
        fine = codes == sorted(set(codes or [])) and sorted(theirs.get("ig_list") or []) == codes
        return "W3-CMP-4: seat codes in code order" if fine else None
    return None


def _refusal(req, dj, rs, diffs) -> str | None:
    codes, dj_status, rs_status, want = REFUSALS[req["name"]]
    if rs["status"] != rs_status or (dj_status is not None and dj["status"] != dj_status) or _rs_rows_changed(diffs):
        return None
    if want is not None and _general(rs) != [want]:
        return None
    return f"{codes}: refused, nothing changed"


def r_campus_role_writes(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("cr:") or req["method"] == "GET":
        return None
    name = req["name"]
    if name in REFUSALS:
        return _refusal(req, dj, rs, diffs)
    if req["meta"]["user"] == req["meta"]["fx"]["learner"][0] and dj["status"] in (400, 403) and rs["status"] == 403:
        same = _general(rs) == _general(dj)
        return "B-Q9, W3-CMP-17: not campus staff, nothing changed" if same and not _rs_rows_changed(diffs) else None
    if name in ("cr:roles create", "cr:roles again") and dj["status"] == rs["status"] == 200:
        paths = {d["path"] for d in diffs}
        got = ok(rs) or {}
        row = sql(ctx["args"].rs_db, "SELECT title FROM campus_execom_role WHERE id = %s", str(got.get("id")))
        fine = paths <= {".response.id"} and row and row[0][0] == got.get("title")
        return "W3-CMP-17, role writes: the copy's own row id" if fine else None
    return None


RULES = [("W3-CMP-role-reads", r_campus_role_reads), ("W3-CMP-role-writes", r_campus_role_writes)]
