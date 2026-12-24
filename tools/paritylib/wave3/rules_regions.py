"""Wave 3 region rules: the zonal and district pages (W3-ZD-1..9, 12).

Rust's answer is checked against the definitions the port implements, computed here from the Rust copy:
- scope: the caller's newest verified College link (W3-ZD-12), its district and zone;
- members: verified College links to a college of the region, active accounts, counted once (W3-ZD-4);
- active members: distinct members with an appraiser-approved karma log this UTC month (W3-ZD-1, W3-ZD-2);
- region rank: total member karma per region, ties by name (W3-ZD-3);
- student ranks: 1 + the members strictly ahead on (karma, later update, earlier creation) (W3-ZD-9);
- pages in a total order, an unknown sortBy falling back to the default (W3-ZD-6, W3-ZD-7);
- details karma 0 when no member has a wallet (W3-ZD-8).
Django's answer must keep the same keys (the wire contract), so a field Rust dropped or renamed is still
a REGRESSION.
"""

from __future__ import annotations

import datetime as dt
import urllib.parse

from ..core import placeholders, sql

ACTIVE = "COALESCE(u.suspended_at, u.suspended_by) IS NULL"
COL = {"z": "d.zone_id", "d": "o.district_id"}
MEMBERS = f"""FROM user_organization_link l JOIN organization o ON o.id = l.org_id
              JOIN district d ON d.id = o.district_id JOIN user u ON u.id = l.user_id
              WHERE l.verified = 1 AND o.org_type = 'College' AND {ACTIVE}"""
CODES = "W3-ZD-1..9, 12"
HELD = "rl.verified = 1 AND rl.is_active = 1 AND rl.revoked_at IS NULL"
REGION_OF = {"z": "md.zone_id", "d": "mo.district_id"}
COLLEGE_SORT = {"title": "mo.title", "code": "mo.code", "level": "c.level"}


def kind_of(req: dict) -> str:
    return req["name"].split(":", 1)[1][0]


def path_query(req: dict) -> tuple[str, dict[str, str]]:
    parts = urllib.parse.urlsplit(req["path"])
    return parts.path, dict(urllib.parse.parse_qsl(parts.query, keep_blank_values=True))


def scope(db: str, uid: str) -> tuple[str, str, str] | None:
    """(org id, district id, zone id) of the caller's newest verified College link."""
    rows = sql(db, """SELECT o.id, o.district_id, d.zone_id FROM user_organization_link l
                      JOIN organization o ON o.id = l.org_id JOIN district d ON d.id = o.district_id
                      WHERE l.user_id = %s AND o.org_type = 'College' AND l.verified = 1
                      ORDER BY l.created_at DESC, l.id DESC LIMIT 1""", uid)
    return tuple(rows[0]) if rows else None


def region(db: str, kind: str, uid: str) -> str | None:
    s = scope(db, uid)
    return None if s is None else (s[2] if kind == "z" else s[1])


def member_ids(db: str, kind: str, rid: str) -> list[str]:
    return [r[0] for r in sql(db, f"SELECT DISTINCT u.id {MEMBERS} AND {COL[kind]} = %s", rid)]


def wallets(db: str, ids: list[str]) -> dict[str, tuple[int, str, str]]:
    if not ids:
        return {}
    rows = sql(db, f"SELECT user_id, karma, updated_at, created_at FROM wallet WHERE user_id IN ({placeholders(len(ids))})",
               *ids)
    return {r[0]: (int(r[1]), r[2], r[3]) for r in rows}


def month() -> tuple[str, str]:
    today = dt.datetime.now(dt.timezone.utc).date().replace(day=1)
    nxt = (today.replace(day=28) + dt.timedelta(days=4)).replace(day=1)
    return f"{today} 00:00:00", f"{nxt} 00:00:00"


def active(db: str, ids: list[str]) -> int:
    if not ids:
        return 0
    start, end = month()
    rows = sql(db, f"""SELECT COUNT(DISTINCT user_id) FROM karma_activity_log WHERE appraiser_approved = 1
                       AND created_at >= %s AND created_at < %s AND user_id IN ({placeholders(len(ids))})""",
               start, end, *ids)
    return int(rows[0][0])


