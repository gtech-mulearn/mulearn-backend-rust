"""Wave 4b `cx:` write requests (companies part 2, discovery E §3.6-§3.12) on the rows `companies_more.setup_cx` adds.
Every request checks the `cx` rows (shortlist, feedback, collaborations, templates, tasks, the companies' publish
flag, the two IGs' sponsor columns and the notifications naming the seed's entities). Numbered differences are sent
as they are (W4-COM-7, -11, -13..-17, -19, -23..-25). Lists and edits that show rows the run made are compared
under `NEW` (each server's own ids and write times). The last request removes what the seed made.
"""

from __future__ import annotations

from .b_common import NEW, adder, chain, fixed, mark, slug
from .companies_more import CX, forget_cx


def cx_write_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "cx:", CX, fx, seed, check=("cx",))
    for part in (shortlist, feedback, sponsorship, collaborations, templates, company_tasks):
        part(add, fx, seed)
    reqs[-1]["after"] = chain(reqs[-1].get("after"), lambda args: forget_cx(args, fx, seed))
    return reqs


def shortlist(add, fx: dict, seed: int) -> None:
    s, m = "mulearners/shortlist/", mark(seed)
    a, b, c, d = fx["public"]
    add("w shortlist learner", "POST", s, "learner", {"user_id": a, "note": "strong"})
    add("w shortlist pending co-admin", "POST", s, "pend", {"user_id": a})
    add("w shortlist add", "POST", s, "owner", {"user_id": a, "note": f"{m} strong Rust"})
    add("w shortlist again", "POST", s, "owner", {"user_id": a, "note": "again"})
    add("w shortlist private", "POST", s, "owner", {"user_id": fx["private"]})
    add("w shortlist unknown", "POST", s, "owner", {"user_id": fixed(seed, "cx", "nobody")})
    add("w shortlist missing", "POST", s, "owner", {"note": "who"})
    add("w shortlist co-admin", "POST", s, "coadmin", {"user_id": b})
    add("w shortlist mentor", "POST", s, "mentor", {"user_id": c, "note": f"{m} from a mentor"})  # W4-COM-24
    add("w shortlist idle mentor", "POST", s, "idle", {"user_id": d})  # W4-COM-24: an inactive mentor
    add("w shortlist list", "GET", s, "coadmin")
    add("w shortlist list mentor", "GET", s, "mentor")
    add("w shortlist remove", "DELETE", f"{s}{a}/", "owner")
    add("w shortlist remove again", "DELETE", f"{s}{a}/", "owner")
    add("w shortlist remove learner", "DELETE", f"{s}{b}/", "learner")
    add("w shortlist remove mentor", "DELETE", f"{s}{b}/", "mentor")  # W4-COM-24
    add("w directory co-admin", "GET", "mulearners/?perPage=5&sortBy=-karma", "coadmin")


def feedback(add, fx: dict, seed: int) -> None:
    f, m, ids = "feedback/", mark(seed), fx["ids"]
    s1, s2, job = ids["session-1"], ids["session-2"], ids["job"]
    fb = lambda kind, entity, rating=5, **kw: {"interaction_type": kind, "entity_id": entity, "rating": rating, **kw}  # noqa: E731
    add("w feedback anon", "POST", f, None, fb("SESSION", s1))
    add("w feedback bad type", "POST", f, "fan", fb("CALL", s1))
    add("w feedback no entity", "POST", f, "fan", {"interaction_type": "SESSION", "rating": 5})
    add("w feedback bad rating", "POST", f, "fan", fb("SESSION", s1, "five"))
    add("w feedback rating 9", "POST", f, "fan", fb("SESSION", s1, 9))
    add("w feedback session", "POST", f, "fan", fb("SESSION", s1, comment=f"{m} good session"))
    add("w feedback session again", "POST", f, "fan", fb("SESSION", s1, 4))
    add("w feedback session not mentee", "POST", f, "learner", fb("SESSION", s2, 4))
    add("w feedback long comment", "POST", f, "fan", fb("SESSION", s2, 4, comment="x" * 1001))  # W4-COM-19
    add("w feedback job", "POST", f, "fan", fb("JOB", job, 4, comment=f"{m} fair process"))
    add("w feedback job not applicant", "POST", f, "learner", fb("JOB", job, 2))
    add("w feedback job unknown", "POST", f, "fan", fb("JOB", fixed(seed, "cx", "no-job")))
    add("w feedback task not done", "POST", f, "fan", fb("TASK", ids["task-patch"], 3))
    add("w feedback task unknown", "POST", f, "fan", fb("TASK", fixed(seed, "cx", "no-task"), 3))
    add("w feedback event unknown", "POST", f, "fan", fb("EVENT", fixed(seed, "cx", "no-event"), 3))
    add("w feedback list", "GET", "feedback/list/", "owner", mask=NEW)
    add("w feedback list filter", "GET", "feedback/list/?interaction_type=SESSION&sortBy=-created_at", "mentor",
        mask=NEW)
    add("w impact", "GET", "impact-report/", "coadmin")
    p = "impact-report/publish/"
    for who in ("learner", "mentor", "pend"):
        add(f"w publish {who}", "PATCH", p, who, {"publish": True})
    add("w publish", "PATCH", p, "owner", {"publish": True})
    add("w publish string false", "PATCH", p, "owner", {"publish": "false"})  # W4-COM-11
    add("w unpublish", "PATCH", p, "coadmin", {"publish": False})
    add("w publish default", "PATCH", p, "coadmin", {})


