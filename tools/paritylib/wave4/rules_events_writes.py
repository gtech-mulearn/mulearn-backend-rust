"""Wave 4a rules: the dashboard event writes and the reads of the setup's events (`ev:w ...`), from the 2026-12-25 run.

The write phase's rows are gone from the copies when a replay runs (`forget_events`), so these rules read the rows
a write changed from the diffs, the setup from the fixtures (`event_rows`) and only static facts (roles, links,
wallets, mentors) from the Rust copy.

- `A1-1` (BLUEPRINT §6) audit rows: everything else equal, Rust writes one `system_action_log` row by the caller,
  `EVENT_CREATE` (a create) or `EVENT_UPDATE` (edits, publishing, featuring), where Django writes none. A review
  decision writes Django's row (`IG_EVENT_*`, `CAMPUS_EVENT_*`, `COMPANY_EVENT_*`, none at the admin tier) and a
  cancel none, every column as Django sets it (the `ev` check compares them), so those writes are not explained
  here; `W4-EVT-4` a create also writes `EVENT_CREATED` history;
- `W4-EVT-18` a non-Admin's `is_featured` is not saved (the create, the edit and the later rows that carry the flag);
  an edit of a published event's title sends it back to review, the Admins told `ADMIN_EVENT_PENDING`;
- `W4-EVT-19` (`A1-2`: 403) the owner may not organise as an IG they do not lead or mentor; the owner's `manage/`
  list then lacks that event: the setup's events and the creates, in id order, recomputed from the fixtures;
- `W4-EVT-17` the karma-gated event shows the learner no links; `W4-EVT-6` the campus approver of the current
  stage opens a pending event, without links;
- `W4-EVT-9` an ended event takes no interest; `W4-EVT-16` an event the caller may not see is "Event not found.";
- `W4-EVT-14` invite and removal notices go to the invite's responders, the caller left out; `W1-B38` the setup's
  invites are listed by invite time, then id (Django: by the unique index's entity id);
- `W4-EVT-8` an unknown IG, a 150-character `role_label` and a 600-character `reason` are 400, nothing written;
- `W2-TSK-4` a taken hashtag is 400; `W4-EVT-21` event tasks: an approved task's karma edit sends it back to pending
  and inactive, a delete is soft, a task with karma logs is not deleted, and the analytics follow from those rows;
- `W4-EVT-3` `is_featured: "false"` unfeatures, and the toggle that follows flips each side's own state;
- `W4-EVT-7`, `W4-EVT-20`, `W4-EVT-25` the review tiers' refusals, each with its text and nothing written; the
  self-approval answer is 400 with `statusCode` 403, Django's company-tier shape, at every tier.
"""

from __future__ import annotations

import json
import re

from ..core import sql
from .common import NEW, now, slug
from .events_manage import event_rows
from . import rules_events_facts as f
from .rules_answers import canon, delta, django_failed, envelope_only, general, ok, same_multiset, says, unchanged

# The writes whose only difference is Rust's own audit row (A1-1); the create and the edits other rules check.
AUDITED = {"put draft": "EVENT_UPDATE", "patch draft": "EVENT_UPDATE", "feature on": "EVENT_UPDATE"}
OWN_EVENT = "You cannot approve your own event submission."
NEW_PATH = re.compile(NEW[0])


def short(req: dict) -> str:
    return req["name"].removeprefix("ev:w ")


def actor(req: dict) -> str:
    return req["meta"]["user"]


def setup(req: dict) -> dict[str, tuple]:
    """The setup's events by key (event_rows)."""
    return {r[0]: r for r in event_rows(req["meta"]["fx"], req["meta"]["seed"])}


def body_diffs(diffs: list[dict], allowed: tuple = ()) -> bool:
    """Every body diff is a server-made value (common.NEW) or one of `allowed` (path, Django's, Rust's)."""
    for d in diffs:
        if d["path"].startswith("<rows:") or NEW_PATH.fullmatch(d["path"]):
            continue
        if (d["path"], d["dj"], d["rs"]) not in allowed:
            return False
    return True


