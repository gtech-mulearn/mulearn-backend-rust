"""INTENDED rules for wave 4b's `mx:` requests (mentors part 2: sessions, participants, availability, requests,
proposals, opportunities), written from the 2026-12-26 run (a014768, seeds 1 and 2).

Each rule explains the WHOLE request and checks the data behind the answer (docs/adr/0009); the code is the bug
number. W4-MEN-15 and W4-MEN-23 are confidential: named, never described. Reads recompute Rust's answer from the
seed (`ctx["args"].dj_db`: the clean seed in a replay, Django's copy before any write in a run). The write phase's
rows are gone at replay (`mentors_sessions.forget_mx`), so its list rules rebuild Rust's answer from Django's: the
rows Django made that Rust refused are left out, the rows Rust left as they were are put back.
- `W4-MEN-10-15` `available *`: the open sessions (SCHEDULED, live, not ended, not of a deactivated mentor) of the
  caller's audience (Rust's SQL, recomputed), in id order; Django's count recomputed with its own filter.
- `W4-MEN-16` participant rows (`participants*`, `history*`, `w join campus`) name a campus or company session's
  organisation (Django: null).
- `W4-MEN-14` `participants deleted`: the creator's deleted session has no participant list (Rust's 403).
- `W4-MEN-9` `ig dropdown *`: the groups of the caller's IG grants on approved applications (Django: MENTOR links).
- `W4-MEN-9` `student requests *`: the REQUESTED IG sessions of the caller's IG grants (Rust's SQL, recomputed), in id
  order; Django's those of the caller's MENTOR links, when the two sets of groups differ (the e2e data's grants name
  groups the MENTOR links do not).
- `W4-MEN-13-30` `w admin list`, `w list own` (whole lists): without the sessions only Django created (past start,
  no seats, unknown entity), and `s_early` still SCHEDULED; Rust's by start, then id.
- `W4-MEN-10-13-15-30` `w available`: the same, without the company session the mentee is not in the audience of,
  and with `s_early`, which Rust left open.
- `W4-MEN-15` `w participants`: without the participant only Django added.
- `W4-MEN-14-17` `w participants after delete`: the completed session's list, without the mentor's own feedback.
- `W4-MEN-13-14-30` `w analytics after delete`: Django's counts less the refused creates and the early completion,
  plus the completed session Rust kept; the hours less that completion's hour.
- `W4-MEN-18` `w slots`, `w public availability`: the slot whose move Rust refused is still in its group.
- `W4-MEN-18-39` `w public availability`: the same, and Rust's slots by weekday, start time, then id (W4-MEN-39:
  Django's list has no order).
- `W4-MEN-23` `w opportunity publish`, `w public opportunities*`; `W4-MEN-11-23` `w opportunities`: without the
  opportunities only Django created, the link Rust refused not stored, the revoked creator's edits not made.
The refusals are in `rules_mentors_more_writes` (the 400-line limit):
- `W4-MEN-30` `w create past`, `w create no seats`, `w create global unknown entity`.
- `W4-MEN-13` `w complete short` (Rust completes, no minutes), `w complete early` (refused before the start).
- `W4-MEN-14` `w delete completed`; `W4-MEN-17` `w feedback by mentor`; `W4-MEN-18` `w slot patch other ig`.
- `W4-MEN-15` `w join campus` (seed 1: the mentee's newest college is another), `w add`, `w add again`.
- `W4-MEN-10` `w public availability deactivated`; `W4-MEN-23` `w opportunity ftp url`, `text url`, `ends first`,
  `patch url`; `W4-MEN-11` `w opportunity * after revoke`.
"""

from __future__ import annotations

import math
import re
from urllib.parse import unquote

from ..core import sql
from .b_common import mark
from .rules_answers import canon, ok, says
from .rules_mentors_more_writes import (REFUSED, WRITE_RULES, bare, entity_name, fx, nm, one, paths, refused, seed_db,
                                        title)

# sessions::audience::OPEN and mentors::author_active!
OPEN_SQL = """s.status = 'SCHEDULED' AND s.is_deleted = 0 AND s.ends_at > UTC_TIMESTAMP(6)
    AND COALESCE((SELECT MAX(cm.is_active) FROM user_mentor cm WHERE cm.user_id = s.created_by), 1) = 1"""
