"""Wave 4b `mx:` refusal rules and the helpers both `mx` rule modules use. See `rules_mentors_more` for what each
rule checks.

A refused write checks Rust's documented refusal, what Django did instead (its answer and, when the saved diffs
still hold it, its `mx` row change) and that Rust changed nothing: the `mx` delta when there is one, else Rust's
copy (in a run the request's rows are still there; a replay keeps 20 diffs, which cuts the row change off a
refusal whose answers differ in many fields, and the rows are gone by then).
"""

from __future__ import annotations

import datetime as dt

from .b_common import WHEN, mark
from .common import at
from .rules_answers import delta, django_failed, envelope_only, ok, says, unmasked
from .rules_mentors_writes import code, fx, nm, one, paths, refused  # noqa: F401  (re-exported)

# The creates Django made and Rust refused (W4-MEN-30): title tail -> the creator's fixture key.
REFUSED = {"past": "ig_m", "no seats": "ig_m", "global": "g_m"}
COMPLETED = "Session marked as completed."
NOT_ELIGIBLE = "This user is not eligible to join this session."
BAD_URL = {"application_url": ["Enter a valid URL."]}
OPP_GONE = "Opportunity not found."


def seed_db(ctx: dict) -> str:
    """Django's copy: the clean seed in a replay (the read phase ran on the seed)."""
    return ctx["args"].dj_db


def title(req: dict, tail: str) -> str:
    return f"{mark(req['meta']['seed'])} {tail}"


def bare(row: dict) -> dict:
    """A list row without the values each server makes (ids, write times, the parent's new id)."""
    return {k: v for k, v in unmasked(row).items() if k != "parent_session_id"}


def entity_name(ctx: dict, req: dict, kind: str, eid: str) -> str | None:
    """The name Rust gives a session's entity: the setup's organisations by their fixed titles, else the seed's."""
    for key, oid in (fx(req).get("orgs") or {}).items():
        if oid == eid:
            return title(req, f"mx mx{key}")
    if kind == "IG_SESSION":
        return one(seed_db(ctx), "SELECT name FROM interest_group WHERE id = %s", eid)
    return one(seed_db(ctx), "SELECT title FROM organization WHERE id = %s", eid)


def kept(diffs: list[dict], ctx: dict, dj_made, query: str, *args: str) -> bool:
    """Rust changed no `mx` row: with the row change saved, Rust's side is empty and Django's passes `dj_made`;
    without it, Rust's copy holds no row `query` counts (a run sees the request's rows; Django's change is then
    checked by the rule's answer checks)."""
    got = delta(diffs, "mx")
    if got is not None:
        return not got[1]["added"] and not got[1]["removed"] and dj_made(got[0])
    return one(ctx["args"].rs_db, query, *args) == "0"


def added(kind: str, name: str, test=lambda v: True):
    """A `dj_made` test: Django added an `mx` row of `kind` named `name` whose value passes `test`."""
    return lambda change: any(r[0] == kind and r[1] == name and test(r[2]) for r in change["added"])


SESSION = "SELECT COUNT(*) FROM mentorship_session WHERE title = %s"


def r_create_refused(req, dj, rs, diffs, ctx):
    n, b = nm(req), req.get("body") or {}
    tail = {"w create past": "past", "w create no seats": "no seats", "w create global unknown entity": "global"}.get(n)
    if not tail or not says(dj, 200, "Session created successfully.") or rs["status"] != 400 or code(rs) != 400:
        return None
    msg, made = rs["json"].get("message") or {}, ok(dj)
    if (made["title"], made["max_participants"], made["entity_id"]) != (  # a replay rebuilds the body's times
            b["title"], b["max_participants"], b["entity_id"]) or b["title"] != title(req, tail):
        return None
    if tail == "past":
        fits = msg == {"general": [], "starts_at": ["Session start time must be in the future."]} \
            and made["starts_at"].replace("T", " ").rstrip("Z") < at()
    elif tail == "no seats":
        fits = msg == {"general": [], "max_participants": ["Ensure this value is greater than or equal to 1."]} \
            and b["max_participants"] == 0
    else:
        fits = msg == {"general": [], "entity_id": [f'Invalid pk "{b["entity_id"]}" - object does not exist.']} \
            and one(seed_db(ctx), "SELECT COUNT(*) FROM interest_group WHERE id = %s", b["entity_id"]) == "0" \
            and req["meta"]["user"] == fx(req)["g_m"][0]
    if fits and envelope_only(diffs) and kept(diffs, ctx, added("sess", b["title"]), SESSION, b["title"]):
        return "a session needs a future start, a seat and an existing entity"
    return None


