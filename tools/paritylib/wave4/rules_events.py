"""Wave 4a rules: dashboard events (`ev:`), written from the 2026-12-25 run (bde206e, seeds 1 and 2).

Read phase, recomputed from the Rust copy (`rules_events_facts` holds the port's rules as SQL):
- `W4-EVT-17` joining links: the only differences are links Rust leaves out, and every row of Rust's answer shows
  its stored link (on the detail also its registration URL) exactly when the viewer registers for it: a published
  or ongoing event whose karma gate the viewer's wallet meets;
- `W4-EVT-15` the plain list: Rust's count is the active events the viewer sees through verified organisation links
  and active IG links, Django's the same over every IG link; the rows follow the link rule;
- `W4-EVT-1` a bad `start_date`/`end_date` (Django's 500): Rust's page is the unfiltered list, recomputed (the
  viewer's college first, then start and id; the featured list by id);
- `W4-EVT-16` the detail: "Event not found." for a viewer who is neither an Admin nor a manager, of a deleted,
  draft or rejected event or one the visibility rule hides; the scoped feeds: Rust's page is the entity's active
  events under the visibility rule, in id order, and Django's count is the same without it;
- `W4-EVT-12` the calendar refuses 94 days; the collaboration pickers are the recomputed rows by name (title), then
  id, and Django's rows are the same ones when all fit in 20; `my-invites/` for an Admin lists only the pending
  invites the responder rule lets them answer;
- `W1-B38` collaborators by when they were invited, then id; Django's are the same rows;
- `W4-EVT-27` the calendar's entries with the same start and end are ordered by id; Django's are the same rows.
Write phase: `rules_events_writes` (its docstring names those rules).
"""

from __future__ import annotations

import datetime as dt
import re

from ..core import sql
from ..wave3.rules_regions import page, path_query
from . import rules_events_facts as f
from .rules_answers import body, django_failed, envelope_only, general, ok, same_multiset, says
from .rules_events_writes import RULES as WRITE_RULES
from .rules_real_data import EVENT_RULES as REAL_DATA_RULES

E = "/api/v1/dashboard/events/"
LINK = re.compile(r"\.response(\.data\[\d+\])?\.(venue\.venue_online_link|registration_url)")
NOT_FOUND = "Event not found."


def tail(req: dict) -> str:
    return path_query(req)[0].split(E, 1)[1]


def body_diffs(diffs: list[dict]) -> list[dict]:
    return [d for d in diffs if not d["path"].startswith("<rows:")]


def links_only(diffs: list[dict]) -> bool:
    """Every difference is a link Django shows and Rust leaves out."""
    found = body_diffs(diffs)
    return bool(found) and all(LINK.fullmatch(d["path"]) and d["dj"] is not None and d["rs"] is None for d in found)


def r_links(req, dj, rs, diffs, ctx):
    name = req["name"]
    pages = ("ev:list", "ev:featured", "ev:is-featured", "ev:detail")
    if req["method"] != "GET" or not name.startswith(pages) or name.startswith("ev:w "):
        return None
    if ok(dj) is None or ok(rs) is None or not links_only(diffs):
        return None
    db, uid, detail = ctx["args"].rs_db, req["meta"]["user"], name.startswith("ev:detail")
    items = [ok(rs)] if detail else ok(rs)["data"]
    if uid is None or f.is_admin(db, uid) or (detail and f.manages(db, uid, items[0]["id"])):
        return None
    return "W4-EVT-17: links follow the registration rule" if f.links_follow_rule(db, uid, items, detail) else None


def r_inactive_ig(req, dj, rs, diffs, ctx):
    if req["name"] != "ev:list cl" or path_query(req)[1] or ok(dj) is None or ok(rs) is None:
        return None
    rest = [d for d in body_diffs(diffs) if not d["path"].startswith(".response.pagination.")]
    if rest and not links_only(rest):
        return None
    db, uid = ctx["args"].rs_db, req["meta"]["user"]
    mine, theirs = f.visible(uid), f.visible(uid, active_igs=False)
    n_rs, n_dj = f.count(db, f"{f.ACTIVE} AND {mine[0]}", mine[1]), f.count(db, f"{f.ACTIVE} AND {theirs[0]}", theirs[1])
    pagination = page([{}] * n_rs, {})[1]
    fine = (ok(rs)["pagination"] == pagination and ok(dj)["pagination"]["count"] == n_dj and n_dj > n_rs
            and f.links_follow_rule(db, uid, ok(rs)["data"]))
    return f"W4-EVT-15: {n_dj - n_rs} event(s) seen only through inactive IG links; W4-EVT-17 links" if fine else None