def drop(change: dict, *tests) -> dict:
    return {k: [r for r in change[k] if not any(t(r) for t in tests)] for k in ("added", "removed")}


def same(a: dict, b: dict) -> bool:
    return all(sorted(map(canon, a[k])) == sorted(map(canon, b[k])) for k in ("added", "removed"))


def kind(*kinds: str):
    return lambda r: r[0] in kinds


def featured_off(change: dict) -> dict:
    """The `ev` rows with `is_featured` (their second field) 0: the flag Rust did not save."""
    def off(r):
        if r[0] != "ev":
            return r
        cells = r[2].split("|")
        return [r[0], r[1], "|".join([cells[0], "0", *cells[2:]])]
    return {k: [off(r) for r in change[k]] for k in ("added", "removed")}


def audited(change_dj: dict, change_rs: dict, who: str, action: str) -> bool:
    """Rust's one new audit row is `action` by `who` (its first two cells); Django wrote none."""
    mine = ["|".join(r[2].split("|")[:2]) for r in change_rs["added"] if r[0] == "sal"]
    return mine == [f"{action}|{who}"] and not any(
        r[0] == "sal" for r in change_dj["added"] + change_rs["removed"] + change_dj["removed"])


def rows_explained(diffs: list[dict], req: dict, action: str, rs_more=(), dj_fix=lambda c: c) -> bool:
    """Rust's `ev` rows are Django's (after `dj_fix`) plus its audit row and the rows `rs_more` names."""
    got = delta(diffs, "ev")
    if got is None:
        return False
    dj, rs = got
    return audited(dj, rs, actor(req), action) and same(drop(rs, kind("sal"), *rs_more), dj_fix(drop(dj, kind("sal"))))


def r_audit(req, dj, rs, diffs, ctx):
    action = AUDITED.get(short(req)) if req["name"].startswith("ev:w ") else None
    if action is None or not body_diffs(diffs):
        return None
    return f"A1-1: one {action} audit row by the caller" if rows_explained(diffs, req, action) else None


def r_create(req, dj, rs, diffs, ctx):
    name, db = short(req), ctx["args"].rs_db
    if req["name"] not in ("ev:w create", "ev:w create featured") or ok(rs) is None:
        return None
    created = lambda r: r[0] == "el" and json.loads(r[2]) == {"action": "EVENT_CREATED"}  # noqa: E731
    if name == "create":
        fine = body_diffs(diffs) and rows_explained(diffs, req, "EVENT_CREATE", (created,))
        return "W4-EVT-4: EVENT_CREATED history; A1-1 audit row" if fine else None
    fine = (body_diffs(diffs, ((".response.is_featured", True, False),)) and not f.is_admin(db, actor(req))
            and rows_explained(diffs, req, "EVENT_CREATE", (created,), featured_off))
    return "W4-EVT-18: the flag is not saved; W4-EVT-4 history; A1-1 audit row" if fine else None


def r_organiser(req, dj, rs, diffs, ctx):
    if req["name"] != "ev:w create as ig" or ok(dj) is None:
        return None
    db, who, ig = ctx["args"].rs_db, actor(req), req["body"]["organiser_ig"]
    leads = sql(db, f"""SELECT 1 FROM user_role_link l JOIN role r ON r.id = l.role_id JOIN interest_group ig
                        ON ig.id = %s AND r.title = CONCAT(ig.code, ' IGLead') WHERE l.user_id = %s AND {f.HELD}""", ig, who)
    mentors = sql(db, """SELECT 1 FROM user_ig_link WHERE user_id = %s AND ig_id = %s AND assignment_type = 'MENTOR'
                         AND is_active = 1""", who, ig)
    fine = (says(rs, 403, "You are not authorized to create events for this Interest Group.") and envelope_only(diffs)
            and unchanged(diffs, "ev") and not leads and not mentors and not f.is_admin(db, who))
    return "W4-EVT-19 (A1-2): refused with 403, nothing written" if fine else None