NOT_YOURS = "You don't have permission to view participants for this session."
COMPANIES = """SELECT DISTINCT c.org_id FROM company c WHERE c.status = 'verified' AND c.org_id IS NOT NULL
    AND (c.company_user_id = %s OR EXISTS (SELECT 1 FROM company_admin_link l WHERE l.company_id = c.id
    AND l.user_id = %s AND l.status = 'Accepted') OR EXISTS (SELECT 1 FROM mentor_scope_grant g
    JOIN mentor_application a ON a.id = g.application_id WHERE g.scope_id = c.org_id AND a.user_id = %s
    AND a.status = 'APPROVED' AND g.is_active = 1 AND g.scope_type = 'COMPANY_MENTOR'
    AND EXISTS (SELECT 1 FROM user_mentor m WHERE m.user_id = a.user_id AND m.is_active = 1)))
    UNION SELECT l.org_id FROM user_organization_link l JOIN organization o ON o.id = l.org_id
    WHERE l.user_id = %s AND l.verified = 1 AND o.org_type = 'Company'"""  # companies::actor::orgs + linked
COLLEGE = """SELECT l.org_id FROM user_organization_link l JOIN organization o ON o.id = l.org_id WHERE l.user_id = %s
    AND o.org_type = 'College' AND l.verified = 1 ORDER BY l.created_at DESC, l.id DESC LIMIT 1"""  # campus_college
DJ_AUDIENCE = """s.status = 'SCHEDULED' AND s.is_deleted = 0 AND ((s.session_type = 'IG_SESSION'
    AND s.entity_id IN (SELECT ig_id FROM user_ig_link WHERE user_id = %s)) OR (s.session_type = 'CAMPUS_SESSION'
    AND s.entity_id IN (SELECT l.org_id FROM user_organization_link l JOIN organization o ON o.id = l.org_id
    WHERE l.user_id = %s AND o.org_type = 'College')) OR s.session_type = 'COMPANY_SESSION')"""


def pagination(count: int, query: str) -> dict:
    """`platform::paged` (and Django's `get_page`): past the last page, the last page."""
    per = int((re.search(r"perPage=(\d+)", query) or [0, 10])[1])
    pages = max(1, math.ceil(count / per))
    index = min(max(1, int((re.search(r"pageIndex=(\d+)", query) or [0, 1])[1])), pages)
    return {"count": count, "totalPages": pages, "isNext": index < pages, "isPrev": index > 1,
            "nextPage": index + 1 if index < pages else None, "_index": index, "_per": per}


def pager(page: dict) -> dict:
    return {k: v for k, v in page.items() if not k.startswith("_")}


def r_available(req, dj, rs, diffs, ctx):
    n = nm(req)
    if not n.startswith("available ") or not (ok(dj) and ok(rs)) or "search=" in req["path"]:
        return None
    db, uid, query = seed_db(ctx), req["meta"]["user"], req["path"].partition("?")[2]
    college = one(db, COLLEGE, uid)
    orgs = [r[0] for r in sql(db, COMPANIES, uid, uid, uid, uid)]
    company = f"s.entity_id IN ({', '.join(['%s'] * len(orgs))})" if orgs else "FALSE"
    ids = [r[0] for r in sql(db, f"""SELECT s.id FROM mentorship_session s WHERE {OPEN_SQL} AND ((s.session_type =
        'IG_SESSION' AND EXISTS (SELECT 1 FROM user_ig_link il WHERE il.user_id = %s AND il.ig_id = s.entity_id
        AND il.is_active = 1)) OR (s.session_type = 'CAMPUS_SESSION' AND s.entity_id = %s)
        OR (s.session_type = 'COMPANY_SESSION' AND {company})) ORDER BY s.id""", uid, college or "-", *orgs)]
    theirs = int(one(db, f"SELECT COUNT(*) FROM mentorship_session s WHERE {DJ_AUDIENCE}", uid, uid))
    want, page = pagination(len(ids), query), ok(rs)
    start = (want["_index"] - 1) * want["_per"]
    shown = {r["id"]: r for r in ok(dj)["data"]}
    if page["pagination"] == pager(want) and [r["id"] for r in page["data"]] == ids[start:start + want["_per"]] \
            and ok(dj)["pagination"] == pager(pagination(theirs, query)) \
            and all(shown.get(r["id"], r) == r for r in page["data"]):
        return "the open sessions of the caller's audience (recomputed); Django's every SCHEDULED one it reaches"
    return None


