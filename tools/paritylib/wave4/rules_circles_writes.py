"""Wave 4a rules: the learning circle writes (`lc:w ...`), on the seed's own circle `main` and its meetings.

The seed's rows are gone once its last request has run, so these rules check the answers, the rows each request
changed (`<rows:lc>`, a delta) and the fixtures; reads of rows that outlive the run (users, organisations) are
checked in the copy.
- Refusals (`REFUSALS`): Rust's documented text and none of the checked rows changed, with the input that makes
  the case: an organisation the creator holds no verified link to (W4-LC-15), lengths and shapes past the columns
  (W4-LC-3), a duration over 24 hours (W4-LC-20), the RSVP-only leave inside 30 minutes (W4-LC-12), leaving after
  joining and joining again (W4-LC-16), accepting an invitation for the invitee (W4-LC-19), inviting a user who
  asked to join (W4-LC-5), and the join Rust had already made on the lower-case code (W4-LC-13).
- `W4-LC-4` a partial meeting edit changes only the title; the next edit's old row differs by that title only.
- `W4-LC-13` the lower-case code joins, with the join karma once.
- `W4-LC-6` a refused user asks again: the refused link becomes a pending request, the lead is told.
- `W4-LC-19` an invitation's `lead` is ignored; `members/add/` sends an invitation; the roster, `user-circles/`
  and the sent invitations then lack the two people Django enrolled without their consent.
- `W4-LC-5` the sent invitations lack the one Rust refused (the user had asked to join).
- `W4-LC-10` withdrawing a report that earned no karma log takes no karma (Django lowered the wallet anyway).
- `wallets` a write both servers made alike, whose only difference is the balance an earlier intended
  difference left (Django's second join karma, W4-LC-16): every wallet moved by the same amount.
- `W4-LC-8, 17, 18` a circle's `next_meetup` names its creator and shows the join code to the meeting's creator
  only; `meet_link` is null for anyone outside the circle.
- `W4-LC-1` the invitee's own invitation by link (Django: 500).
- `W4-LC-20` the circle's page after Django stored a 2 000 000 000-hour meeting (Django: 500); when Django's page
  still answers (the huge meeting is not its `next_meetup`), Django's page with two members fewer (`W4-LC-19`) and
  the next meeting as Rust shows it to a member (`W4-LC-8, 17, 18`).
"""

from __future__ import annotations

from ..core import sql
from .rules_answers import (body, delta, django_failed, general, mark_of, ok, only, rows_of, rs_unchanged_dj_changed,
                            same_multiset, says, unchanged, unmasked, wallet_moves, without)

L = "/api/v1/dashboard/learningcircle/"
LONG = "Ensure this field has no more than {} characters."
ATTENDEES = "attendees must map each attendee's user id to true or false."
ALREADY = "You have already joined the Circle Meeting"
NO_LEAVE = "You cannot leave the Circle Meeting after joining it"


def fx_of(req: dict) -> dict:
    return req["meta"]["fx"]


def caller(req: dict) -> str | None:
    return req["meta"]["user"]


def link_of(cell: str) -> dict:
    """A `ucl` row's third column."""
    keys = ("user", "lead", "invited", "accepted", "invited_by", "active", "assignment")
    return dict(zip(keys, cell.split("|")))


def attendee(cell: str) -> dict:
    keys = ("user", "joined", "reported", "approved", "text", "link")
    return dict(zip(keys, cell.split("|")))


def foreign_org(req, dj, rs, diffs, ctx) -> bool:
    """The organisation sent is one the creator holds no verified link to."""
    org = (req.get("body") or {}).get("org")
    return bool(org) and not sql(ctx["args"].rs_db, """SELECT 1 FROM user_organization_link WHERE user_id = %s
                                                     AND org_id = %s AND verified = 1""", caller(req), org)


def text_longer(field: str, limit: int):
    return lambda req, dj, rs, diffs, ctx: len(str((req.get("body") or {}).get(field, ""))) > limit and django_failed(dj)