def r_manage_owner(req, dj, rs, diffs, ctx):
    if req["name"] != "ev:w manage owner" or ok(dj) is None or ok(rs) is None:
        return None
    ids, s, who = req["meta"]["fx"]["ids"], slug(req["meta"]["seed"]), actor(req)
    own = {ids[k] for k, *_, creator, _ in setup(req).values() if creator == who}
    made = {"rs": (f"{s}created-event", f"{s}featured-event")}
    made["dj"] = (*made["rs"], f"{s}ig-claim-event")
    rows = {}
    for side, res in (("dj", dj), ("rs", rs)):
        page = ok(res)["data"]
        new = {r["id"] for r in page if r["slug"] in made[side]}
        if [r["id"] for r in page] != sorted(own | new)[:len(page)] or ok(res)["pagination"]["count"] != len(own) + len(made[side]):
            return None
        if any(r["id"] not in own | new for r in page):
            return None
        rows[side] = {r["slug"]: {k: v for k, v in r.items() if k != "id"} for r in page}
    for key in rows["dj"].keys() & rows["rs"].keys():
        theirs = {**rows["dj"][key], "is_featured": False} if key == f"{s}featured-event" else rows["dj"][key]
        if canon(theirs) != canon(rows["rs"][key]):
            return None
    return "W4-EVT-19: no IG-claim event; the setup's events and the creates by id"


def r_featured_edits(req, dj, rs, diffs, ctx):
    name, db = short(req), ctx["args"].rs_db
    if req["name"] not in ("ev:w patch featured", "ev:w publish draft", "ev:w patch published title"):
        return None
    if f.is_admin(db, actor(req)) or ok(rs) is None:
        return None
    if name == "patch featured":
        fine = body_diffs(diffs, ((".response.is_featured", True, False),)) and unchanged(diffs, "ev")
        return "W4-EVT-18: the flag is not saved" if fine else None
    if name == "publish draft":
        fine = body_diffs(diffs) and rows_explained(diffs, req, "EVENT_UPDATE", dj_fix=featured_off)
        return "W4-EVT-18: the earlier flag was not saved; A1-1 audit row" if fine else None
    admins = {r[0] for r in sql(db, """SELECT l.user_id FROM user_role_link l JOIN role r ON r.id = l.role_id
                                       WHERE r.title = 'Admins' AND l.verified = 1""")}
    pending = lambda r: r[0] == "nt" and r[2].endswith("|ADMIN_EVENT_PENDING") and r[2].split("|")[0] in admins  # noqa: E731

    def review(change):
        out = {k: [list(r) for r in change[k]] for k in ("added", "removed")}
        for r in out["added"]:
            if r[0] == "ev" and r[2].startswith("published|"):
                r[2] = "pending_approval|" + r[2].split("|", 1)[1]
        return out
    got = delta(diffs, "ev")
    fine = (body_diffs(diffs, ((".response.status", "published", "pending_approval"),)) and got is not None
            and any(pending(r) for r in got[1]["added"]) and rows_explained(diffs, req, "EVENT_UPDATE", (pending,), review))
    return "W4-EVT-18: a published event's edit goes back to review; A1-1 audit row" if fine else None