def r_bad_dates(req, dj, rs, diffs, ctx):
    if req["method"] != "GET" or not req["name"].startswith(("ev:list?", "ev:featured?")):
        return None
    q = path_query(req)[1]
    if set(q) - {"start_date", "end_date"}:
        return None
    if not django_failed(dj) or ok(rs) is None:
        return None
    db, uid, featured = ctx["args"].rs_db, req["meta"]["user"], req["name"].startswith("ev:featured")
    vis = f.visible(uid)
    where, args = f"{f.ACTIVE} AND {vis[0]}" + (" AND e.is_featured = 1" if featured else ""), vis[1]
    home = None if featured else f.college(db, uid)
    order, oargs = ("(e.organiser_org_id <=> %s) DESC, e.start_datetime, e.id", [home]) if home else ("e.id", [])
    ids = [r[0] for r in sql(db, f"SELECT e.id FROM events e WHERE {where} ORDER BY {order}", *args, *oargs)]
    chunk, pagination = page([{"id": i} for i in ids], {})
    text = ["Featured events retrieved."] if featured else []
    fine = ([i["id"] for i in ok(rs)["data"]] == [c["id"] for c in chunk] and ok(rs)["pagination"] == pagination
            and general(rs) == text and f.links_follow_rule(db, uid, ok(rs)["data"]))
    return "W4-EVT-1: a bad date is ignored; the page is the unfiltered list" if fine else None


def r_detail_hidden(req, dj, rs, diffs, ctx):
    if req["method"] != "GET" or not req["name"].startswith("ev:detail ") or ok(dj) is None:
        return None
    if not says(rs, 400, NOT_FOUND) or not envelope_only(diffs):
        return None
    db, uid, eid = ctx["args"].rs_db, req["meta"]["user"], tail(req).strip("/")
    known = f.facts(db, [eid]).get(eid)
    if known is None or uid is None or f.is_admin(db, uid) or f.manages(db, uid, eid) or "pending" in known["status"]:
        return None
    vis = f.visible(uid)
    hidden = (not known["live"] or known["status"] in ("draft", "rejected")
              or not f.count(db, f"e.id = %s AND {vis[0]}", [eid, *vis[1]]))
    return f"W4-EVT-16: a {known['status']} event the caller may not see" if hidden else None


def feed(path: str, q: dict[str, str]) -> tuple[str, list[str]] | None:
    """The entity condition of a scoped feed (dash/scoped.rs)."""
    cluster = "e.organiser_ig_id IN (SELECT id FROM interest_group WHERE LOWER(category) = LOWER(%s))"
    parts = path.strip("/").split("/")
    if parts[:2] == ["ig", "cluster"] and len(parts) == 3:
        return cluster, [parts[2]]
    if len(parts) != 2:
        return None
    kind, ident = parts
    cond = {"ig": ("(e.organiser_ig_id = %s OR e.scope_ig_id = %s)", [ident, ident]),
            "campus": ("(e.scope_org_id = %s OR e.organiser_org_id = %s)", [ident, ident]),
            "campus-ig": ("e.organiser_ci_id = %s", [ident]),
            "company": ("e.organiser_org_id = %s AND e.organiser_type = 'company'", [ident])}.get(kind)
    if cond and kind == "campus" and q.get("cluster"):
        return f"{cond[0]} AND {cluster}", [*cond[1], q["cluster"]]
    return cond


def r_scoped(req, dj, rs, diffs, ctx):
    if req["method"] != "GET" or not req["name"].startswith("ev:scoped ") or ok(dj) is None or ok(rs) is None:
        return None
    path, q = path_query(req)
    cond = feed(path.split(E, 1)[1], q)
    if cond is None or q.get("search") or q.get("sortBy"):
        return None
    db, uid = ctx["args"].rs_db, req["meta"]["user"]
    vis = f.visible(uid)
    ids, pagination = f.paged(db, f"{cond[0]} AND {f.ACTIVE} AND {vis[0]}", [*cond[1], *vis[1]], "e.id", q)
    every = f.count(db, f"{cond[0]} AND {f.ACTIVE}", cond[1])
    fine = ([i["id"] for i in ok(rs)["data"]] == ids and ok(rs)["pagination"] == pagination
            and ok(dj)["pagination"]["count"] == every and f.links_follow_rule(db, uid, ok(rs)["data"]))
    return f"W4-EVT-16: the feed shows {pagination['count']} of the entity's {every} active events" if fine else None


def r_calendar(req, dj, rs, diffs, ctx):
    if req["method"] != "GET" or not req["name"].startswith("ev:calendar "):
        return None
    q = path_query(req)[1]
    start, end = (dt.date.fromisoformat(q[k]) for k in ("start_date", "end_date"))
    if req["name"] == "ev:calendar 94d":
        fine = ((end - start).days + 1 == 94 and ok(dj) is not None and envelope_only(diffs)
                and says(rs, 400, "Date range must not exceed 93 days."))
        return "W4-EVT-12: the calendar allows 93 days" if fine else None
    if ok(dj) is None or ok(rs) is None:
        return None
    db, uid = ctx["args"].rs_db, req["meta"]["user"]
    vis = f.visible(uid)
    rows = sql(db, f"""SELECT e.id FROM events e WHERE e.deleted_at IS NULL
                       AND e.status IN ('published', 'ongoing', 'completed') AND e.start_datetime < %s
                       AND e.end_datetime > %s AND {vis[0]} ORDER BY e.start_datetime, e.end_datetime, e.id""",
               f"{end + dt.timedelta(days=1)} 00:00:00", f"{start} 00:00:00", *vis[1])
    spans = [(r["start"], r["end"]) for r in ok(dj)]
    fine = ([r["id"] for r in ok(rs)] == [r[0] for r in rows] and same_multiset(ok(dj), ok(rs))
            and spans == sorted(spans))
    return "W4-EVT-27: equal start and end are ordered by id" if fine else None