def bad_attendees(req, dj, rs, diffs, ctx) -> bool:
    a = (req.get("body") or {}).get("attendees")
    return django_failed(dj) and not (isinstance(a, dict) and all(isinstance(v, bool) for v in a.values()))


def dj_cma(pick):
    """Django changed the caller's attendee row as `pick(added, removed)` says."""
    def test(req, dj, rs, diffs, ctx) -> bool:
        change = delta(diffs, "lc")
        if change is None:
            return False
        added, removed = (rows_of(change[0], "cma"))
        mine = lambda rows: [attendee(r[2]) for r in rows if attendee(r[2])["user"] == caller(req)]  # noqa: E731
        return pick(mine(added), mine(removed))
    return test


def dj_link_added(invited: str):
    def test(req, dj, rs, diffs, ctx) -> bool:
        change = delta(diffs, "lc")
        added, _ = rows_of(change[0], "ucl") if change else ([], [])
        return any(link_of(r[2])["invited"] == invited for r in added)
    return test


def dj_accepted_invite(req, dj, rs, diffs, ctx) -> bool:
    change = delta(diffs, "lc")
    _, removed = rows_of(change[0], "ucl") if change else ([], [])
    return any(link_of(r[2])["invited"] == "1" and link_of(r[2])["accepted"] == "-" for r in removed)


# name -> (codes, Rust's general text, Rust's `response` (None: not checked), what makes the case)
REFUSALS = {
    "lc:w create foreign org": ("W4-LC-15", "Learning Circle creation failed",
                                {"org": ["You can only place a circle in an organization you are a verified member of."]},
                                foreign_org),
    "lc:w put foreign org": ("W4-LC-15", "Learning Circle update failed",
                             {"org": ["You can only place a circle in an organization you are a verified member of."]},
                             foreign_org),
    "lc:w create long description": ("W4-LC-3", "Learning Circle creation failed", {"description": [LONG.format(1000)]},
                                     text_longer("description", 1000)),
    "lc:w meet create huge duration": ("W4-LC-20", "Circle Meeting creation failed",
                                       {"duration": ["Ensure this value is less than or equal to 24."]},
                                       lambda req, *_: (req.get("body") or {}).get("duration", 0) > 24),
    "lc:w meet create long link": ("W4-LC-3", "Circle Meeting creation failed", {"meet_link": [LONG.format(100)]},
                                   text_longer("meet_link", 100)),
    "lc:w attendee-report post long link": ("W4-LC-3", "report_link: " + LONG.format(200), {},
                                            text_longer("report_link", 200)),
    "lc:w report post list": ("W4-LC-3", ATTENDEES, {}, bad_attendees),
    "lc:w report strings": ("W4-LC-3", ATTENDEES, {}, bad_attendees),
    "lc:w leave soon": ("W4-LC-12", "Cannot remove RSVP within 30 minutes of the meeting start time", {},
                        dj_cma(lambda add, rem: not add and [r["joined"] for r in rem] == ["0"])),
    "lc:w leave live": ("W4-LC-16", NO_LEAVE, {}, dj_cma(lambda add, rem: not add and [r["joined"] for r in rem] == ["1"])),
    "lc:w leave live alias": ("W4-LC-16", NO_LEAVE, {},
                              dj_cma(lambda add, rem: not add and [r["joined"] for r in rem] == ["1"])),
    "lc:w join again alias": ("W4-LC-16", ALREADY, {}, dj_cma(lambda add, rem: [r["joined"] for r in add] == ["1"])),
    "lc:w join": ("W4-LC-13", ALREADY, {}, dj_cma(lambda add, rem: [r["joined"] for r in add] == ["1"])),
    "lc:w accept invite for invitee": ("W4-LC-19", "Only the invited user can accept an invitation", {},
                                       dj_accepted_invite),
    "lc:w invite requester": ("W4-LC-5", "This user has already asked to join. Answer their join request instead.", {},
                              dj_link_added("1")),
}