def region_rank(db: str, kind: str, rid: str) -> int:
    """1-based place of the region among every region of the kind, by member karma, ties by name."""
    col, table, name = (("d.zone_id", "zone", "z.name") if kind == "z" else ("o.district_id", "district", "z.name"))
    rows = sql(db, f"""SELECT z.id, z.name, COALESCE(SUM(w.karma), 0) FROM {table} z
                       LEFT JOIN (SELECT DISTINCT u.id uid, {col} rid {MEMBERS}) m ON m.rid = z.id
                       LEFT JOIN wallet w ON w.user_id = m.uid GROUP BY z.id, z.name""")
    order = sorted(rows, key=lambda r: (-int(r[2]), r[1]))
    return next(i for i, r in enumerate(order, 1) if r[0] == rid)


def district_lead(db: str, rid: str) -> list[str]:
    """Names of the verified, active District Campus Leads who are members of the district, best first."""
    rows = sql(db, f"""SELECT u.full_name FROM user_role_link rl JOIN role r ON r.id = rl.role_id
                       JOIN user u ON u.id = rl.user_id
                       WHERE r.title = 'District Campus Lead' AND {HELD} AND {ACTIVE}
                       AND EXISTS (SELECT 1 FROM user_organization_link l JOIN organization o ON o.id = l.org_id
                                   WHERE l.user_id = u.id AND l.verified = 1 AND o.org_type = 'College'
                                   AND o.district_id = %s)
                       ORDER BY rl.created_at, u.full_name, rl.id""", rid)
    return [r[0] for r in rows]


def details(db: str, kind: str, uid: str) -> dict:
    rid = region(db, kind, uid)
    ids = member_ids(db, kind, rid)
    karma = sum(w[0] for w in wallets(db, ids).values())
    if kind == "z":
        zname, me = sql(db, "SELECT name FROM zone WHERE id = %s", rid)[0][0], sql(db, "SELECT full_name FROM user WHERE id = %s", uid)[0][0]
        return {"zone": zname, "rank": region_rank(db, kind, rid), "zonal_lead": me, "karma": karma,
                "total_members": len(ids), "active_members": active(db, ids)}
    dname, zname = sql(db, "SELECT d.name, z.name FROM district d JOIN zone z ON z.id = d.zone_id WHERE d.id = %s", rid)[0]
    leads = district_lead(db, rid)
    return {"district": dname, "zone": zname, "rank": region_rank(db, kind, rid),
            "district_lead": leads[0] if leads else None, "karma": karma, "total_members": len(ids),
            "active_members": active(db, ids)}


def top3(db: str, kind: str, uid: str) -> list[list[tuple]]:
    """The accepted top-3 answers (ties by name; for campuses, by title or by code)."""
    rid = region(db, kind, uid)
    if kind == "z":
        rows = sql(db, f"""SELECT d2.name, d2.name, COALESCE(SUM(w.karma), 0) FROM district d2
                           JOIN (SELECT DISTINCT u.id uid, o.district_id did {MEMBERS} AND d.zone_id = %s) m ON m.did = d2.id
                           LEFT JOIN wallet w ON w.user_id = m.uid GROUP BY d2.id, d2.name""", rid)
    else:
        rows = sql(db, f"""SELECT o2.code, o2.title, COALESCE(SUM(w.karma), 0) FROM organization o2
                           JOIN (SELECT DISTINCT u.id uid, o.id oid {MEMBERS} AND o.district_id = %s) m ON m.oid = o2.id
                           LEFT JOIN wallet w ON w.user_id = m.uid GROUP BY o2.id, o2.code, o2.title""", rid)
    out = []
    for tie in (1, 0):
        order = sorted(rows, key=lambda r: (-int(r[2]), r[tie]))[:3]
        out.append([(r[0], i, int(r[2])) for i, r in enumerate(order, 1)])
    return out


def levels(db: str, kind: str, uid: str) -> list[tuple[int, int]]:
    ids = member_ids(db, kind, region(db, kind, uid))
    counts = dict.fromkeys((int(r[0]) for r in sql(db, "SELECT DISTINCT level_order FROM level")), 0)
    if ids:
        for order, n in sql(db, f"""SELECT lv.level_order, COUNT(DISTINCT ul.user_id) FROM user_lvl_link ul
                                    JOIN level lv ON lv.id = ul.level_id
                                    WHERE ul.user_id IN ({placeholders(len(ids))}) GROUP BY lv.level_order""", *ids):
            counts[int(order)] = counts.get(int(order), 0) + int(n)
    return sorted(counts.items())