def span(row: str) -> float:
    """Seconds between a `sess` row's start and end."""
    parts = row.split("|")
    t = [dt.datetime.strptime(p, "%Y-%m-%d %H:%M:%S") for p in parts[4:6]]
    return (t[1] - t[0]).total_seconds()


def r_complete_short(req, dj, rs, diffs, ctx):
    f = fx(req)
    if nm(req) != "w complete short" or not django_failed(dj) or not says(rs, 200, COMPLETED):
        return None
    got = delta(diffs, "mx")
    if got is None or not envelope_only(diffs):
        return None
    d, r = got
    me, sess = f["ig_m"][0], [x for x in d["added"] if x[0] == "sess"]
    link = (f"{me}|MENTOR|INVITED|-|-|-|-", f"{me}|MENTOR|ATTENDED|-|-|-|-")  # no minutes under one minute
    name = title(req, "s_short session")
    if len(sess) == 1 and sess[0][1] == name and sess[0][2].startswith("COMPLETED|") and span(sess[0][2]) < 60 \
            and not [x for x in d["added"] + d["removed"] if x[0] != "sess"] \
            and sorted(map(tuple, r["added"])) == sorted([tuple(sess[0]), ("sul", name, link[1])]) \
            and sorted(map(tuple, r["removed"])) == sorted([tuple(x) for x in d["removed"]] + [("sul", name, link[0])]):
        return "completion is one transaction; under a minute it records no minutes (Django: 500 after the status)"
    return None


def r_complete_early(req, dj, rs, diffs, ctx):
    f = fx(req)
    if nm(req) != "w complete early" or not refused(rs, 400, "A session cannot be marked completed before it starts.") \
            or not says(dj, 200, COMPLETED) or not envelope_only(diffs):
        return None
    name, me = title(req, "s_early session"), f["ig_m"][0]
    made = added("sess", name, lambda v: v.startswith("COMPLETED|") and v.split("|")[4] > at())
    if kept(diffs, ctx, lambda c: made(c) and added("sul", name, lambda v: v.startswith(f"{me}|MENTOR|ATTENDED|"))(c),
            "SELECT COUNT(*) FROM mentorship_session WHERE id = %s AND status <> 'SCHEDULED'", f["ids"]["s_early"]):
        return "a session cannot be completed before it starts"
    return None


def r_delete_completed(req, dj, rs, diffs, ctx):
    f = fx(req)
    if nm(req) != "w delete completed" or not refused(rs, 400, "A completed session cannot be deleted.") \
            or not says(dj, 200, "Session deleted successfully.") or not envelope_only(diffs):
        return None
    gone = added("sess", title(req, "s_done session"), lambda v: v.startswith("COMPLETED|") and v.split("|")[12] == "1")
    if delta(diffs, "mx") and kept(diffs, ctx, gone, "SELECT COUNT(*) FROM mentorship_session WHERE id = %s AND "
                                   "is_deleted = 1", f["ids"]["s_done"]):
        return "a completed session cannot be deleted"
    return None


LINK = "SELECT COUNT(*) FROM mentorship_session_user_link WHERE session_id = %s AND user_id = %s"


