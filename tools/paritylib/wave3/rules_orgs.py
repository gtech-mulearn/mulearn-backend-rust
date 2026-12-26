"""Wave 3 rules: the organisation routes (`orgs`: lists, CSV, prefill, writes, departments, requests).

Reads are checked against the Rust copy: the public lists page every organisation of the type, folded, an
organisation without a district included, ties by id (W3-ORG-17, owner default), each row carrying every key
(W3-ORG-27); the CSV is every organisation of the type in id order and refuses other types (W3-ORG-21);
`prefill/` names the affiliation and refuses an unknown code (W3-ORG-15); the request list counts the
requests it lists (W3-ORG-28) and gives every row a `department`, null when there is none (W3-ORG-29). A write Django did and the port refuses (a bad type, a used organisation or
department, an unknown department, a request mapped onto another type: W3-ORG-8, 9, 13, 16) is accepted only
when Rust answered the documented refusal and changed none of the checked rows. After Django mapped the
Company request onto a College, its later answers about the seed's requests follow from that (W3-ORG-16).
"""

from __future__ import annotations

from ..core import sql
from .rules_regions import ok, page, path_query

ACTIVE = "COALESCE(x.suspended_at, x.suspended_by) IS NULL"
PLACES = ("affiliation", "district", "zone", "state", "country")
ROWS = """SELECT o.id, o.title, o.code, a.title, d.name, z.name, s.name, c.name, o.cached_member_count,
          o.cached_total_karma FROM organization o LEFT JOIN org_affiliation a ON a.id = o.affiliation_id
          LEFT JOIN district d ON d.id = o.district_id LEFT JOIN zone z ON z.id = d.zone_id
          LEFT JOIN state s ON s.id = z.state_id LEFT JOIN country c ON c.id = s.country_id"""
SORT = {"title": "o.title", "code": "o.code", "affiliation": "a.title", "district": "d.name", "zone": "z.name",
        "state": "s.name", "country": "c.name", "karma": "o.cached_total_karma", "user_count": "o.cached_member_count"}
KEYS = ("id", "title", "code", *PLACES, "user_count", "total_karma")


def _general(res: dict) -> list | None:
    j = res["json"]
    return (j.get("message") or {}).get("general") if isinstance(j, dict) else None


def _rs_rows_changed(diffs: list) -> bool:
    return any(d["path"].startswith("<rows") and (d["rs"]["added"] or d["rs"]["removed"]) for d in diffs)


def _v(cell: str):
    return None if cell == "NULL" else cell


def institutes(db: str, kind: str, district: str | None, q: dict[str, str]) -> list[dict]:
    """The public list as the port defines it, ordered by MySQL itself (its collation)."""
    where, args = ["o.org_type = %s"], [kind]
    if district:
        where.append("o.district_id = %s")
        args.append(district)
    if q.get("search"):
        like = "%" + q["search"].replace("\\", "\\\\").replace("%", "\\%").replace("_", "\\_") + "%"
        cols = ("o.title", "o.code", "a.title", "d.name", "z.name", "s.name", "c.name")
        where.append("(" + " OR ".join(f"{c} LIKE %s" for c in cols) + ")")
        args += [like] * len(cols)
    sort = q.get("sortBy") or ""
    col = SORT.get(sort.lstrip("-"))
    order = f"{col} {'DESC' if sort.startswith('-') else 'ASC'}, o.id" if col else "o.cached_total_karma DESC, o.id"
    rows = sql(db, f"{ROWS} WHERE {' AND '.join(where)} ORDER BY {order}", *args)
    return [dict(zip(KEYS, [*map(_v, r[:8]), int(r[8]), int(r[9])])) for r in rows]


def _drf_skipped(theirs: list, mine: list, keys: tuple = PLACES, same: bool = False) -> bool:
    """Django's rows leave out a `keys` key whose value is null (DRF skips a `source` through a null
    relation); every other key is the same set, and with `same` holds the same value."""
    if same and len(theirs) != len(mine):
        return False
    for a, b in zip(theirs, mine):
        gone = set(b) - set(a)
        if not set(a) <= set(b) or any(k not in keys or b[k] is not None for k in gone):
            return False
        if same and any(a[k] != b[k] for k in a):
            return False
    return True