STUDENT_SORT = {"full_name": "u.full_name", "muid": "u.muid", "karma": "w.karma", "level": "lv.level_order"}


def students(db: str, kind: str, uid: str, q: dict[str, str] | None = None) -> list[dict]:
    """The region's members as student rows, searched and ordered by MySQL itself (its collation), with
    their PeerBoard rank among every member of the region."""
    q = q or {}
    ids = member_ids(db, kind, region(db, kind, uid))
    if not ids:
        return []
    board = list(wallets(db, ids).values())
    where, args = f"u.id IN ({placeholders(len(ids))})", list(ids)
    if q.get("search"):
        like = "%" + q["search"].replace("\\", "\\\\").replace("%", "\\%").replace("_", "\\_") + "%"
        where += " AND (u.full_name LIKE %s OR lv.name LIKE %s)"
        args += [like, like]
    sort = q.get("sortBy") or ""
    col = STUDENT_SORT.get(sort.lstrip("-"))
    order = f"{col} {'DESC' if sort.startswith('-') else 'ASC'}, u.id" if col else "u.id"
    rows = sql(db, f"""SELECT u.full_name, u.muid, w.karma, w.updated_at, w.created_at, lv.name FROM user u
                       LEFT JOIN wallet w ON w.user_id = u.id LEFT JOIN user_lvl_link ul ON ul.user_id = u.id
                       LEFT JOIN level lv ON lv.id = ul.level_id WHERE {where} ORDER BY {order}""", *args)
    out = []
    for name, muid, karma, upd, cre, level in rows:
        rank = None
        if karma != "NULL":
            k = int(karma)
            rank = 1 + sum(1 for b in board if b[0] > k or (b[0] == k and (b[1] > upd or (b[1] == upd and b[2] < cre))))
        out.append({"full_name": name, "muid": muid, "karma": None if karma == "NULL" else int(karma), "rank": rank,
                    "level": None if level == "NULL" else level})
    return out


def colleges(db: str, kind: str, uid: str, q: dict[str, str] | None = None) -> list[dict]:
    """The region's colleges, searched (title, code) and ordered by MySQL, each with its first lead: a
    member of it holding a held Campus Lead link, oldest link first, then by name (W3-ZD-5, 6)."""
    q = q or {}
    rid = region(db, kind, uid)
    where, args = f"mo.org_type = 'College' AND {REGION_OF[kind]} = %s", [rid]
    if q.get("search"):
        like = "%" + q["search"].replace("\\", "\\\\").replace("%", "\\%").replace("_", "\\_") + "%"
        where += " AND (mo.title LIKE %s OR mo.code LIKE %s)"
        args += [like, like]
    sort = q.get("sortBy") or ""
    col = COLLEGE_SORT.get(sort.lstrip("-"))
    order = f"{col} {'DESC' if sort.startswith('-') else 'ASC'}, mo.id" if col else "mo.id"
    rows = sql(db, f"""SELECT mo.id, mo.title, mo.code, c.level FROM organization mo
                       LEFT JOIN district md ON md.id = mo.district_id LEFT JOIN college c ON c.org_id = mo.id
                       WHERE {where} ORDER BY {order}""", *args)
    leads: dict[str, str] = {}
    for org, name in sql(db, f"""SELECT l.org_id, u.full_name FROM user_organization_link l JOIN user u ON u.id = l.user_id
                                 JOIN user_role_link rl ON rl.user_id = u.id JOIN role r ON r.id = rl.role_id
                                 JOIN organization mo ON mo.id = l.org_id LEFT JOIN district md ON md.id = mo.district_id
                                 WHERE l.verified = 1 AND {ACTIVE} AND r.title = 'Campus Lead' AND {HELD}
                                 AND mo.org_type = 'College' AND {REGION_OF[kind]} = %s
                                 ORDER BY l.org_id, rl.created_at, u.full_name, rl.id""", rid):
        leads.setdefault(org, name)
    return [{"id": i, "title": t, "code": c, "level": None if lv == "NULL" else lv, "lead": leads.get(i)}
            for i, t, c, lv in rows]


