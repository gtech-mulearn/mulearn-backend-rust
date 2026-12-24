"""Wave 3, the enabler workspace (`campus::enabler`): summary, campus list, review, notes, reports.

The parity copy's Enablers are linked to companies and communities only, so `setup_enabler` gives one
Enabler, identically in both copies: verified College links to `c1` and `c2`, a newer unverified one to
`c3` (an Enabler's campuses are its verified links, Q-B1), and three notes with fixed ids (theirs on
`c1` and `c3`, another Enabler's on `c1`), so PATCH and DELETE name the same note in both copies.
`c4` is a college the Enabler has no link to.
"""

from __future__ import annotations

import uuid

from ..core import mint, sql

E = "/api/v1/dashboard/enabler"
ACTIVE = "COALESCE(u.suspended_at, u.suspended_by) IS NULL"
LEARNER_ONLY = """NOT EXISTS (SELECT 1 FROM user_role_link rl JOIN role rr ON rr.id = rl.role_id
                  WHERE rl.user_id = u.id AND rr.title NOT IN ('Student', 'Mulearner'))"""
WHEN = "2026-12-02 09:00:00"


def fixed(seed: int, name: str) -> str:
    return str(uuid.uuid5(uuid.NAMESPACE_URL, f"mulearn-parity-w3/{seed}/enabler/{name}"))


def enabler_fixtures(db: str, seed: int) -> dict:
    enablers = sql(db, f"""SELECT u.id, u.muid FROM user u JOIN user_role_link rl ON rl.user_id = u.id
                           JOIN role r ON r.id = rl.role_id WHERE r.title = 'Enabler' AND rl.verified = 1
                           AND {ACTIVE} GROUP BY u.id, u.muid ORDER BY u.id LIMIT 2 OFFSET {2 * (seed - 1)}""")
    colleges = [r[0] for r in sql(db, f"""SELECT id FROM organization WHERE org_type = 'College'
                                         ORDER BY id LIMIT 4 OFFSET {4 * (seed - 1)}""")]
    learner = sql(db, f"""SELECT u.id, u.muid FROM user u WHERE {ACTIVE} AND {LEARNER_ONLY}
                          AND u.muid <> 'system@mulearn' ORDER BY u.id LIMIT 1 OFFSET {seed + 20}""")[0]
    title = sql(db, "SELECT title FROM organization WHERE id = %s", colleges[0])[0][0]
    return {"me": enablers[0], "other": enablers[1], "learner": learner, "c": colleges, "c1_word": title.split()[-1],
            "notes": {k: fixed(seed, k) for k in ("mine", "mine_c3", "other")}}


def setup_enabler(args, fx: dict, seed: int) -> None:
    me, other, (c1, c2, c3, _c4) = fx["me"][0], fx["other"][0], fx["c"]
    links = [("l1", me, c1, 1, "2026-12-02 09:00:00"), ("l2", me, c2, 1, "2026-12-03 09:00:00"),
             ("l3", me, c3, 0, "2026-12-04 09:00:00"), ("lo", other, c1, 1, "2026-12-02 09:00:00")]
    notes = [("mine", me, c1, "open", "high"), ("mine_c3", me, c3, "open", "low"), ("other", other, c1, "closed", "medium")]
    for db in (args.dj_db, args.rs_db):
        for key, uid, org, verified, at in links:
            sql(db, """INSERT INTO user_organization_link (id, user_id, org_id, verified, created_by, created_at)
                       VALUES (%s, %s, %s, %s, %s, %s)""", fixed(seed, key), uid, org, str(verified), uid, at)
        for key, uid, org, status, priority in notes:
            sql(db, f"""INSERT INTO enabler_campus_note (id, enabler_id, campus_id, note, status, priority,
                        follow_up_date, created_by, updated_by, created_at, updated_at)
                        VALUES (%s, %s, %s, %s, %s, %s, NULL, %s, %s, '{WHEN}', '{WHEN}')""",
                fx["notes"][key], uid, org, f"parity note {key}", status, priority, uid, uid)


def enabler_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    c1, c2, c3, c4 = fx["c"]
    n = fx["notes"]

    def add(name, method, path, who, body=None):
        user = fx[who] if who else None
        req = {"name": f"e:{name}", "method": method, "path": f"{E}/{path}",
               "token": mint(user[0], user[1]) if user else None,
               "meta": {"seed": seed, "user": user[0] if user else None, "fx": fx}, "check": ["notes"]}
        if body is not None:
            req["body"] = body
        reqs.append(req)

    for who in ("me", "learner", None):
        add(f"summary-{who or 'anon'}", "GET", "home-summary/", who)
    for q in ("", f"?search={fx['c1_word']}", "?perPage=1", "?pageIndex=2&perPage=1", "?sortBy=title"):
        add(f"campuses{q}", "GET", f"campuses/{q}", "me")
    add("campuses-learner", "GET", "campuses/", "learner")
    for key, org in (("c1", c1), ("c3-unverified", c3), ("c4-unlinked", c4), ("bogus", "not-a-campus")):
        add(f"review-{key}", "GET", f"campuses/{org}/review/", "me")
    for key, org, who in (("c1", c1, "me"), ("c1-other", c1, "other"), ("c3-unverified", c3, "me"),
                          ("c4-unlinked", c4, "me")):
        add(f"notes-{key}", "GET", f"campuses/{org}/notes/", who)
    add("notes-c1-search", "GET", f"campuses/{c1}/notes/?search=mine", "me")
    add("post-ok", "POST", f"campuses/{c1}/notes/", "me", {"note": "parity post", "priority": "high"})
    add("post-unknown-key", "POST", f"campuses/{c1}/notes/", "me", {"note": "x", "colour": "red"})
    add("post-past-date", "POST", f"campuses/{c1}/notes/", "me", {"note": "x", "follow_up_date": "2020-01-01"})
    add("post-no-note", "POST", f"campuses/{c1}/notes/", "me", {"priority": "high"})
    add("post-c2", "POST", f"campuses/{c2}/notes/", "me", {"note": "second campus"})
    add("post-c3-unverified", "POST", f"campuses/{c3}/notes/", "me", {"note": "decoy"})
    add("post-c4-unlinked", "POST", f"campuses/{c4}/notes/", "me", {"note": "nope"})
    add("patch-mine", "PATCH", f"campuses/{c1}/notes/", "me", {"note_id": n["mine"], "note": "edited", "status": "closed"})
    add("patch-other", "PATCH", f"campuses/{c1}/notes/", "me", {"note_id": n["other"], "note": "hijack"})
    add("delete-other", "DELETE", f"campuses/{c1}/notes/", "me", {"note_id": n["other"]})
    add("delete-no-id", "DELETE", f"campuses/{c1}/notes/", "me", {})
    add("delete-c3-unverified", "DELETE", f"campuses/{c3}/notes/", "me", {"note_id": n["mine_c3"]})
    add("delete-mine", "DELETE", f"campuses/{c1}/notes/", "me", {"note_id": n["mine"]})
    add("reports", "GET", "reports/", "me")
    add("reports-learner", "GET", "reports/", "learner")
    return reqs


NOTES = """SELECT n.campus_id, n.note, n.status, n.priority, IFNULL(n.follow_up_date, '-'), n.created_by,
                  IF(n.id IN (%s, %s, %s), n.id, 'new')
           FROM enabler_campus_note n WHERE n.enabler_id IN (%s, %s) ORDER BY 1, 2, 3, 4, 7"""


def enabler_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    fx = meta["fx"]
    n = fx["notes"]
    return sql(db, NOTES, n["mine"], n["mine_c3"], n["other"], fx["me"][0], fx["other"][0])
