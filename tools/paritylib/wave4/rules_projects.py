"""Wave 4a rules: dashboard projects (`pj:`), written from the 2026-12-25 run (bde206e, seeds 1 and 2) and, for the
reads of the repaired seed (`tools/parity_seed_fix.py`), from the code and the copies.

Read phase, checked against the copies:
- `W4-PRJ-1` the 8 method/path pairs Django routes and cannot serve: Django's 500, Rust's 405 envelope;
- `W4-PRJ-2` an unknown or missing project (detail, edit, vote): 400 "project not found" where Django answered 500,
  the id in no project and no row changed;
- `W4-PRJ-11` a draft read by someone who is neither its owner nor a member: 400 "project not found" (the copy holds
  it as a draft of someone else);
- `W4-PRJ-16-detail` a project's detail and members: the same project (`project_why`), each child list in Rust's
  order read from the copy (links by position, then time and id; the others by time, then id), where Django
  orders by time alone or (skills, images) not at all;
- `W4-PRJ-16-list` the list: each server's page (rows, order, pagination) recomputed from its copy, Rust's with
  `?status=` narrowed to what the viewer may see (`W4-PRJ-11`), each project both pages show alike as in the detail.
Write phase: `rules_projects_writes` (its docstring names those rules). Problem statements: `rules_statements`.
"""

from __future__ import annotations

import collections
import re
import urllib.parse

from ..core import rust_fold, sql
from ..wave3.rules_regions import page, path_query
from .rules_answers import NOT_ALLOWED, django_failed, envelope_only, ok, same_multiset, says
from .rules_projects_writes import RULES as WRITE_RULES
from .rules_projects_writes import project_why, reason
from .rules_statements import RULES as STATEMENT_RULES
from .rules_statements import lit