def r_detail_reads(req, dj, rs, diffs, ctx):
    if req["name"] not in ("ev:w detail karma learner", "ev:w detail campus_ok cl"):
        return None
    db, ev = ctx["args"].rs_db, setup(req)
    if req["name"] == "ev:w detail karma learner":
        gate = int(ev["karma"][8]["min_karma"])
        links = ((".response.venue.venue_online_link", "https://meet.google.com/abc-defg-hij", None),
                 (".response.registration_url", ev["karma"][8]["registration_url"], None))
        fine = (ok(rs) is not None and body_diffs(diffs, links) and f.karma(db, actor(req)) < gate
                and ok(rs)["venue"]["venue_online_link"] is None and ok(rs)["registration_url"] is None)
        return "W4-EVT-17: the karma gate hides the links" if fine else None
    if req["name"] != "ev:w detail campus_ok cl" or not says(dj, 400, "Event not found.") or ok(rs) is None:
        return None
    cl, college = req["meta"]["fx"]["cl"][0], req["meta"]["fx"]["cl"][2]
    titles = sql(db, """SELECT 1 FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id = %s
                        AND l.verified = 1 AND r.title IN ('Campus Lead', 'Zonal Campus Lead', 'District Campus Lead',
                        'Enabler', 'Lead Enabler', 'Admins')""", cl)
    member = sql(db, """SELECT 1 FROM user_organization_link WHERE user_id = %s AND org_id = %s AND verified = 1
                        AND (is_alumni = 0 OR is_alumni IS NULL)""", cl, college)
    b = ok(rs)
    fine = (b["id"] == req["meta"]["fx"]["ids"]["campus_ok"] and b["status"] == "pending_campus_approval"
            and b["scope_org"]["id"] == college and titles and member and b["registration_url"] is None
            and b["venue"]["venue_online_link"] is None and general(rs) == ["Event detail retrieved."])
    return "W4-EVT-6: the campus approver opens the pending event, without links" if fine else None


def r_interest(req, dj, rs, diffs, ctx):
    if req["name"] not in ("ev:w interest ended learner", "ev:w interest hidden learner") or ok(dj) is None:
        return None
    db, fx = ctx["args"].rs_db, req["meta"]["fx"]
    if not envelope_only(diffs) or not unchanged(diffs, "ev"):
        return None
    if req["name"].endswith("ended learner"):
        ended = setup(req)["ended"][8]["end_datetime"] < now().strftime("%Y-%m-%d %H:%M:%S")
        fine = ended and says(rs, 400, "Cannot express interest in an unpublished event.")
        return "W4-EVT-9: an ended event takes no interest" if fine else None
    key = setup(req)["hidden"]
    linked = sql(db, "SELECT 1 FROM user_organization_link WHERE user_id = %s AND org_id = %s AND verified = 1",
                 actor(req), key[4])
    fine = (key[3] == "campus" and not linked and key[7] != actor(req) and not f.is_admin(db, actor(req))
            and says(rs, 400, "Event not found."))
    return "W4-EVT-16: an event the caller may not see" if fine else None


def r_collab_notices(req, dj, rs, diffs, ctx):
    kinds = {"ev:w collab campus": "EVENT_COLLAB_INVITED", "ev:w collab remove": "EVENT_COLLAB_REMOVED"}
    if req["name"] not in kinds:
        return None
    got = delta(diffs, "ev")
    if got is None or not body_diffs(diffs):
        return None
    dj_c, rs_c = got
    invite = [r[2].split("|") for r in rs_c["added"] + rs_c["removed"] if r[0] == "ec"]
    if len(invite) != 1:
        return None
    people = f.responders(ctx["args"].rs_db, invite[0][0], invite[0][1], None) - {actor(req)}
    told = sorted(r[2] for r in rs_c["added"] if r[0] == "nt")
    fine = told == sorted(f"{u}|{kinds[req['name']]}" for u in people) and same(drop(rs_c, kind("nt")),
                                                                               drop(dj_c, kind("nt")))
    return f"W4-EVT-14: {len(people)} responder(s) told, by the responder rule" if fine else None


def r_setup_collaborators(req, dj, rs, diffs, ctx):
    if req["name"] != "ev:w collaborators" or ok(dj) is None or ok(rs) is None:
        return None
    ids, got = req["meta"]["fx"]["ids"], ok(rs)
    invites = {ids[k] for k in ("inv_ig", "inv_campus", "inv_company")}
    order = [c["id"] for c in sorted(got, key=lambda c: (c["created_at"], c["id"]))]
    fine = {c["id"] for c in got} == invites and [c["id"] for c in got] == order and same_multiset(ok(dj), got)
    return "W1-B38: the setup's invites, listed by invite time, then id" if fine else None