def sponsorship(add, fx: dict, seed: int) -> None:
    g, ig = "ig-sponsorship/", fx["ig"]
    r = f"{g}{ig}/review/"
    add("w sponsor learner", "POST", f"{g}{ig}/", "learner")
    add("w sponsor mentor", "POST", f"{g}{ig}/", "mentor")
    add("w sponsor unknown", "POST", f"{g}{fixed(seed, 'cx', 'no-ig')}/", "owner")
    add("w sponsor taken", "POST", f"{g}{fx['taken_ig']}/", "owner")
    add("w sponsor", "POST", f"{g}{ig}/", "owner")
    add("w sponsor rival pending", "POST", f"{g}{ig}/", "owner2")
    add("w sponsor pending list", "GET", f"{g}pending/", "admin")
    add("w review learner", "PATCH", r, "learner", {"approve": True})
    add("w review owner", "PATCH", r, "owner", {"approve": True})
    add("w review reject", "PATCH", r, "admin", {"approve": False})
    add("w sponsor again", "POST", f"{g}{ig}/", "coadmin")
    add("w review approve", "PATCH", r, "admin", {"approve": True})
    add("w sponsor rival approved", "POST", f"{g}{ig}/", "owner2")
    add("w metrics", "GET", f"{g}{ig}/metrics/", "coadmin")
    add("w metrics other", "GET", f"{g}{ig}/metrics/", "owner2")
    add("w metrics mentor", "GET", f"{g}{ig}/metrics/", "mentor")
    add("w sponsor own approved", "POST", f"{g}{ig}/", "owner")  # W4-COM-17
    add("w review string false", "PATCH", r, "admin", {"approve": "false"})  # W4-COM-11
    add("w review none pending", "PATCH", r, "admin", {"approve": True})