NAMED = re.compile(r"(\.response(?:\.data\[(\d+)\])?)\.session_entity_name")


def r_entity_names(req, dj, rs, diffs, ctx):
    if not diffs or not (ok(dj) and ok(rs)):
        return None
    for d in diffs:
        m = NAMED.fullmatch(d["path"])
        if not m or d["dj"] is not None:
            return None
        row = ok(rs) if m.group(2) is None else ok(rs)["data"][int(m.group(2))]
        kind = row["session_type"]
        if kind not in ("CAMPUS_SESSION", "COMPANY_SESSION") or d["rs"] != entity_name(
                ctx, req, kind, row["session_entity_id"]):
            return None
    return "participant rows name the session's organisation"


def r_deleted_list(req, dj, rs, diffs, ctx):
    if nm(req) != "participants deleted" or not refused(rs, 403, NOT_YOURS) or not ok(dj):
        return None
    sid, db = req["path"].rstrip("/").rsplit("/", 1)[1], seed_db(ctx)
    gone = one(db, "SELECT CONCAT(is_deleted, '|', created_by) FROM mentorship_session WHERE id = %s", sid)
    links = one(db, "SELECT COUNT(*) FROM mentorship_session_user_link WHERE session_id = %s", sid)
    if gone == f"1|{req['meta']['user']}" and ok(dj)["pagination"]["count"] == int(links) \
            and all(r["session_id"] == sid for r in ok(dj)["data"]):
        return "the creator's deleted session has no participant list"
    return None


def r_dropdown(req, dj, rs, diffs, ctx):
    if not nm(req).startswith("ig dropdown ") or ok(dj) is None or ok(rs) is None:
        return None
    db, uid = seed_db(ctx), req["meta"]["user"]
    grants = sql(db, """SELECT DISTINCT g.scope_type, g.scope_id FROM mentor_scope_grant g JOIN mentor_application a
                        ON a.id = g.application_id WHERE a.user_id = %s AND a.status = 'APPROVED'
                        AND g.is_active = 1""", uid)
    if any(t.upper() == "MENTOR" for t, _ in grants):
        want = sql(db, "SELECT id, name FROM interest_group WHERE status = 'active' ORDER BY id")
    else:
        igs = sorted({i.lower() for t, i in grants if t.upper() == "IG_MENTOR" and i != "NULL"})
        want = [r for r in sql(db, "SELECT id, name FROM interest_group ORDER BY id") if r[0].lower() in igs]
    links = sql(db, """SELECT g.id, g.name FROM interest_group g WHERE g.id IN (SELECT ig_id FROM user_ig_link
                       WHERE user_id = %s AND assignment_type = 'MENTOR' AND is_active = 1)""", uid)
    pairs = lambda xs: [[x["id"], x["name"]] for x in xs]  # noqa: E731
    if pairs(ok(rs)) == [list(r) for r in want] and sorted(pairs(ok(dj))) == sorted(map(list, links)):
        return "the groups of the caller's IG grants on approved applications (recomputed); Django's MENTOR links"
    return None


GRANTS = """SELECT DISTINCT g.scope_type, g.scope_id FROM mentor_scope_grant g JOIN mentor_application a
    ON a.id = g.application_id WHERE a.user_id = %s AND a.status = 'APPROVED' AND g.is_active = 1"""
MENTOR_LINKS = "SELECT ig_id FROM user_ig_link WHERE user_id = %s AND assignment_type = 'MENTOR' AND is_active = 1"


