"""Wave 3 rules: the enabler workspace (`campus::enabler`), each answer computed from the Rust copy.

An Enabler's campuses are their verified College links (owner default E-Q2; W3-ENH-4, 15); students are the
campuses' members, each once, the Enabler left out, wallets summed once (W3-ENH-2, 3); notes are the caller's
own, newest first then by id (W3-ENH-9), readable and deletable after a link goes; PATCH edits by `note_id`
(W3-ENH-1); POST and PATCH answer the note (W3-ENH-8). A difference is accepted only when Rust's answer (and,
for writes, the rows it changed) equals what these definitions give.
"""

from __future__ import annotations

from ..core import sql
from .rules_regions import ACTIVE, ok, page, path_query

CODES = "W3-ENH-1..4, 6..9, 15"
CAMPUS_KEYS = ("id", "college_name", "campus_code", "zone", "org_type")
NOTE_KEYS = ("id", "enabler_name", "note", "status", "priority", "follow_up_date", "created_at", "updated_at")
NOT_ASSIGNED = "Not assigned to this campus"


def _null(v):
    return None if v == "NULL" else v


def _like(text: str) -> str:
    return "%" + text.replace("\\", "\\\\").replace("%", "\\%").replace("_", "\\_") + "%"


def campuses(db: str, uid: str, q: dict[str, str] | None = None) -> list[dict]:
    """The caller's verified College links' colleges, by title then id, searched by title and code."""
    q = q or {}
    where, args = "mo.org_type = 'College' AND mo.id IN (SELECT org_id FROM user_organization_link WHERE user_id = %s AND verified = 1)", [uid]
    if q.get("search"):
        where += " AND (mo.title LIKE %s OR mo.code LIKE %s)"
        args += [_like(q["search"])] * 2
    rows = sql(db, f"""SELECT mo.id, mo.title, mo.code, mz.name, mo.org_type FROM organization mo
                       LEFT JOIN district md ON md.id = mo.district_id LEFT JOIN zone mz ON mz.id = md.zone_id
                       WHERE {where} ORDER BY mo.title, mo.id""", *args)
    return [dict(zip(CAMPUS_KEYS, (i, t, c, _null(z), o))) for i, t, c, z, o in rows]


def summary(db: str, uid: str) -> dict:
    ids = [c["id"] for c in campuses(db, uid)]
    if not ids:
        return {"total_campuses": 0, "total_students": 0, "total_karma": 0}
    marks = ", ".join(["%s"] * len(ids))
    students = sql(db, f"""SELECT u.id, IFNULL(w.karma, 0) FROM user u LEFT JOIN wallet w ON w.user_id = u.id
                           WHERE {ACTIVE} AND u.id <> %s AND u.id IN (SELECT m.user_id FROM user_organization_link m
                           WHERE m.verified = 1 AND m.org_id IN ({marks}))""", uid, *ids)
    return {"total_campuses": len(ids), "total_students": len(students), "total_karma": sum(int(k) for _, k in students)}


def notes(db: str, uid: str, campus: str, q: dict[str, str] | None = None) -> list[str]:
    """The ids of the caller's notes on `campus`, newest first, then by id (descending), searched by text."""
    q = q or {}
    where, args = "n.enabler_id = %s AND n.campus_id = %s", [uid, campus]
    if q.get("search"):
        where += " AND n.note LIKE %s"
        args.append(_like(q["search"]))
    return [r[0] for r in sql(db, f"SELECT n.id FROM enabler_campus_note n WHERE {where} ORDER BY n.created_at DESC, n.id DESC", *args)]


def note_row(db: str, note_id: str) -> dict | None:
    rows = sql(db, """SELECT n.id, u.full_name, n.note, n.status, n.priority, IFNULL(n.follow_up_date, 'NULL')
                      FROM enabler_campus_note n JOIN user u ON u.id = n.enabler_id WHERE n.id = %s""", note_id)
    if not rows:
        return None
    return dict(zip(NOTE_KEYS[:6], (_null(v) for v in rows[0])))


def report(db: str, uid: str) -> dict:
    rows = []
    pending = closed = 0
    for c in campuses(db, uid):
        st = [r[0].lower() for r in sql(db, "SELECT status FROM enabler_campus_note WHERE enabler_id = %s AND campus_id = %s", uid, c["id"])]
        p, k = st.count("open"), st.count("closed")
        pending, closed = pending + p, closed + k
        rows.append({"campus_id": c["id"], "campus_name": c["college_name"], "followups_pending": p})
    n = len(rows)
    return {"period": "30d", "summary": {"assigned_campuses": n, "active_campuses": n, "at_risk_campuses": 0,
                                         "followups_closed": closed, "followups_pending": pending}, "campuses": rows}


def _message(res: dict) -> list:
    j = res["json"]
    return (j.get("message") or {}).get("general") if isinstance(j, dict) else None