def collaborations(add, fx: dict, seed: int) -> None:
    c, ids, m = "collaborations/", fx["ids"], mark(seed)
    campus = {"target_type": "CAMPUS", "target_org_id": fx["campus"]}
    post = lambda kind, key, **kw: {"collab_type": kind, "title": f"{m} cx {key}", "description": "A parity proposal.", **kw}  # noqa: E731
    for who in ("learner", "mentor", "pend"):
        add(f"w collab {who}", "POST", c, who, post("EVENT_COHOST", f"{who} post"))
    add("w collab campus", "POST", c, "owner2", post("EVENT_COHOST", "beta campus", **campus), mask=NEW)  # W4-COM-16
    add("w collab open", "POST", c, "owner2", post("MENTORSHIP_EXCHANGE", "beta open"), mask=NEW)
    add("w collab ig", "POST", c, "owner2", post("IG_SPONSORSHIP", "beta ig", target_type="IG",
                                                 target_org_id=fx["lead_ig"]), mask=NEW)
    add("w collab open 2", "POST", c, "owner2", post("CAMPUS_PARTNERSHIP", "beta open 2"), mask=NEW)
    add("w collab open 3", "POST", c, "owner2", post("EVENT_COHOST", "beta open 3"), mask=NEW)
    add("w collab cap", "POST", c, "owner2", post("EVENT_COHOST", "beta over cap"))
    add("w collab no title", "POST", c, "owner3", {"collab_type": "EVENT_COHOST"})
    add("w collab bad type", "POST", c, "owner3", post("PARTY", "gamma bad type"))
    add("w collab bad target type", "POST", c, "owner3", post("EVENT_COHOST", "gamma bad target", target_type="PLANET",
                                                              target_org_id=fx["campus"]))
    add("w collab unknown target", "POST", c, "owner3", post("EVENT_COHOST", "gamma unknown target", target_type="CAMPUS",
                                                             target_org_id=fixed(seed, "cx", "no-org")), mask=NEW)  # W4-COM-16
    add("w collab unknown event", "POST", c, "owner3", post("EVENT_COHOST", "gamma unknown event",
                                                            event_id=fixed(seed, "cx", "no-event")))
    add("w collab long title", "POST", c, "owner3", post("EVENT_COHOST", "t" * 200))  # W4-COM-19
    add("w collab list", "GET", c, "owner2", mask=NEW)
    add("w collab list co-admin", "GET", f"{c}?search={m}&sortBy=-created_at", "coadmin", mask=NEW)
    add("w discover", "GET", f"{c}discover/?search={m} cx", "learner", mask=NEW)
    add("w discover filter", "GET", f"{c}discover/?collab_type=MENTORSHIP_EXCHANGE", "fan", mask=NEW)
    for who in ("lead", "rival", "iglead"):  # rival: W4-COM-16
        add(f"w incoming {who}", "GET", f"{c}incoming/", who, mask=NEW)
    r = lambda key: f"{c}{ids[key]}/respond/"  # noqa: E731
    add("w respond outsider", "POST", r("cd"), "outsider", {"accept": True})
    add("w respond learner", "POST", r("cp"), "learner", {"accept": True})
    add("w respond rival", "POST", r("cr"), "rival", {"accept": True}, mask=NEW)  # W4-COM-16
    add("w respond accept", "POST", r("cp"), "lead", {"accept": True}, mask=NEW)
    add("w respond again", "POST", r("cp"), "lead", {"accept": True})
    add("w respond decline", "POST", r("cd"), "lead", {"accept": False, "rejection_reason": f"{m} busy that term"},
        mask=NEW)
    add("w respond claim", "POST", r("co"), "lead", {"accept": True, **campus}, mask=NEW)
    add("w respond open no target", "POST", r("co2"), "lead", {"accept": True})
    add("w respond decline open", "POST", r("co2"), "lead", {"accept": False, **campus})
    add("w respond ig campus lead", "POST", r("ci"), "lead", {"accept": True})
    add("w respond ig", "POST", r("ci"), "iglead", {"accept": True}, mask=NEW)
    add("w respond unknown", "POST", f"{c}{fixed(seed, 'cx', 'no-collab')}/respond/", "lead", {"accept": True})
    add("w respond string false", "POST", r("co2"), "lead", {"accept": "false", **campus}, mask=NEW)  # W4-COM-11
    w = lambda key: f"{c}{ids[key]}/"  # noqa: E731
    add("w withdraw other company", "DELETE", w("cw"), "owner2")
    add("w withdraw mentor", "DELETE", w("cw"), "mentor")
    add("w withdraw", "DELETE", w("cw"), "coadmin")
    add("w withdraw again", "DELETE", w("cw"), "coadmin")
    add("w withdraw accepted", "DELETE", w("cp"), "owner")
    add("w withdraw unknown", "DELETE", f"{c}{fixed(seed, 'cx', 'no-collab')}/", "owner")
    add("w collab list after", "GET", c, "owner")  # setup rows only: nothing to mask


def templates(add, fx: dict, seed: int) -> None:
    e, m, ids = "events/templates/", mark(seed), fx["ids"]
    body = {"title": f"{m} cx workshop template", "description": "Two hours of hands-on work.",
            "event_type": "workshop", "default_duration_minutes": 120}
    for who in ("learner", "mentor"):
        add(f"w event template {who}", "POST", e, who, body)
    add("w event template no title", "POST", e, "owner", {"description": "untitled"})
    add("w event template", "POST", e, "owner", body, mask=NEW)
    add("w event template co-admin", "POST", e, "coadmin", {"title": f"{m} cx minimal template"}, mask=NEW)
    add("w event template bad minutes", "POST", e, "owner", {**body, "title": f"{m} cx bad minutes",
                                                              "default_duration_minutes": "long"})  # W4-COM-19
    add("w event template long title", "POST", e, "owner", {**body, "title": f"{m} cx " + "e" * 200})  # W4-COM-19
    add("w event templates", "GET", e, "mentor", mask=NEW)
    et = f"{e}{ids['event-template']}/"
    for name, who in (("learner", "learner"), ("other company", "owner2"), ("", "owner"), ("again", "owner")):
        add(f"w event template delete {name}".rstrip(), "DELETE", et, who)
    t = "tasks/templates/"
    tb = {"title": f"{m} cx bug bash", "hashtag_prefix": f"#{slug(seed)}cx-bug", "description": "Find and report a bug.",
          "karma": 40, "type_id": fx["general"]}
    for who in ("learner", "mentor"):
        add(f"w task template {who}", "POST", t, who, tb)
    add("w task template no title", "POST", t, "owner", {"karma": 10})
    add("w task template", "POST", t, "owner", tb, mask=NEW)
    add("w task template bad type", "POST", t, "coadmin", {**tb, "title": f"{m} cx bad type",
                                                          "type_id": fixed(seed, "cx", "no-type")})  # W4-COM-19
    add("w task template bad karma", "POST", t, "coadmin", {**tb, "title": f"{m} cx bad karma", "karma": "lots"})
    add("w task templates", "GET", t, "mentor", mask=NEW)
    tt = f"{t}{ids['task-template']}/"
    for name, who in (("other company", "owner2"), ("", "coadmin"), ("again", "coadmin")):
        add(f"w task template delete {name}".rstrip(), "DELETE", tt, who)