def requested(db: str, groups: list[str], word: str | None) -> list[str]:
    """requests::for_mentor's rows for IG scopes `groups`: REQUESTED, live IG sessions, searched in the title and the
    requester's name, in id order."""
    if not groups:
        return []
    find = " AND (s.title LIKE %s OR r.full_name LIKE %s)" if word is not None else ""
    return [r[0] for r in sql(db, f"""SELECT s.id FROM mentorship_session s LEFT JOIN user r ON r.id = s.requested_by
        WHERE s.status = 'REQUESTED' AND s.is_deleted = 0 AND s.session_type = 'IG_SESSION'
        AND s.entity_id IN ({', '.join(['%s'] * len(groups))}){find} ORDER BY s.id""",
                              *groups, *([f"%{word}%"] * 2 if word is not None else []))]


def r_student_requests(req, dj, rs, diffs, ctx):
    if not nm(req).startswith("student requests ") or not (ok(dj) and ok(rs)):
        return None
    db, uid, query = seed_db(ctx), req["meta"]["user"], req["path"].partition("?")[2]
    grants = sql(db, GRANTS, uid)
    igs = sorted({i.lower() for t, i in grants if t.upper() == "IG_MENTOR" and i != "NULL"})
    links = sorted({r[0].lower() for r in sql(db, MENTOR_LINKS, uid)})
    if any(t.upper() == "MENTOR" for t, _ in grants) or igs == links:
        return None
    found = re.search(r"(?:^|&)search=([^&]*)", query)
    word = unquote(found[1]) if found else None
    mine, theirs = requested(db, igs, word), requested(db, links, word)
    want, page, other = pagination(len(mine), query), ok(rs), ok(dj)
    start = (want["_index"] - 1) * want["_per"]
    shown = {r["id"]: r for r in other["data"]}
    if page["pagination"] == pager(want) and [r["id"] for r in page["data"]] == mine[start:start + want["_per"]] \
            and other["pagination"] == pager(pagination(len(theirs), query)) and set(shown) <= set(theirs) \
            and all(shown.get(r["id"], r) == r for r in page["data"]):
        return "the requests of the caller's IG grants (recomputed); Django's those of its MENTOR links"
    return None


# ------------------------------------------------------------------------------------------------ write-phase lists


def multiset(rows) -> list[str]:
    return sorted(canon(bare(r)) for r in rows)


def early(req) -> dict:
    """What Rust keeps of `s_early`: Django completed it before its start (W4-MEN-13)."""
    return {"title": title(req, "s_early session"), "status": "SCHEDULED"}


def lists_agree(dj_page: dict, rs_page: dict, drop: set, fix, sort: str) -> bool:
    """Both whole lists on one page; Rust's is Django's without the rows titled in `drop`, each changed by `fix`,
    as multisets, and runs by `sort`, then id."""
    d, r = dj_page["data"], rs_page["data"]
    if dj_page["pagination"]["count"] != len(d) or rs_page["pagination"]["count"] != len(r):
        return False
    want = [fix(x) for x in d if x["title"] not in drop]
    return len(d) - len(want) == len(drop) and multiset(want) == multiset(r) \
        and [(x[sort], x["id"]) for x in r] == sorted((x[sort], x["id"]) for x in r)


def r_session_lists(req, dj, rs, diffs, ctx):
    n, t = nm(req), mark(req["meta"]["seed"])
    if n not in ("w admin list", "w list own") or not (ok(dj) and ok(rs)):
        return None
    drop = {title(req, k) for k, who in REFUSED.items() if n == "w admin list" or who == "ig_m"}
    fix = lambda x: {**x, **early(req)} if x["title"] == f"{t} s_early session" else x  # noqa: E731
    if "perPage=50" in req["path"] and lists_agree(ok(dj), ok(rs), drop, fix, "starts_at"):
        return "without the sessions only Django created; s_early still open (Rust refused its early completion)"
    return None