def r_org_reads(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("og:") or req["method"] != "GET":
        return None
    db = ctx["args"].rs_db
    path, q = path_query(req)
    tail = path.split("/organisation/", 1)[1]
    name = req["name"]
    if name in ("og:csv-bogus", "og:prefill-unknown"):
        code, text = ("W3-ORG-21", "Invalid organization type") if name == "og:csv-bogus" else ("W3-ORG-15", "Invalid organization code")
        return f"{code}: refused" if rs["status"] == 400 and _general(rs) == [text] else None
    if name == "og:prefill":
        got = ok(rs)
        want = sql(db, """SELECT a.title FROM organization o JOIN org_affiliation a ON a.id = o.affiliation_id
                          WHERE o.code = %s""", tail.rstrip("/").rsplit("/", 1)[1])
        only = all(d["path"] == ".response.affiliation_name" for d in diffs)
        return "W3-ORG-15: prefill names the affiliation" if only and got and want and got["affiliation_name"] == want[0][0] else None
    if name.startswith("og:verify-list"):
        got, theirs = ok(rs), ok(dj)
        if got is None or theirs is None or not _drf_skipped(theirs["data"], got["data"], ("department",), same=True):
            return None
        kind = q.get("org_type")
        cond, args = ("AND u.org_type = %s", [kind]) if kind else ("", [])
        listed = sql(db, f"""SELECT COUNT(*) FROM unverified_organization u JOIN `user` x ON x.id = u.created_by
                             WHERE u.verified IS NULL AND {ACTIVE} {cond}""", *args)[0][0]
        hidden = sql(db, f"""SELECT COUNT(*) FROM unverified_organization u WHERE u.verified IS NULL {cond}
                             AND NOT EXISTS (SELECT 1 FROM `user` x WHERE x.id = u.created_by AND {ACTIVE})""", *args)[0][0]
        fine = got["pagination"]["count"] == int(listed) and theirs["pagination"]["count"] - int(listed) == int(hidden)
        return "W3-ORG-28, 29: the request list counts what it lists, every key on every row" if fine else None
    if tail.startswith("institutes/") and tail.endswith("/csv/"):
        a, b = dj["json"].get("<csv>"), rs["json"].get("<csv>")
        if rs["status"] != 200 or not a or not b or b[0] != list(KEYS) or a[0] != [k for k in b[0] if k in a[0]]:
            return None
        if any(k not in PLACES for k in set(b[0]) - set(a[0])):
            return None
        kind = tail.split("/")[1]
        ids = [r[0] for r in sql(db, "SELECT id FROM organization WHERE org_type = %s ORDER BY id", kind)]
        fine = [r[0] for r in b[1:]] == ids
        return "W3-ORG-17, 27, owner default: every organisation of the type, in id order, every column" if fine else None
    if tail.startswith("institutes/") and not tail.startswith(("institutes/info/", "institutes/prefill/")):
        got, theirs = ok(rs), ok(dj)
        if got is None or theirs is None:
            return None
        parts = tail.strip("/").split("/")
        rows, pag = page(institutes(db, parts[1], parts[2] if len(parts) > 2 else None, q), q)
        fine = got == {"data": rows, "pagination": pag} and _drf_skipped(theirs["data"], got["data"])
        return "W3-ORG-17, 27, owner default: every organisation of the type, ties by id, every key" if fine else None
    return None


# name -> (codes, Rust status, the start of Rust's first general message, or a test of the whole answer)
REFUSALS = {
    "og:create-bad-type": ("W3-ORG-9", 400, lambda j: j["message"]["general"] == [{"org_type": ["Invalid organization type"]}]),
    "og:delete-used": ("W3-ORG-8", 400, "This organisation is in use (members: 1)"),
    "og:dept-edit-unknown": ("W3-ORG-13", 400, "Invalid department id"),
    "og:dept-delete-used": ("W3-ORG-8", 400, "This department is in use"),
    "og:verify-mismatch": ("W3-ORG-16", 400, "The selected organization is not a Company."),
}


def _request(db: str, rid: str) -> list:
    return sql(db, "SELECT IFNULL(verified, 'null'), IFNULL(org_id, '-') FROM unverified_organization WHERE id = %s", rid)


def r_org_writes(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("og:") or req["method"] == "GET":
        return None
    name, db, seed = req["name"], ctx["args"].rs_db, req["meta"]["seed"]
    fx = req["meta"]["fx"]
    if name in REFUSALS:
        codes, status, test = REFUSALS[name]
        general = _general(rs) or [None]
        fine = rs["status"] == status and not _rs_rows_changed(diffs) and (
            test is None or (test(rs["json"]) if callable(test) else isinstance(general[0], str) and general[0].startswith(test)))
        if fine and name == "og:verify-mismatch" and dj["status"] == 200:
            ctx.setdefault("og:mapped-across", set()).add(seed)
        return f"{codes}: refused, nothing changed" if fine else None
    mapped = seed in ctx.get("og:mapped-across", set())
    if name == "og:verify-approve":
        requester, target = fx["requester"][0], fx["ids"]["target"]
        colleges = sql(db, """SELECT l.org_id FROM user_organization_link l JOIN organization o ON o.id = l.org_id
                              WHERE l.user_id = %s AND o.org_type = 'College'""", requester)
        student = sql(db, """SELECT COUNT(*) FROM user_role_link rl JOIN role r ON r.id = rl.role_id
                             WHERE rl.user_id = %s AND r.title = 'Student'""", requester)[0][0]
        fine = (rs["status"] == 200 and _general(rs) == ["Organization verified successfully"]
                and _request(db, fx["ids"]["req_a"]) == [["1", target]] and colleges == [[target]] and int(student) >= 1)
        django = (mapped and _general(dj) == ["Unable to assign organization to user"]) or dj["status"] == 200
        return "W3-ORG-16: one College membership and the Student role" if fine and django else None
    if name == "og:verify-reject":
        fine = rs["status"] == 200 and _request(db, fx["ids"]["req_b"]) == [["0", "-"]]
        return "W3-ORG-16: the request Django mapped across types" if fine and mapped and _general(dj) == ["Organization already verified"] else None
    return None


RULES = [("W3-ORG-reads", r_org_reads), ("W3-ORG-writes", r_org_writes)]