def company_tasks(add, fx: dict, seed: int) -> None:
    k, m, ids, tag = "tasks/", mark(seed), fx["ids"], f"#{slug(seed)}cx-"
    new = lambda key, **kw: {"hashtag": f"{tag}{key}", "title": f"{m} cx task {key}"[:75], "karma": 15,  # noqa: E731
                             "description": "Ship a parity fix.", "type": fx["general"], **kw}
    d = lambda key: f"{k}{ids['task-' + key]}/"  # noqa: E731
    add("w task learner", "POST", k, "learner", new("learner"))
    add("w task delete mentor", "DELETE", d("del"), "mentor")  # W4-COM-24 (O in Django too)
    add("w task delete", "DELETE", d("del"), "owner", mask=NEW)
    add("w task delete again", "DELETE", d("del"), "owner")
    add("w task detail deleted", "GET", d("del"), "owner")
    add("w task deleted hashtag", "POST", k, "owner", new("del"))  # hashtags are never reused
    add("w task duplicate", "POST", k, "owner", new("put"))
    add("w task no type", "POST", k, "owner", {"hashtag": f"{tag}notype", "title": f"{m} cx no type", "karma": 5})
    add("w task long hashtag", "POST", k, "owner", new("x" * 80))
    # alpha has no pending task yet: the next five are the five Django allows (W4-COM-23, -24 change some)
    add("w task usage count", "POST", k, "owner", new("usage", usage_count=99))  # W4-COM-23
    add("w task negative karma", "POST", k, "owner", new("negative", karma=-5))  # W4-COM-23
    add("w task", "POST", k, "coadmin", new("made"))
    add("w task mentor", "POST", k, "mentor", new("mentor"))  # W4-COM-24
    add("w task idle mentor", "POST", k, "idle", new("idle"))  # W4-COM-24
    add("w task cap", "POST", k, "owner2", new("cap"))  # beta holds 5 pending tasks
    add("w tasks", "GET", k, "owner")
    add("w tasks pending", "GET", f"{k}?approval_status=pending&sortBy=hashtag", "mentor")
    add("w tasks search", "GET", f"{k}?search={m}&perPage=2&pageIndex=2", "coadmin")
    add("w task detail", "GET", d("put"), "owner")
    add("w task detail mentor", "GET", d("patch"), "mentor")
    add("w task detail other company", "GET", d("put"), "owner2")
    add("w task put mentor", "PUT", d("put"), "mentor", {"title": f"{m} cx task put by mentor"})
    add("w task put duplicate", "PUT", d("put"), "owner", {"hashtag": f"{tag}patch"})
    add("w task put", "PUT", d("put"), "owner", {"title": f"{m} cx task put edited", "karma": 25,
                                                 "description": "Edited."})
    add("w task put unknown", "PUT", f"{k}{fixed(seed, 'cx', 'no-task')}/", "owner", {"title": "nothing"})
    add("w task patch zero karma", "PATCH", d("patch"), "coadmin", {"karma": 0})
    add("w task patch bad hashtag", "PATCH", d("patch"), "coadmin", {"hashtag": "no-hash"})
    add("w task patch bad type", "PATCH", d("patch"), "coadmin", {"type_id": fixed(seed, "cx", "no-type")})
    add("w task patch idle", "PATCH", d("patch"), "idle", {"title": f"{m} cx idle edit"})
    add("w task patch", "PATCH", d("patch"), "coadmin", {"title": f"{m} cx task patched", "karma": 30,
                                                         "type_id": fx["event_type"], "description": "Patched."},
        mask=NEW)
    add("w task patch hashtag", "PATCH", d("patch"), "owner", {"hashtag": f"{tag}patched"}, mask=NEW)
    add("w tasks after", "GET", k, "owner")