def r_w_available(req, dj, rs, diffs, ctx):
    f = fx(req)
    if nm(req) != "w available" or not (ok(dj) and ok(rs)) or "perPage=50" not in req["path"]:
        return None
    me, co = f["mentee1"][0], f["orgs"]["co"]
    drop = {title(req, k) for k, who in REFUSED.items() if who == "ig_m"} | {title(req, "company")}
    if one(seed_db(ctx), "SELECT COUNT(*) FROM user_organization_link WHERE user_id = %s AND org_id = %s", me,
           co) != "0":
        return None  # the mentee is no member of the company
    rows, mine = ok(rs)["data"], [x for x in ok(dj)["data"] if x["title"] not in drop]
    kept = [x for x in rows if x["id"] == f["ids"]["s_early"]]
    if len(kept) != 1 or {k: kept[0][k] for k in ("title", "status")} != early(req) \
            or (kept[0]["created_by_id"], kept[0]["entity_id"]) != (f["ig_m"][0], f["ig"]):
        return None
    if multiset(mine) == multiset(x for x in rows if x is not kept[0]) and len(ok(dj)["data"]) == \
            ok(dj)["pagination"]["count"] and ok(rs)["pagination"]["count"] == len(rows) \
            and [x["id"] for x in rows] == sorted(x["id"] for x in rows):
        return "without the sessions Rust refused and the company's; s_early still open"
    return None


def r_w_participants(req, dj, rs, diffs, ctx):
    f = fx(req)
    if nm(req) != "w participants" or not (ok(dj) and ok(rs)):
        return None
    added = [x for x in ok(dj)["data"] if x["user_id"] == f["add_t"][0]]
    rows = ok(rs)["data"]
    if len(added) == 1 and added[0]["participant_role"] == "MENTEE" and multiset(
            x for x in ok(dj)["data"] if x is not added[0]) == multiset(rows) and [x["id"] for x in rows] == sorted(
            x["id"] for x in rows) and ok(rs)["pagination"]["count"] == ok(dj)["pagination"]["count"] - 1:
        return "without the participant only Django added"
    return None


def r_after_delete(req, dj, rs, diffs, ctx):
    f = fx(req)
    if nm(req) != "w participants after delete" or not (ok(dj) and ok(rs)):
        return None
    me = f["ig_m"][0]
    fix = lambda x: {**x, "feedback": None} if x["user_id"] == me and x["participant_role"] == "MENTOR" and x[  # noqa
        "feedback"] == title(req, "my own") else x
    if multiset(map(fix, ok(dj)["data"])) == multiset(ok(rs)["data"]) and paths(diffs) and all(
            p.endswith(".feedback") for p in paths(diffs)):
        return "the completed session Rust kept, without the mentor's own feedback"
    return None


def r_analytics(req, dj, rs, diffs, ctx):
    if nm(req) != "w analytics after delete" or not (ok(dj) and ok(rs)):
        return None
    d, r = ok(dj), ok(rs)
    gone = sum(1 for who in REFUSED.values() if who == "ig_m")  # the past and seatless sessions
    want = {**d, "sessions": {**d["sessions"], "total": d["sessions"]["total"] - gone + 1,
                              "completed": d["sessions"]["completed"] - 1 + 1,
                              "upcoming": d["sessions"]["upcoming"] - gone + 1},
            "hours_contributed": round(d["hours_contributed"] - 1.0, 2)}  # s_early's hour (setup: one hour)
    if r == want:
        return "Django's counts less the refused creates and s_early's completion, plus the completed s_done"
    return None


def slot_rows(req, dj, rs, ctx) -> list | None:
    """Rust's slots of a slot list as Django's with the refused move undone (W4-MEN-18), or None."""
    f, n = fx(req), nm(req)
    if n not in ("w slots", "w public availability") or ok(dj) is None or ok(rs) is None:
        return None
    rows = lambda res: ok(res)["data"] if n == "w slots" else ok(res)  # noqa: E731
    sl1 = f["ids"]["sl1"]
    moved = [x for x in rows(dj) if x["id"] == sl1]
    if len(moved) != 1 or moved[0]["ig_id"] != f["ig2"]:
        return None
    name = one(seed_db(ctx), "SELECT name FROM interest_group WHERE id = %s", f["ig"])
    fix = lambda x: {**x, "ig_id": f["ig"], "ig_name": name} if x["id"] == sl1 else x  # noqa: E731
    return rows(rs) if multiset(map(fix, rows(dj))) == multiset(rows(rs)) else None