def r_refusals(req, dj, rs, diffs, ctx):
    if req["name"] not in REFUSALS:
        return None
    codes, text, response, case = REFUSALS[req["name"]]
    fine = (says(rs, 400, text) and (not response or body(rs) == response) and unchanged(diffs, "lc")
            and (dj["status"] == 500 or rs_unchanged_dj_changed(diffs, "lc")) and case(req, dj, rs, diffs, ctx))
    return f"{codes}: refused, nothing changed" if fine else None


def r_partial_edit(req, dj, rs, diffs, ctx):
    name = req["name"]
    if name not in ("lc:w meet edit partial", "lc:w meet edit alias"):
        return None
    change = delta(diffs, "lc")
    if change is None:
        return None
    a, b = change
    if name == "lc:w meet edit partial":
        added, removed = rows_of(b, "cml")
        title = (req.get("body") or {}).get("title")
        fine = (says(rs, 200, "Circle Meeting updated successfully") and dj["status"] == 400 and not a["added"]
                and not a["removed"] and len(added) == len(removed) == 1 and added[0][1] == title
                and added[0][2] == removed[0][2] and set(req["body"]) == {"title"} and len(b["added"]) == 1)
        return "W4-LC-4: a partial edit changes the title only" if fine else None
    title = f"{mark_of(req)} m_edit partial"
    renamed = [r for r in a["removed"] if r[0] == "cml"]
    mine = [r for r in b["removed"] if r[0] == "cml"]
    fine = (a["added"] == b["added"] and len(renamed) == len(mine) == 1 and mine[0][1] == title
            and mine[0][2] == renamed[0][2] and only(diffs, "<rows:"))
    return "W4-LC-4: the old row is the one the partial edit left" if fine else None


def r_lower_code(req, dj, rs, diffs, ctx):
    if req["name"] != "lc:w join lower code":
        return None
    change = delta(diffs, "lc")
    if change is None:
        return None
    a, b = change
    sent = (req.get("body") or {}).get("meet_code", "")
    joined = [attendee(r[2]) for r in b["added"] if r[0] == "cma"]
    karma = [r for r in b["added"] if r[0] == "kal"]
    fine = (sent != fx_of(req)["code"] and sent.upper() == fx_of(req)["code"] and says(dj, 400, "Invalid Circle Meeting code")
            and not a["added"] and not a["removed"] and says(rs, 200, "You have successfully joined the Circle Meeting")
            and [(j["user"], j["joined"]) for j in joined] == [(caller(req), "1")]
            and karma == [["kal", "#lc-meet-join", f"{caller(req)}|1"]] and wallet_moves(b) == {caller(req): 1})
    return "W4-LC-13: the code is compared case aside" if fine else None


def r_ask_again(req, dj, rs, diffs, ctx):
    if req["name"] != "lc:w ask rejected":
        return None
    change = delta(diffs, "lc")
    if change is None:
        return None
    a, b = change
    added, removed = rows_of(b, "ucl")
    told = [r for r in b["added"] if r[0] == "nt"]
    lead = fx_of(req)["creator"][0]
    fine = (dj["status"] == 400 and not a["added"] and not a["removed"]
            and says(rs, 200, "Join request sent. Waiting for lead approval.")
            and [link_of(r[2])["accepted"] for r in removed] == ["0"] and [link_of(r[2])["accepted"] for r in added] == ["-"]
            and {link_of(r[2])["user"] for r in added + removed} == {caller(req)}
            and told == [["nt", "learning_circle", f"{lead}|LC_JOIN_REQUEST"]])
    return "W4-LC-6: a refused user may ask again" if fine else None