def r_collab_refusals(req, dj, rs, diffs, ctx):
    name = short(req)
    fields = {"collab long label": ("role_label", 100), "collab reject long": ("reason", 500)}
    if not req["name"].startswith("ev:w ") or not unchanged(diffs, "ev"):
        return None
    if name == "collab unknown entity":
        gone = not sql(ctx["args"].rs_db, "SELECT 1 FROM interest_group WHERE id = %s", req["body"]["entity_id"])
        fine = gone and ok(dj) is not None and says(rs, 400, "Interest Group not found.") and envelope_only(diffs)
        return "W4-EVT-8: an unknown IG, nothing written" if fine else None
    if name not in fields:
        return None
    key, limit = fields[name]
    message = rs["json"].get("message") or {}
    fine = (django_failed(dj) and rs["status"] == 400 and message.get("general") == [] and envelope_only(diffs)
            and message.get(key) == [f"Ensure this field has no more than {limit} characters."])
    return f"W4-EVT-8: `{key}` over {limit} characters is 400" if fine else None


def r_tasks(req, dj, rs, diffs, ctx):
    name, s = short(req), slug(req["meta"]["seed"])
    if not req["name"].startswith("ev:w task") and req["name"] != "ev:w analytics":
        return None
    got = delta(diffs, "ev")
    if name == "task create dup hashtag":
        fine = (django_failed(dj) and rs["status"] == 400 and unchanged(diffs, "ev") and envelope_only(diffs)
                and req["body"]["hashtag"] == f"#{s}new-task"
                and (rs["json"].get("message") or {}).get("hashtag") == ["A task with this hashtag already exists."])
        return "W2-TSK-4: a taken hashtag is 400" if fine else None
    if name == "task patch karma" and got:
        back = [r[:2] + ["|".join([*r[2].split("|")[:2], "pending", "0", *r[2].split("|")[4:]])] for r in got[0]["added"]]
        fine = (body_diffs(diffs, ((".response.approval_status", "approved", "pending"), (".response.active", True, False)))
                and got[1]["removed"] == got[0]["removed"] and got[1]["added"] == back)
        return "W4-EVT-21: the karma edit sends the approved task back to pending" if fine else None
    if name == "task delete" and got:
        soft = [r[:2] + ["|".join([*r[2].split("|")[:3], "0", "1", r[2].split("|")[5]])] for r in got[0]["removed"]]
        fine = (got[0]["added"] == [] and got[1]["removed"] == got[0]["removed"] and got[1]["added"] == soft
                and body_diffs(diffs))
        return "W4-EVT-21: the delete is soft" if fine else None
    if name == "task delete logged" and got:
        logs = [r[2].split("|")[5] for r in got[0]["removed"] if r[0] == "tl"]
        fine = (ok(dj) is not None and unchanged(diffs, "ev") and envelope_only(diffs) and logs != ["0"]
                and says(rs, 400, f"This task is in use (karma logs: {logs[0] if logs else '?'}) and cannot be deleted."))
        return "W4-EVT-21: a task with karma logs is not deleted" if fine else None
    if name == "analytics" and ok(dj) is not None and ok(rs) is not None:
        return analytics(ok(dj), ok(rs), s)
    return None


def analytics(dj: dict, rs: dict, s: str) -> str | None:
    """Rust keeps the logged task (Django deleted it) and has the edited task pending; the summary follows."""
    by = {side: {t["hashtag"]: {k: v for k, v in t.items() if k != "task_id"} for t in b["task_breakdown"]}
          for side, b in (("dj", dj), ("rs", rs))}
    logged, edit = f"#{s}t-logged", f"#{s}t-edit"
    want = {**by["dj"], edit: {**by["dj"][edit], "approval_status": "pending"}} if edit in by["dj"] else None
    if want is None or logged in by["dj"] or logged not in by["rs"] or {k: v for k, v in by["rs"].items()
                                                                          if k != logged} != want:
        return None
    for b in (dj, rs):
        rows, sm = b["task_breakdown"], b["summary"]
        if (sm["total_tasks"], sm["pending_tasks"], sm["approved_tasks"], sm["total_task_completions"],
                sm["total_karma_awarded"]) != (len(rows), sum(t["approval_status"] == "pending" for t in rows),
                                               sum(t["approval_status"] == "approved" for t in rows),
                                               sum(t["completions"] for t in rows),
                                               sum(t["total_karma_awarded"] for t in rows)):
            return None
    return "W4-EVT-21: the logged task stays, the edited one is pending" if by["rs"][logged]["completions"] else None