def r_slot_lists(req, dj, rs, diffs, ctx):
    if slot_rows(req, dj, rs, ctx) is not None and all(p.endswith((".ig_id", ".ig_name")) for p in paths(diffs)):
        return "the slot Rust did not move is still in its group"
    return None


def r_public_slot_order(req, dj, rs, diffs, ctx):
    rows = slot_rows(req, dj, rs, ctx) if nm(req) == "w public availability" else None
    if rows is None or any(p.startswith("<") for p in paths(diffs)):
        return None
    by = [(x["weekday"], x["start_time"], x["id"]) for x in rows]
    return "the slot Rust did not move is still in its group; Rust's slots by weekday, start, then id" \
        if by == sorted(by) else None


def opp_fix(req, x: dict) -> dict:
    """Rust's version of an opportunity row Django changed: the refused link (W4-MEN-23) and the revoked creator's
    edit, publish and archive (W4-MEN-11) were not made."""
    if x["title"] == title(req, "o_draft edited") and x["application_url"] == "mailto:x@parity.example":
        return {**x, "application_url": "https://apply.parity.example/w4b"}
    if x["title"] == title(req, "o_rev edited"):
        return {**x, "title": title(req, "o_rev intern"), "status": "DRAFT"}
    return x


def opp_lists(req, dj, rs, names: tuple) -> bool:
    if nm(req) not in names or not (ok(dj) and ok(rs)):
        return False
    drop = {title(req, k) for k in ("backwards", "ftp", "text")}
    want = [opp_fix(req, x) for x in ok(dj)["data"] if x["title"] not in drop]
    rows = ok(rs)["data"]
    return multiset(want) == multiset(rows) and ok(rs)["pagination"]["count"] == len(rows) == len(want) \
        and ok(dj)["pagination"]["count"] == len(ok(dj)["data"]) and [x["id"] for x in rows] == sorted(
            x["id"] for x in rows)


def r_opp_lists(req, dj, rs, diffs, ctx):
    if opp_lists(req, dj, rs, ("w opportunities",)):
        return "without the opportunities and the link Rust refused, and the revoked creator's edits"
    return None


def r_public_opps(req, dj, rs, diffs, ctx):
    if opp_lists(req, dj, rs, ("w public opportunities", "w public opportunities search")):
        return "the published opportunity with the link Rust kept (it refused the non-http one)"
    return None


def r_opp_publish(req, dj, rs, diffs, ctx):
    if nm(req) != "w opportunity publish" or paths(diffs) != {"<rows:mx>"} or not (
            says(dj, 200, "Opportunity published successfully.") and says(rs, 200,
                                                                         "Opportunity published successfully.")):
        return None
    rows = next(x for x in diffs if x["path"] == "<rows:mx>")
    d, r = rows["dj"], rows["rs"]
    url = lambda rows: sorted(canon([x[0], x[1], x[2].replace("mailto:x@parity.example",  # noqa: E731
                                                              "https://apply.parity.example/w4b")]) for x in rows)
    if any("mailto:" in x[2] for x in d["added"]) and all(url(d[k]) == sorted(map(canon, r[k]))
                                                         for k in ("added", "removed")):
        return "published with the link Rust kept (it refused the non-http one)"
    return None


RULES = (("W4-MEN-10-15", r_available), ("W4-MEN-16", r_entity_names), ("W4-MEN-14", r_deleted_list),
         ("W4-MEN-9", r_dropdown), ("W4-MEN-9", r_student_requests), ("W4-MEN-13-30", r_session_lists),
         ("W4-MEN-10-13-15-30", r_w_available),
         ("W4-MEN-15", r_w_participants), ("W4-MEN-14-17", r_after_delete), ("W4-MEN-13-14-30", r_analytics),
         ("W4-MEN-18", r_slot_lists), ("W4-MEN-18-39", r_public_slot_order),
         ("W4-MEN-11-23", r_opp_lists), ("W4-MEN-23", r_public_opps),
         ("W4-MEN-23", r_opp_publish)) + WRITE_RULES