def _campus_of(path: str) -> str | None:
    parts = path.rstrip("/").split("/")
    return parts[parts.index("campuses") + 1] if "campuses" in parts and len(parts) > parts.index("campuses") + 1 else None


def _note_shape(row: dict, db: str, theirs: dict | None) -> bool:
    """A note as Rust answers it: the stored fields, and Django's formatting where Django shows the same note."""
    want = note_row(db, row.get("id", ""))
    if want is None or list(row) != list(NOTE_KEYS) or any(row[k] != v for k, v in want.items()):
        return False
    return theirs is None or all(row[k] == theirs[k] for k in ("created_at", "updated_at") if k in theirs)


EDITABLE = (1, 2, 3, 4)  # note, status, priority, follow-up date in enabler.NOTES' columns


def _same_note_but_edited(diff: dict) -> bool:
    """Both copies removed the same notes (by id, the last column), the same campus and author, nothing added:
    only the fields a PATCH may change differ."""
    a, b = diff["dj"], diff["rs"]
    if a["added"] or b["added"] or len(a["removed"]) != len(b["removed"]):
        return False
    keep = lambda row: [v for i, v in enumerate(row) if i not in EDITABLE]  # noqa: E731
    return sorted(map(keep, a["removed"])) == sorted(map(keep, b["removed"]))


def r_enabler_reads(req, dj, rs, diffs, ctx):
    """The enabler GET pages against the port's definitions."""
    if not req["name"].startswith("e:") or req["method"] != "GET":
        return None
    db, uid = ctx["args"].rs_db, req["meta"]["user"]
    path, q = path_query(req)
    got = ok(rs)
    if uid is None:
        return None
    campus = _campus_of(path)
    mine = {c["id"] for c in campuses(db, uid)}
    if path.endswith("/home-summary/"):
        return f"{CODES}: summary" if got == summary(db, uid) else None
    if path.endswith("/enabler/campuses/"):
        chunk, pag = page(campuses(db, uid, q), q)
        return f"{CODES}: campus page" if got == {"data": chunk, "pagination": pag} else None
    if path.endswith("/review/"):
        if campus in mine:
            want = next(c for c in campuses(db, uid) if c["id"] == campus)
            return f"{CODES}: one campus" if got == want else None
        return f"{CODES}: not one of the caller's verified campuses" if rs["status"] == 400 and _message(rs) == [NOT_ASSIGNED] else None
    if path.endswith("/notes/"):
        if got is None:
            return None
        ids = notes(db, uid, campus, q)
        chunk, pag = page([{"id": i} for i in ids], q)
        theirs = {n["id"]: n for n in ((ok(dj) or {}).get("data") or [])} if isinstance(ok(dj), dict) else {}
        same = [r.get("id") for r in got.get("data", [])] == [c["id"] for c in chunk] and got.get("pagination") == pag
        shaped = all(_note_shape(r, db, theirs.get(r["id"])) for r in got.get("data", []))
        return f"{CODES}: the caller's notes" if same and shaped else None
    if path.endswith("/reports/"):
        return f"{CODES}, 5: report over the verified campuses" if got == report(db, uid) else None
    return None


def r_enabler_writes(req, dj, rs, diffs, ctx):
    """Note writes: Rust's answer and the rows it changed against the port's definitions."""
    if not req["name"].startswith("e:") or req["method"] == "GET":
        return None
    db, uid = ctx["args"].rs_db, req["meta"]["user"]
    path, _ = path_query(req)
    campus, body = _campus_of(path), req.get("body") or {}
    mine = {c["id"] for c in campuses(db, uid)}
    got = ok(rs)
    if req["method"] in ("POST", "PATCH") and campus not in mine:
        return f"{CODES}: writes need a verified campus" if rs["status"] == 400 and _message(rs) == [NOT_ASSIGNED] else None
    if req["method"] == "POST" and got is not None:
        return f"{CODES}: POST answers the note" if _note_shape(got, db, None) and got["note"] == body.get("note", "").strip() else None
    if req["method"] == "PATCH" and got is not None:
        if got.get("id") != body.get("note_id") or not _note_shape(got, db, None):
            return None
        sent = {k: (v.lower() if k in ("status", "priority") else v) for k, v in body.items() if k != "note_id"}
        return f"{CODES}: PATCH edits by note_id" if all(got[k] == v for k, v in sent.items()) else None
    if req["method"] == "DELETE" and rs["json"] == dj["json"] and diffs and all(d["path"] == "<rows:notes>" for d in diffs):
        return f"{CODES}: the deleted note carries the earlier PATCH (W3-ENH-1)" if all(_same_note_but_edited(d) for d in diffs) else None
    if req["method"] == "PATCH" and rs["status"] == 400 and _message(rs) == ["Note not found"]:
        return f"{CODES}: PATCH of a note not the caller's" if note_row(db, body.get("note_id", "")) is None or body.get("note_id") not in notes(db, uid, campus) else None
    return None


RULES = [("W3-ENH-ws", r_enabler_reads), ("W3-ENH-notes", r_enabler_writes)]