def picker(db: str, kind: str, q: dict[str, str]) -> list[str]:
    """Every id `kind` of the collaboration targets matches, in Rust's order (dash/invitable.rs)."""
    like = "%" + re.sub(r"([\\%_])", r"\\\1", q.get("search", "").strip()) + "%"
    if kind in ("ig", "campus_ig"):
        chapter = ("EXISTS (SELECT 1 FROM campus_ig_chapter c WHERE c.ig_id = ig.id AND c.org_id = %s AND c.is_active = 1)"
                   if kind == "campus_ig" and q.get("campus_id", "").strip() else "TRUE")
        args = [like] + ([q["campus_id"].strip()] if chapter != "TRUE" else [])
        query = f"SELECT ig.id FROM interest_group ig WHERE ig.name LIKE %s AND {chapter} ORDER BY ig.name, ig.id"
    else:
        args = ["College" if kind == "campus" else "Company", like]
        query = "SELECT o.id FROM organization o WHERE o.org_type = %s AND o.title LIKE %s ORDER BY o.title, o.id"
    return [r[0] for r in sql(db, query, *args)]


def r_pickers(req, dj, rs, diffs, ctx):
    if req["method"] != "GET" or not req["name"].startswith("ev:collab-targets") or ok(dj) is None or ok(rs) is None:
        return None
    q, db = path_query(req)[1], ctx["args"].rs_db
    kinds = [k for k in ("ig", "campus_ig", "campus", "company") if q.get("type", "").strip() in ("", k)]
    for kind in kinds:
        every = picker(db, kind, q)
        mine, theirs = [r["id"] for r in ok(rs)[kind]], [r["id"] for r in ok(dj)[kind]]
        if mine != every[:20]:
            return None
        if not (sorted(theirs) == sorted(mine) if len(every) <= 20 else len(theirs) == 20 and set(theirs) <= set(every)):
            return None
    return "W4-EVT-12: pickers by name (title), then id" if all(d["path"].startswith(
        tuple(f".response.{k}[" for k in kinds)) for d in body_diffs(diffs)) else None


def r_collaborators(req, dj, rs, diffs, ctx):
    name = req["name"]
    if req["method"] != "GET" or not name.startswith(("ev:manage-detail ", "ev:collaborators ")) or name.startswith("ev:w "):
        return None
    if ok(dj) is None or ok(rs) is None:
        return None
    detail = name.startswith("ev:manage-detail")
    mine, theirs = (ok(rs)["collaborators"], ok(dj)["collaborators"]) if detail else (ok(rs), ok(dj))
    if detail and not all(d["path"].startswith(".response.collaborators[") for d in body_diffs(diffs)):
        return None
    eid = tail(req).split("/")[1]
    rows = sql(ctx["args"].rs_db, f"""SELECT ec.id FROM events_connection ec WHERE ec.event_id = %s
                                      AND ec.entity_type IN ({', '.join(f"'{c}'" for c in f.COLLABS)})
                                      ORDER BY ec.created_at, ec.id""", eid)
    shown = {c["id"] for c in mine}
    fine = same_multiset(theirs, mine) and [c["id"] for c in mine] == [r[0] for r in rows if r[0] in shown]
    return "W1-B38: collaborators by when they were invited, then id" if fine else None


def r_my_invites_admin(req, dj, rs, diffs, ctx):
    asked = req["name"] in ("ev:my-invites admin", "ev:w my-invites iglead", "ev:w my-invites cl")
    if not asked or ok(dj) is None or not says(rs, 200, "Pending invites retrieved."):
        return None
    db, uid = ctx["args"].rs_db, req["meta"]["user"]
    cache: dict[tuple, set[str]] = {}
    expected = []
    for iid, kind, entity, campus in f.pending_invites(db):
        key = (kind, entity, None if campus == "NULL" else campus)
        if key not in cache:
            cache[key] = f.responders(db, *key)
        if uid in cache[key]:
            expected.append(iid)
    fine = f.is_admin(db, uid) and [r["id"] for r in body(rs)] == expected[:500] and len(ok(dj)) >= len(expected)
    return f"W4-EVT-12: an Admin answers {len(expected)} of the pending invites by the responder rule" if fine else None


RULES = (("W4-EVT-17", r_links), ("W4-EVT-15", r_inactive_ig), ("W4-EVT-1", r_bad_dates),
         ("W4-EVT-16", r_detail_hidden), ("W4-EVT-16-feeds", r_scoped), ("W4-EVT-12", r_calendar),
         ("W4-EVT-12-pickers", r_pickers), ("W1-B38", r_collaborators), ("W4-EVT-12-invites", r_my_invites_admin),
         *WRITE_RULES, *REAL_DATA_RULES)