def page(rows: list[dict], q: dict[str, str]) -> tuple[list[dict], dict]:
    try:
        per = int(q.get("perPage", 10))
    except ValueError:
        per = 10
    per = max(1, min(per, 1000))
    try:
        idx = int(q.get("pageIndex", 1))
    except ValueError:
        idx = 1
    pages = max(1, -(-len(rows) // per))
    idx = min(max(idx, 1), pages)
    chunk = rows[(idx - 1) * per: idx * per]
    return chunk, {"count": len(rows), "totalPages": pages, "isNext": idx < pages, "isPrev": idx > 1,
                   "nextPage": idx + 1 if idx < pages else None}


def same_keys(dj, rs) -> bool:
    if isinstance(dj, dict) and isinstance(rs, dict):
        return dj.keys() == rs.keys()
    return isinstance(dj, list) and isinstance(rs, list)


def ok(res: dict):
    return res["json"].get("response") if res["status"] == 200 and isinstance(res["json"], dict) else None


def r_regions(req, dj, rs, diffs, ctx):
    """Every zonal and district page, checked against the port's definitions."""
    if not req["name"].startswith("r:") or req["method"] != "GET":
        return None
    db, kind, uid = ctx["args"].rs_db, kind_of(req), req["meta"]["user"]
    path, q = path_query(req)
    got, theirs = ok(rs), ok(dj)
    if got is None or uid is None or region(db, kind, uid) is None:
        return None
    if path.endswith(("-details/",)) and "student" not in path and "college" not in path:
        return f"{CODES}: details" if got == details(db, kind, uid) and same_keys(theirs, got) else None
    if path.endswith(("/top-districts/", "/top-campus/")):
        keys = ("district", "rank", "karma") if kind == "z" else ("campus_code", "rank", "karma")
        mine = [tuple(r.get(k) for k in keys) for r in got]
        return f"{CODES}: top 3 in rank order" if mine in top3(db, kind, uid) else None
    if path.endswith("/student-level/"):
        mine = [(r["level_order"], r["students_count"]) for r in got]
        want = levels(db, kind, uid)
        return f"{CODES}: level counts" if sorted(mine) == want and mine == sorted(mine, key=lambda x: x[0]) else None
    if path.endswith("/student-details/"):
        chunk, pag = page(students(db, kind, uid, q), q)
        return f"{CODES}: student page" if got == {"data": chunk, "pagination": pag} else None
    if path.endswith("/college-details/"):
        chunk, pag = page(colleges(db, kind, uid, q), q)
        return f"{CODES}: college page" if got == {"data": chunk, "pagination": pag} else None
    return None


def r_region_csv(req, dj, rs, diffs, ctx):
    """The region CSVs: Django's header row, the port's members, in rank order (W3-ZD-4, 9, 13)."""
    if not req["name"].startswith("r:") or not req["path"].endswith("/csv/"):
        return None
    a, b = dj["json"].get("<csv>"), rs["json"].get("<csv>")
    if dj["status"] != 200 or rs["status"] != 200 or a is None or b is None or (a and b and a[0] != b[0]):
        return None
    db, kind, uid = ctx["args"].rs_db, kind_of(req), req["meta"]["user"]
    if "/student-details/" in req["path"]:
        want = {(r["full_name"], r["muid"], _cell(r["karma"]), _cell(r["rank"]), _cell(r["level"]))
                for r in students(db, kind, uid)}
        got = {tuple(r) for r in b[1:]}
        return f"{CODES}, 13: student export" if got == want and len(b) - 1 == len(want) else None
    if "/college-details/" in req["path"]:
        want = [[r["id"], r["title"], r["code"], _cell(r["level"]), _cell(r["lead"])] for r in colleges(db, kind, uid)]
        return f"{CODES}, 13: college export" if b[1:] == want else None
    return None


def _cell(v) -> str:
    return "" if v is None else str(v)


RULES = [("W3-ZD", r_regions), ("W3-ZD-csv", r_region_csv)]