def r_consent(req, dj, rs, diffs, ctx):
    """`invite/` with `lead: true` and `members/add/`: an invitation the user must accept, never a lead."""
    if req["name"] not in ("lc:w invite lead", "lc:w add member"):
        return None
    change = delta(diffs, "lc")
    if change is None or not only(diffs, "<rows:", ".message.general"):
        return None
    a, b = change
    invited = [link_of(r[2]) for r in b["added"] if r[0] == "ucl"]
    if len(invited) != 1 or b["removed"] or not says(rs, 200, "Invitation sent successfully"):
        return None
    mine, who = invited[0], invited[0]["user"]
    fine = (mine["lead"], mine["invited"], mine["accepted"], mine["invited_by"]) == ("0", "1", "-", caller(req)) \
        and ["nt", "learning_circle", f"{who}|LC_INVITE"] in b["added"]
    if req["name"] == "lc:w invite lead":
        theirs = [link_of(r[2]) for r in a["added"] if r[0] == "ucl"]
        fine = fine and req["body"].get("lead") is True and len(theirs) == 1 and {**theirs[0], "lead": "0"} == mine \
            and without(a, "ucl") == without(b, "ucl")
    else:
        theirs = [link_of(r[2]) for r in a["added"] if r[0] == "ucl"]
        fine = fine and says(dj, 200, "Member added successfully") and [(t["user"], t["accepted"]) for t in theirs] == [(who, "1")]
    return "W4-LC-19: an invitation the user accepts; never a lead" if fine else None


def r_wallets(req, dj, rs, diffs, ctx):
    """The same write on both sides; only the balances differ, by what an earlier intended difference left."""
    if not req["name"].startswith("lc:w ") or not only(diffs, "<rows:"):
        return None
    change = delta(diffs, "lc")
    if change is None:
        return None
    a, b = change
    fine = (without(a, "wallet") == without(b, "wallet") and wallet_moves(a) == wallet_moves(b)
            and {r[1] for r in a["added"] + a["removed"] if r[0] == "wallet"}
            == {r[1] for r in b["added"] + b["removed"] if r[0] == "wallet"})
    return "W4-LC-16: the same change; the balances differ by Django's second join karma" if fine else None


def r_withdraw_unlogged(req, dj, rs, diffs, ctx):
    """Withdrawing an attendee report that never earned a karma log (the seed's): Django lowers the wallet anyway."""
    if not req["name"].startswith("lc:w attendee-report delete") or not only(diffs, "<rows:"):
        return None
    change = delta(diffs, "lc")
    if change is None:
        return None
    a, b = change
    moved = wallet_moves(a)
    fine = (without(a, "wallet") == b and not any(r[0] == "kal" for r in a["added"] + a["removed"])
            and set(moved) == {caller(req)} and moved[caller(req)] == -2 and not wallet_moves(b))
    return "W4-LC-10: no log to take back, no karma taken" if fine else None


def strip_link(m: dict | None, member: bool, maker: bool) -> dict | None:
    """Django's meeting as Rust shows it: no code but to the meeting's creator (W4-LC-17), no link outside the
    circle (W4-LC-18)."""
    if m is None:
        return None
    return {**m, "meet_code": m.get("meet_code") if maker else None, "meet_link": m.get("meet_link") if member else None}


def r_meeting_views(req, dj, rs, diffs, ctx):
    name = req["name"]
    if name not in ("lc:w info stranger", "lc:w info member", "lc:w info creator", "lc:w meeting-info stranger",
                    "lc:w meetings anon", "lc:w public-feed"):
        return None
    fx, got, theirs = fx_of(req), ok(rs), ok(dj)
    if got is None or theirs is None:
        return None
    maker = caller(req) == fx["creator"][0]
    member = caller(req) in {fx[p][0] for p in ("creator", "member", "member2", "member3", "member4", "member5")}
    if name.startswith("lc:w info "):
        mine, other = got.get("next_meetup"), theirs.get("next_meetup")
        name_of = sql(ctx["args"].rs_db, "SELECT full_name FROM user WHERE id = %s", fx["creator"][0])[0][0]
        want = {**strip_link(other, member, maker), "created_by": name_of}
        fine = mine == want and {**got, "next_meetup": None} == {**theirs, "next_meetup": None}
        return "W4-LC-8, 17, 18: next_meetup names its creator; code and link only to whom they belong" if fine else None
    if name == "lc:w meeting-info stranger":
        fine = not member and got == {**theirs, "meet_link": None} and theirs.get("meet_link")
        return "W4-LC-18: no meeting link outside the circle" if fine else None
    fine = caller(req) is None and got["pagination"] == theirs["pagination"] and got["data"] == [
        {**m, "meet_link": None} for m in theirs["data"]] and any(m.get("meet_link") for m in theirs["data"])
    return "W4-LC-18: no meeting link outside the circle" if fine else None