def r_feature(req, dj, rs, diffs, ctx):
    texts = {True: "Event has been featured.", False: "Event has been unfeatured."}
    if req["name"] not in ("ev:w feature string false", "ev:w feature toggle") or ok(rs) is None or ok(dj) is None:
        return None
    got = delta(diffs, "ev")
    if got is None or not audited({"added": [], "removed": []}, got[1], actor(req), "EVENT_UPDATE"):
        return None
    flips = {}
    for side, change, res in (("dj", got[0], dj), ("rs", got[1], rs)):
        logs = [json.loads(r[2]) for r in change["added"] if r[0] == "el"]
        state = ok(res)["is_featured"]
        cells = {k: [r[2].split("|") for r in change[k] if r[0] == "ev"] for k in ("added", "removed")}
        if general(res) != [texts[state]] or len(logs) != 1 or logs[0]["changes"]["Featured"]["to"] != state:
            return None
        if cells["added"] and (cells["added"][0][1] != str(int(state)) or cells["removed"][0][1] == str(int(state))):
            return None
        flips[side] = (state, bool(cells["added"]))
    if req["name"].endswith("string false"):
        fine = flips["rs"] == (False, True) and req["body"]["is_featured"] == "false"
        return "W4-EVT-3: the string \"false\" unfeatures" if fine else None
    fine = flips["rs"] == (True, True) and flips["dj"] == (False, True)
    return "W4-EVT-3: the toggle flips each side's own state" if fine else None


def r_tier_refusals(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("ev:w ") or ok(dj) is None or not unchanged(diffs, "ev"):
        return None
    db, ev, name = ctx["args"].rs_db, setup(req), short(req)
    if name == "campus approve self":
        fine = (rs["status"] == 400 and rs["json"].get("statusCode") == 403 and general(rs) == [OWN_EVENT]
                and ev["campus_self"][7] == actor(req))
        return "W4-EVT-20: refused, nothing written" if fine else None
    if not envelope_only(diffs):
        return None
    if name == "mentor approve deactivated":
        off = sql(db, "SELECT is_active FROM user_mentor WHERE user_id = %s", actor(req))
        fine = off and all(r[0] == "0" for r in off) and says(rs, 400, "Active mentor profile not found.")
        return "W4-EVT-25: refused, nothing written" if fine else None
    if name == "mentor reject campus":
        fine = ev["mentor_campus"][2] == "campus" and says(rs, 400, "Event type not supported for mentor approval.")
        return "W4-EVT-7: the mentor tier refuses a campus event" if fine else None
    if name == "campus approve unverified":
        far = ev["campus_loose"][4]
        linked = sql(db, "SELECT 1 FROM user_organization_link WHERE user_id = %s AND org_id = %s AND verified = 1",
                     actor(req), far)
        fine = not linked and says(rs, 400, "You are not authorized to approve events for this campus.")
        return "W4-EVT-20: refused, nothing written" if fine else None
    return None


RULES = (("A1-1", r_audit), ("W4-EVT-4-18", r_create), ("W4-EVT-19", r_organiser), ("W4-EVT-19-manage", r_manage_owner),
         ("W4-EVT-18", r_featured_edits), ("W4-EVT-6-17", r_detail_reads), ("W4-EVT-9-16", r_interest),
         ("W4-EVT-14", r_collab_notices), ("W1-B38-setup", r_setup_collaborators), ("W4-EVT-8", r_collab_refusals),
         ("W2-TSK-4/W4-EVT-21", r_tasks), ("W4-EVT-3", r_feature), ("W4-EVT-7-20-25", r_tier_refusals))