UUID = re.compile(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")
# W4-PRJ-1: (method, path shape) of the 8 pairs.
BROKEN = {("DELETE", "<p>/members/"), ("GET", "<p>/members/<id>/"), ("POST", "<p>/members/<id>/"), ("DELETE", "vote/"),
          ("POST", "vote/<id>/"), ("PUT", "comment/"), ("DELETE", "comment/"), ("POST", "comment/<id>/")}
NOT_FOUND = "project not found"
MEDIA = "/muback-media/"
# key -> (the column an item names its row by, the table, Rust's order): `render.rs` reads the children so.
ORDER = {"links": ("id", "project_links", "position, created_at, id"),
         "skills": ("skill_id", "project_skill_link", "created_at, id"),
         "members": ("id", "project_members", "created_at, id"),
         "votes": ("id", "projects_votes", "created_at, id"),
         "comments": ("id", "projects_comments", "created_at, id"),
         "images": ("image", "project_images", "created_at, id")}


def tail(req: dict) -> str:
    return path_query(req)[0].split("/dashboard/projects/", 1)[1]


def shape(path: str) -> str:
    """A path with its first id `<p>` when it leads, every other id `<id>`."""
    path = re.sub("^" + UUID.pattern, "<p>", path)
    return UUID.sub("<id>", path)


def r_broken_pairs(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("pj:405 "):
        return None
    fine = ((req["method"], shape(tail(req))) in BROKEN and django_failed(dj)
            and says(rs, 405, NOT_ALLOWED.format(req["method"])) and envelope_only(diffs))
    return "W4-PRJ-1: a pair Django cannot serve answers 405" if fine else None


def project_of(req: dict) -> str | None:
    """The project a request names: the path's leading id, else the body's `project`."""
    lead = UUID.match(tail(req))
    if lead:
        return lead.group(0)
    data = req.get("body")
    return data.get("project") if isinstance(data, dict) else None


def r_unknown(req, dj, rs, diffs, ctx):
    if req["name"] not in ("pj:detail unknown", "pj:w edit unknown", "pj:w vote unknown project", "pj:w vote no project"):
        return None
    pid = project_of(req)
    gone = pid is None or not sql(ctx["args"].rs_db, "SELECT 1 FROM projects WHERE id = %s", pid)
    rows_same = not any(d["path"].startswith("<rows:") for d in diffs)
    fine = gone and django_failed(dj) and says(rs, 400, NOT_FOUND) and envelope_only(diffs) and rows_same
    return "W4-PRJ-2: an unknown or missing project is 400" if fine else None


def r_hidden_draft(req, dj, rs, diffs, ctx):
    if req["name"] != "pj:detail draft":
        return None
    pid, viewer, db = project_of(req), req["meta"]["user"], ctx["args"].rs_db
    rows = sql(db, """SELECT p.status, p.created_by, (SELECT COUNT(*) FROM project_members m
                      WHERE m.project_id = p.id AND m.user_id = %s) FROM projects p WHERE p.id = %s""", viewer, pid)
    theirs = (ok(dj) or {}).get("Project") or {}
    fine = (rows and rows[0][0] == "draft" and rows[0][1] != viewer and rows[0][2] == "0"
            and theirs.get("id") == pid and theirs.get("status") == "draft" and says(rs, 400, NOT_FOUND)
            and envelope_only(diffs))
    return "W4-PRJ-11" if fine else None


def child_orders(db: str, ids: list[str]) -> dict[tuple[str, str], list]:
    """(project, key) -> the copy's child rows of the projects, as Rust orders them."""
    out: dict[tuple[str, str], list] = collections.defaultdict(list)
    if not ids:
        return out
    within = ", ".join(lit(i) for i in ids)
    for key, (col, table, order) in ORDER.items():
        for pid, v in sql(db, f"SELECT project_id, {col} FROM {table} WHERE project_id IN ({within}) ORDER BY {order}"):
            out[pid, key].append(None if key == "images" and v in ("", "NULL") else v)
    return out


def named(item: dict, key: str) -> list:
    field = "id" if key != "images" else "image"
    got = [x[field] for x in item[key]]
    return [urllib.parse.unquote(u).removeprefix(MEDIA) if u else None for u in got] if key == "images" else got


def rust_ordered(item: dict, orders: dict) -> bool:
    """Rust's project lists each child of the copy, in Rust's order."""
    return all(named(item, key) == orders[item["id"], key] for key in ORDER)


def r_detail(req, dj, rs, diffs, ctx):
    name = req["name"]
    if not name.startswith(("pj:detail ", "pj:members ")):
        return None
    db = ctx["args"].rs_db
    theirs, got = ok(dj), ok(rs)
    if theirs is None or got is None:
        return None
    if name.startswith("pj:members "):
        pid, mine, all_of = project_of(req), got.get("Members"), theirs.get("Members")
        rows = [r[0] for r in sql(db, "SELECT id FROM project_members WHERE project_id = %s ORDER BY created_at, id",
                                  pid or "")]
        fine = (isinstance(mine, list) and isinstance(all_of, list) and [m["id"] for m in mine] == rows
                and same_multiset(mine, all_of) and set(got) == set(theirs) == {"Members"})
        return reason({"W4-PRJ-16"}, "the same members, oldest first, then id") if fine else None
    p, q = got.get("Project"), theirs.get("Project")
    if not p or not q or set(got) != set(theirs):
        return None
    why = project_why(q, p, masked=False)
    fine = bool(why) and rust_ordered(p, child_orders(db, [p["id"]]))
    return reason(why, "the same project, each child list in Rust's order") if fine else None


def projects_of(db: str) -> list[dict]:
    """Every project of a copy with what the list filters on."""
    members, upvotes = collections.defaultdict(set), collections.Counter()
    for pid, uid in sql(db, "SELECT project_id, IFNULL(user_id, '') FROM project_members"):
        members[pid].add(uid)
    for (pid,) in sql(db, "SELECT project_id FROM projects_votes WHERE vote = 'upvote'"):
        upvotes[pid] += 1
    rows = sql(db, """SELECT p.id, p.title, p.description, p.status, p.created_by, p.created_at, cu.id IS NOT NULL
                      FROM projects p LEFT JOIN user cu ON cu.id = p.created_by""")
    return [{"id": r[0], "title": r[1], "description": r[2], "status": r[3], "created_by": r[4], "created_at": r[5],
             "has_creator": r[6] == "1", "members": members[r[0]], "upvotes": upvotes[r[0]]} for r in rows]


def listed(projects: list[dict], q: dict, viewer: str, narrow: bool) -> list[dict]:
    """The list's rows for a query without `muid`, in the list's order; `narrow` is Rust's: a `status` shows only
    what the viewer may see (W4-PRJ-11)."""
    by, status, text = q.get("created_by") or None, q.get("status") or None, q.get("search") or None
    out = []
    for p in projects:
        if by and p["created_by"] != by:
            continue
        if status:
            if p["status"].casefold() != status.casefold():
                continue
            if narrow and not (p["status"] == "published" or viewer in (p["created_by"], *p["members"])):
                continue
        elif by != viewer and p["status"] != "published":
            continue
        if text and rust_fold(text) not in rust_fold(p["title"]) and rust_fold(text) not in rust_fold(p["description"]):
            continue
        out.append(p)
    sort = q.get("sortBy") or ""
    out.sort(key=lambda p: p["id"])
    if sort.lstrip("-") == "upvotes":
        out.sort(key=lambda p: p["created_at"], reverse=True)
        out.sort(key=lambda p: p["upvotes"], reverse=sort.startswith("-"))
    elif sort.lstrip("-") == "created_at":
        out.sort(key=lambda p: p["created_at"], reverse=sort.startswith("-"))
    else:
        out.sort(key=lambda p: p["created_at"], reverse=True)
    return out


def shown(item: dict, p: dict) -> bool:
    """A list item as the copy holds its row."""
    return (item["id"] == p["id"] and item["title"] == p["title"] and item["status"] == p["status"]
            and item["created_by_id"] == p["created_by"])


def r_list(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("pj:list"):
        return None
    _, q = path_query(req)
    theirs, got, a, viewer = ok(dj), ok(rs), ctx["args"], req["meta"]["user"]
    if "muid" in q or theirs is None or got is None or viewer is None:
        return None
    mine, pagination = page(listed(projects_of(a.rs_db), q, viewer, narrow=True), q)
    django, dj_pagination = page(listed(projects_of(a.dj_db), q, viewer, narrow=False), q)
    items, dj_items = got["data"]["Projects"], theirs["data"]["Projects"]
    if not (got["pagination"] == pagination and len(items) == len(mine) and all(map(shown, items, mine))
            and theirs["pagination"] == dj_pagination and [p["id"] for p in dj_items] == [p["id"] for p in django]):
        return None
    why = set() if [p["id"] for p in mine] == [p["id"] for p in django] else {"W4-PRJ-11"}
    if why and "status" not in q:
        return None
    theirs_by_id, orders = {p["id"]: p for p in dj_items}, child_orders(a.rs_db, [p["id"] for p in items])
    for item in items:
        alike = project_why(theirs_by_id[item["id"]], item, masked=False) if item["id"] in theirs_by_id else set()
        if alike is None or not rust_ordered(item, orders):
            return None
        why |= alike
    return reason(why, "each server's page from its copy, Rust's narrowed to what the viewer may see") if why else None


RULES = ((("W4-PRJ-1", r_broken_pairs), ("W4-PRJ-2", r_unknown), ("W4-PRJ-11", r_hidden_draft),
          ("W4-PRJ-16-detail", r_detail), ("W4-PRJ-16-list", r_list)) + WRITE_RULES + STATEMENT_RULES)