def r_own_invite(req, dj, rs, diffs, ctx):
    if req["name"] != "lc:w my invite by link":
        return None
    fx, got = fx_of(req), ok(rs)
    link = fx["ids"]["l_i4"]
    lead = fx["creator"][0]
    name = sql(ctx["args"].rs_db, "SELECT full_name FROM user WHERE id = %s", lead)[0][0]
    ig = sql(ctx["args"].rs_db, "SELECT name FROM interest_group WHERE id = %s", fx["ig"])[0][0]
    want = {"circle_title": f"{mark_of(req)} main circle", "ig": ig, "is_lead_invite": False,
            "invited_by": {"user_id": lead, "full_name": name, "profile_pic": None}}
    fine = (django_failed(dj) and caller(req) == fx["i4"][0] and req["path"].endswith(f"/{link}/") and got is not None
            and got.get("link_id") == link and got.get("circle_id") == fx["ids"]["main"] and unmasked(got) == want
            and general(rs) == ["Invitation fetched successfully"])
    return "W4-LC-1: the invitee's own pending invitation" if fine else None


def enrolled(fx: dict) -> set[str]:
    """The two people Django made members without their consent (W4-LC-19): the invitee a lead accepted for, and
    the user `members/add/` enrolled."""
    return {fx["i2"][0], fx["stranger3"][0]}


def r_without_enrolled(req, dj, rs, diffs, ctx):
    name = req["name"]
    if name not in ("lc:w roster", "lc:w user-circles", "lc:w invites sent"):
        return None
    fx = fx_of(req)
    got, theirs = ok(rs), ok(dj)
    if got is None or theirs is None:
        return None
    if name == "lc:w roster":
        kept = [m for m in theirs["members"] if m["id"] not in enrolled(fx)]
        fine = got["owner"] == theirs["owner"] and len(kept) == len(theirs["members"]) - 2 and same_multiset(
            got["members"], kept)
        return "W4-LC-19: the roster lacks the two people Django enrolled" if fine else None
    if name == "lc:w user-circles":
        main = fx["ids"]["main"]
        fixed = [{**c, "total_members": c["total_members"] - 2} if c["circle_id"] == main else c for c in theirs["data"]]
        fine = got == {**theirs, "data": fixed} and any(c["circle_id"] == main for c in theirs["data"])
        return "W4-LC-19: the circle counts two members fewer" if fine else None
    # Pending invitations: Django's, without the requester Rust would not invite (W4-LC-5), with the invitation a
    # lead could not accept for the invitee (W4-LC-19), none a lead invitation; Rust's oldest first.
    mine = {r["user_id"]: unmasked(r) for r in got}
    other = {r["user_id"]: {**unmasked(r), "is_lead_invite": False} for r in theirs}
    gone, back = fx["stranger2"][0], fx["i2"][0]
    order = [(r["invited_at"], r["link_id"]) for r in got]
    fine = (set(other) - set(mine) == {gone} and set(mine) - set(other) == {back}
            and all(mine[u] == other[u] for u in mine if u != back) and mine[back]["status"] == "pending"
            and order == sorted(order) and any(r["is_lead_invite"] for r in theirs))
    return "W4-LC-5, 19: the pending invitations Rust keeps" if fine else None