def r_join_refused(req, dj, rs, diffs, ctx):
    f = fx(req)
    if nm(req) != "w join campus" or not refused(rs, 400, "You are not eligible to join this session.") or not says(
            dj, 200, "Successfully joined the session.") or not envelope_only(diffs):
        return None
    me, col, sid = f["mentee2"][0], f["orgs"]["col"], f["ids"]["s_camp"]
    newer = one(seed_db(ctx), """SELECT COUNT(*) FROM user_organization_link l JOIN organization o ON o.id = l.org_id
                                 WHERE l.user_id = %s AND o.org_type = 'College' AND l.verified = 1
                                 AND l.created_at > %s AND l.org_id <> %s""", me, WHEN, col)
    j = ok(dj)
    if newer != "0" and (j["user_id"], j["session_id"], j["participant_role"]) == (me, sid, "MENTEE") and kept(
            diffs, ctx, added("sul", title(req, "s_camp session"), lambda v: v.startswith(f"{me}|MENTEE|")), LINK,
            sid, me):
        return "the campus is the mentee's newest verified college, which is another one"
    return None


def r_add_refused(req, dj, rs, diffs, ctx):
    f, n = fx(req), nm(req)
    if n not in ("w add", "w add again") or not refused(rs, 400, NOT_ELIGIBLE) or not envelope_only(diffs):
        return None
    them, sid = f["add_t"][0], f["ids"]["s_sched"]
    if (req.get("body") or {}).get("muid") != f["add_t"][1] or one(
            seed_db(ctx), "SELECT COUNT(*) FROM user_ig_link WHERE user_id = %s AND ig_id = %s AND is_active = 1",
            them, f["ig"]) != "0":
        return None
    if n == "w add again":
        fine = refused(dj, 400, "This user is already a participant of this session.") and delta(diffs, "mx") is None
    else:
        fine = says(dj, 200, "Successfully added participant to the session.") and ok(dj)["user_id"] == them
    if fine and kept(diffs, ctx, added("sul", title(req, "s_sched renamed"), lambda v: v.startswith(f"{them}|")),
                     LINK, sid, them):
        return "the mentor may add only a user in the session's audience"
    return None


def r_feedback_mentor(req, dj, rs, diffs, ctx):
    f, b = fx(req), req.get("body") or {}
    if nm(req) != "w feedback by mentor" or not refused(rs, 404, "You are not a participant of this session.") \
            or not says(dj, 200, "Feedback submitted successfully.") or not envelope_only(diffs):
        return None
    j, me = ok(dj), f["ig_m"][0]
    if (j["user_id"], j["participant_role"], j["feedback"], j["session_id"]) == (
            me, "MENTOR", b["feedback"], f["ids"]["s_done"]) and kept(
            diffs, ctx, added("sul", title(req, "s_done session"), lambda v: v.startswith(f"{me}|MENTOR|")),
            "SELECT COUNT(*) FROM mentorship_session_user_link WHERE id = %s AND feedback IS NOT NULL",
            f["ids"]["l_done_m"]):
        return "feedback needs the caller's own MENTEE link"
    return None


def r_slot_patch(req, dj, rs, diffs, ctx):
    f, b = fx(req), req.get("body") or {}
    if nm(req) != "w slot patch other ig" or not refused(rs, 403, "You are not assigned as a mentor for this Interest "
                                                                  "Group.") or not envelope_only(diffs):
        return None
    me, ig2 = f["ig_m"][0], f["ig2"]
    mine = one(seed_db(ctx), """SELECT COUNT(*) FROM mentor_scope_grant g JOIN mentor_application a
                                ON a.id = g.application_id WHERE a.user_id = %s AND a.status = 'APPROVED'
                                AND g.is_active = 1 AND (g.scope_type = 'MENTOR' OR (g.scope_type = 'IG_MENTOR'
                                AND g.scope_id = %s))""", me, ig2)  # availability::write::may_use_group
    if says(dj, 200, "Availability slot updated successfully.") and ok(dj)["ig"] == b["ig"] == ig2 and mine == "0" \
            and kept(diffs, ctx, added("slot", me, lambda v: v.startswith(f"{ig2}|")),
                     "SELECT COUNT(*) FROM mentor_availability_slot WHERE id = %s AND ig_id = %s", f["ids"]["sl1"], ig2):
        return "a slot edit checks the group as a create does"
    return None


