"""Wave 3 rules: role management (`roles`) and the affiliation routes (`orgs`).

Reads are checked against the Rust copy: `sortBy=members` orders by the verified member count and every sort
ends in `id` (W3-ROL-6), holder rows add `verified` (W3-ROL-19), the affiliation list is for Admins only
(W3-ROL-16). A write Django did and the port refuses (a system role renamed or deleted, a held role or a used
affiliation deleted, an untitled or folded-duplicate role, a bulk removal of a refused role: W3-ROL-2..5, 17,
20 to 23) is accepted only when Rust answered the documented refusal and changed none of the checked rows.
"""

from __future__ import annotations

from ..core import sql
from .rules_regions import ok, page, path_query

MEMBERS = "(SELECT COUNT(*) FROM user_role_link m WHERE m.role_id = r.id AND m.verified = 1)"
SORT = {"title": "r.title", "description": "r.description", "members": MEMBERS, "updated_at": "r.updated_at",
        "created_at": "r.created_at"}
STAMPS = (".response.data.id", ".response.data.created_at", ".response.data.updated_at")


def _general(res: dict) -> list:
    j = res["json"]
    return (j.get("message") or {}).get("general") if isinstance(j, dict) else None


def _rs_rows_changed(diffs: list) -> bool:
    return any(d["path"].startswith("<rows") and (d["rs"]["added"] or d["rs"]["removed"]) for d in diffs)


def role_order(db: str, sort: str) -> list[dict]:
    col = SORT[sort.lstrip("-")]
    order = f"{col} {'DESC' if sort.startswith('-') else 'ASC'}, r.id ASC"
    return [{"id": r[0]} for r in sql(db, f"SELECT r.id FROM role r ORDER BY {order}")]


# name -> (codes, Rust status, the start of Rust's first general message, or a test of the whole answer)
REFUSALS = {
    "ro:create-system-folded": ("W3-ROL-5, 20 to 23", 400, "'admins' is reserved for a system role"),
    "ro:create-duplicate": ("W3-ROL-5", 400, None),
    "ro:create-no-title": ("W3-ROL-5", 400, lambda j: j["message"]["general"] == [{"title": ["This field is required."]}]),
    "ro:rename-system": ("W3-ROL-20 to 23", 400, "The 'W3P"),
    "ro:rename-to-system": ("W3-ROL-5, 20 to 23", 400, "'Campus lead' is reserved for a system role"),
    "ro:patch-unknown": ("W3-ROL-2", 400, "Role not found."),
    "ro:bulk-remove-admins": ("W3-ROL-20 to 23", 400, "The 'Admins' role cannot be removed in bulk"),
    "ro:bulk-remove-mentor": ("W3-ROL-20 to 23", 400, "The 'Mentor' role cannot be removed in bulk"),
    "ro:delete-system": ("W3-ROL-4, 20 to 23", 400, "The 'W3P"),
    "ro:delete-unknown": ("W3-ROL-2", 400, "Role not found."),
    "ro:delete-held": ("W3-ROL-4", 400, None),
    "ro:aff-create-blank": ("W3-ROL-17", 400, None),
    "ro:aff-edit-unknown": ("W3-ROL-2", 400, None),
    "ro:aff-delete-used": ("W3-ROL-3, W3-ORG-8", 400, None),
}


def r_role_reads(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("ro:") or req["method"] != "GET":
        return None
    db = ctx["args"].rs_db
    path, q = path_query(req)
    got, theirs = ok(rs), ok(dj)
    if req["name"] == "ro:aff-list-learner":
        return "W3-ROL-16: the affiliation list is for Admins" if rs["status"] == 403 and dj["status"] == 200 else None
    if got is None or theirs is None:
        return None
    if path.endswith("/dashboard/roles/") and q.get("sortBy", "").lstrip("-") in SORT:
        chunk, pag = page(role_order(db, q["sortBy"]), q)
        mine = got.get("data", [])
        same_rows = all(r == t for r in mine for t in theirs.get("data", []) if t["id"] == r["id"])
        if [r["id"] for r in mine] == [c["id"] for c in chunk] and got["pagination"] == pag and same_rows:
            return "W3-ROL-6: members by the verified count, every sort ending in id"
        return None
    if "/user-role/" in path or "/bulk-assign/" in path:
        role_id = path.rstrip("/").split("/")[-1]
        verified = {r[0] for r in sql(db, "SELECT user_id FROM user_role_link WHERE role_id = %s AND verified = 1", role_id)}
        rows = got.get("data", [])
        flags = all(r.get("verified") == (r["id"] in verified) for r in rows)
        bare = [{k: v for k, v in r.items() if k != "verified"} for r in rows]
        if flags and bare == theirs.get("data") and got.get("pagination") == theirs.get("pagination"):
            return "W3-ROL-19: holder rows add verified"
    return None


def r_role_writes(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("ro:") or req["method"] == "GET":
        return None
    name = req["name"]
    if name in REFUSALS:
        codes, status, want = REFUSALS[name]
        if rs["status"] != status or _rs_rows_changed(diffs):
            return None
        general = _general(rs) or [""]
        if callable(want):
            fine = want(rs["json"])
        else:
            fine = want is None or (isinstance(general[0], str) and general[0].startswith(want))
        return f"{codes}: refused, nothing changed" if fine else None
    if name == "ro:patch-created-by" and dj["status"] == 500 and rs["status"] == 200 and not _rs_rows_changed(diffs):
        got = ok(rs)["data"]
        creator = sql(ctx["args"].rs_db, """SELECT u.full_name FROM role r JOIN user u ON u.id = r.created_by
                                            WHERE r.id = %s""", got["id"])
        return "W3-ROL-5: created_by in a body is ignored" if creator and got["created_by"] == creator[0][0] else None
    paths = {d["path"] for d in diffs}
    if name in ("ro:create", "ro:rename") and rs["status"] == dj["status"] == 200 and paths <= set(STAMPS):
        got = ok(rs)["data"]
        row = sql(ctx["args"].rs_db, "SELECT title FROM role WHERE id = %s", got["id"])
        return "W3-ROL-5: the saved row's own id and times" if row and row[0][0] == got["title"] else None
    return None


RULES = [("W3-ROL-reads", r_role_reads), ("W3-ROL-writes", r_role_writes)]