def tied_meeting(db: str, mine: dict, theirs: dict, circle: str, mark: str) -> bool:
    """Rust's next meeting is one of this run's circle's meetings at Django's meeting's time: in Rust's copy, the one
    with the largest id of the circle's meetings at that time (newest first, then id: W4-LC-8 and the module's order
    rule; an earlier write may have moved a seeded meeting there), named after its own maker, and Django's meeting's
    title is among them (it may be the same meeting). Each server made its own meetings, so ids compare only within a
    copy. A member sees no code of a meeting they did not make (W4-LC-17)."""
    if not (mine.get("meet_time") == theirs.get("meet_time") and mine.get("circle") == circle
            and mine.get("meet_code") is None and str(mine.get("title", "")).startswith(f"{mark} ")):
        return False
    tied = sql(db, "SELECT m.id, m.title, IFNULL(u.full_name, '') FROM circle_meeting_log m "
                   "LEFT JOIN user u ON u.id = m.created_by WHERE m.circle_id = %s "
                   "AND DATE_FORMAT(m.meet_time, '%Y-%m-%dT%H:%i:%SZ') = %s", circle, mine["meet_time"])
    maker = {i: name for i, _, name in tied}
    return (mine.get("id") == max(maker, default=None) and maker[mine["id"]] == mine.get("created_by")
            and theirs.get("title") in [t for _, t, _ in tied])


def r_page_after_huge(req, dj, rs, diffs, ctx):
    """Django stored the 2 000 000 000-hour meeting Rust refused (W4-LC-20); the circle's page then fails on Django."""
    if req["name"] != "lc:w info after":
        return None
    fx, got = fx_of(req), ok(rs)
    if got is None:
        return None
    db = ctx["args"].rs_db
    creator = sql(db, "SELECT id, full_name, muid FROM user WHERE id = %s", fx["creator"][0])[0]
    theirs = ok(dj)
    if theirs is not None:
        nxt = theirs.get("next_meetup")
        if not nxt or caller(req) != fx["member"][0]:
            return None
        mine = got.get("next_meetup") or {}
        if mine.get("id") != nxt.get("id"):
            fine = (tied_meeting(db, mine, nxt, fx["ids"]["main"], mark_of(req))
                    and unmasked(got) == unmasked({**theirs, "total_members": theirs["total_members"] - 2,
                                                   "next_meetup": mine}))
            return "W4-LC-8, 19: the page as Rust shows it to a member; a meeting tie ends with the id" if fine else None
        want = {**theirs, "total_members": theirs["total_members"] - 2,
                "next_meetup": {**strip_link(nxt, member=True, maker=False), "created_by": creator[1]}}
        fine = unmasked(got) == unmasked(want) and nxt.get("meet_code")
        return "W4-LC-8, 17, 18, 19: the page as Rust shows it to a member" if fine else None
    if not django_failed(dj):
        return None
    org = sql(db, "SELECT title FROM organization WHERE id = %s", fx["college"])[0][0]
    nxt = got.get("next_meetup") or {}
    fine = (got["title"] == f"{mark_of(req)} main circle" and got["org"] == org
            and got["created_by"] == {"id": creator[0], "full_name": creator[1], "profile_pic": None, "muid": creator[2]}
            and nxt.get("circle") == fx["ids"]["main"] and nxt.get("meet_code") is None and nxt.get("meet_link")
            and nxt.get("duration", 99) <= 24 and nxt.get("created_by") == creator[1])
    return "W4-LC-20: the circle's page answers" if fine else None


RULES = (("W4-LC-refusals", r_refusals), ("W4-LC-4", r_partial_edit), ("W4-LC-13", r_lower_code),
         ("W4-LC-6", r_ask_again), ("W4-LC-19", r_consent), ("W4-LC-10", r_withdraw_unlogged), ("wallets", r_wallets),
         ("W4-LC-8-17-18", r_meeting_views), ("W4-LC-1-own", r_own_invite), ("W4-LC-19-lists", r_without_enrolled),
         ("W4-LC-20-page", r_page_after_huge))