def r_availability_deactivated(req, dj, rs, diffs, ctx):
    f = fx(req)
    if nm(req) != "w public availability deactivated" or not refused(rs, 404, "Mentor profile not found.") \
            or dj["status"] != 200 or ok(dj) != [] or not envelope_only(diffs):
        return None
    um = req["path"].rstrip("/").rsplit("/", 1)[1]
    if um == f["um"]["off_m"] and one(ctx["args"].rs_db, "SELECT COUNT(*) FROM user_mentor WHERE id = %s AND "
                                                         "is_active = 1", um) == "0":
        return "a deactivated mentor's availability is not public"
    return None


OPP = "SELECT COUNT(*) FROM ig_opportunity WHERE title = %s"


def r_opp_url(req, dj, rs, diffs, ctx):
    n, b = nm(req), req.get("body") or {}
    url = b.get("application_url", "https://")
    if n not in ("w opportunity ftp url", "w opportunity text url", "w opportunity ends first",
                 "w opportunity patch url") or rs["status"] != 400 or code(rs) != 400 or dj["status"] != 200:
        return None
    msg = {k: v for k, v in (rs["json"].get("message") or {}).items() if k != "general"}
    if n == "w opportunity ends first":
        fits = msg == {"non_field_errors": ["Opportunity start time must be before end time."]} \
            and b["starts_at"] > b["ends_at"]
    else:
        fits = msg == BAD_URL and not url.startswith(("http://", "https://"))
    j = ok(dj)
    if n == "w opportunity patch url":
        name = j["title"]
        check = ("SELECT COUNT(*) FROM ig_opportunity WHERE id = %s AND application_url = %s", fx(req)["ids"]["o_draft"],
                 url)
    else:
        name, check = b["title"], (OPP, b["title"])
    if fits and j["application_url"] == url and envelope_only(diffs) and kept(
            diffs, ctx, added("opp", name, lambda v: f"|{url}|" in v), *check):
        return "an opportunity takes an http(s) link and a start before its end"
    return None


def r_after_revoke(req, dj, rs, diffs, ctx):
    f, n = fx(req), nm(req)
    if not n.startswith("w opportunity ") or not n.endswith(" after revoke") or not refused(rs, 404, OPP_GONE) \
            or dj["status"] != 200 or not envelope_only(diffs):
        return None
    me, oid = f["rev_m"][0], f["ids"]["o_rev"]
    if req["meta"]["user"] != me or f"/opportunities/{oid}/" not in req["path"]:
        return None
    held = one(ctx["args"].rs_db, """SELECT COUNT(*) FROM mentor_scope_grant g JOIN mentor_application a
                                     ON a.id = g.application_id WHERE a.user_id = %s AND a.status = 'APPROVED'
                                     AND g.is_active = 1 AND g.scope_id = %s""", me, f["ig"])
    if held != "0":
        return None
    if req["method"] == "GET":
        fine = ok(dj)["id"] == oid and delta(diffs, "mx") is None
    else:
        fine = kept(diffs, ctx, lambda c: any(r[0] == "opp" for r in c["added"]),
                    "SELECT COUNT(*) FROM ig_opportunity WHERE id = %s AND (status <> 'DRAFT' OR title <> %s)", oid,
                    title(req, "o_rev intern"))
    return "managing an opportunity needs a current grant on its group" if fine else None


WRITE_RULES = (("W4-MEN-30", r_create_refused), ("W4-MEN-13", r_complete_short), ("W4-MEN-13", r_complete_early),
               ("W4-MEN-14", r_delete_completed), ("W4-MEN-15", r_join_refused), ("W4-MEN-15", r_add_refused),
               ("W4-MEN-17", r_feedback_mentor), ("W4-MEN-18", r_slot_patch),
               ("W4-MEN-10", r_availability_deactivated), ("W4-MEN-23", r_opp_url), ("W4-MEN-11", r_after_revoke))
