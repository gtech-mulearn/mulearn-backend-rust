"""Wave 4b, mentors part 1 (`mn:`), the write phase: applications, review, grants, assignment, deactivation, profile
and persona on rows `setup_mn` makes, identically in both copies with fixed ids (`fixed(seed, "mn", ...)`).

Write users are 19 learners (`people(db, "mn", seed, 20)[1:]`; index 0 is the read phase's learner). `setup_mn`
gives them: `boss` an Admins link; `lead` a verified and `lead_off` an unverified `<IG> IGLead` link (W4-MEN-3);
`owner` two verified companies (`co1`, `co2`) and the seed a College (`col`); organisation codes are
`W4B<seed>MN...`. Applications (`b_common.mentor`): PENDING IG (`p_ig`, `p_ig2`) and company (`p_co`, for `co1`)
ones, a REJECTED IG one (`r_rej`, the user without a socials row when the seed has one, W4-MEN-22), an APPROVED IG
mentor (`m_ig`), a deactivated one (`m_off`, also the IG-tier change-company), a campus mentor (`d_on`, for
`col`), and `m_co` with three: APPROVED IG, APPROVED company (`co1`, newer) and PENDING campus with an active grant
(persona into a scope Rust does not count, W4-MEN-9). The Admin assigns `as1`-`as4` (MENTOR, IG, CAMPUS and
COMPANY tiers), `a_ig`/`a_co` register, and `stranger` is refused everywhere.

Numbered cases sent: W4-MEN-2 (re-approve after a revoke), -3, -9, -10, -12 (IG tier and College org), -22, -26
(persona after a revoke), -27, -29, -31, -33. Writes check `mn` (every mentor row of the write users, their role,
IG and organisation links, settings, socials, audit rows and notices). The last request removes it all and restores
the users' settings and socials (`mentors_apps.forget_people`).
"""

from __future__ import annotations

import json

from ..core import sql
from .b_common import adder, both, company, drop_cache, fixed, mark, mentor, nth, org, people, role
from .mentors_apps import MASK, P, cold, forget_people, people_rows, quoted, snapshot

NAMES = ("boss", "owner", "lead", "lead_off", "a_ig", "a_co", "stranger", "p_ig", "p_ig2", "p_co", "r_rej", "m_ig",
         "m_co", "m_off", "d_on", "as1", "as2", "as3", "as4")
LATER = "2026-12-06 09:00:00"
APPS = ("p_ig", "p_ig2", "p_co", "r_rej", "m_ig", "m_co", "m_co_co", "m_co_ca", "m_off", "d_on")


def mn_write_fixtures(db: str, seed: int) -> dict:
    crowd = people(db, "mn", seed, 20)[1:]
    bare = {r[0] for r in sql(db, f"""SELECT u.id FROM user u WHERE u.id IN ({quoted([c[0] for c in crowd])})
                                      AND NOT EXISTS (SELECT 1 FROM socials s WHERE s.user_id = u.id)""")}
    spot = NAMES.index("r_rej")
    for n, c in enumerate(crowd):
        if c[0] in bare and n != spot:
            crowd[n], crowd[spot] = crowd[spot], crowd[n]
            break
    leads = sql(db, "SELECT id, code FROM interest_group WHERE code IN ('AI', 'CLOUD', 'WEB') ORDER BY code")
    ig, code = nth(leads, seed)
    other = nth(sql(db, "SELECT id FROM interest_group WHERE status = 'active' AND code NOT IN ('AI', 'CLOUD', 'WEB') "
                        "ORDER BY code"), seed)[0]
    ids = [c[0] for c in crowd]
    f = lambda name: fixed(seed, "mn", name)  # noqa: E731
    return {**dict(zip(NAMES, crowd)), "users": ids, "snap": snapshot(db, ids), "ig": ig, "code": code,
            "ig2": other, "orgs": {k: f(f"org-mn{k}") for k in ("co1", "co2", "col")},
            "companies": [f("company-co1"), f("company-co2")],
            "app": {k: f(f"app-{k}") for k in APPS}, "um": {k: f(f"um-{k}") for k in APPS},
            "grant": {k: f(f"grant-{k}-0") for k in APPS}, "nope": f("nope")}


def setup_mn(args, fx: dict, seed: int) -> None:
    t, by, ig, o = mark(seed), fx["boss"][0], fx["ig"], fx["orgs"]
    role(args, seed, "mn", "boss", by, "Admins")
    role(args, seed, "mn", "lead", fx["lead"][0], f"{fx['code']} IGLead")
    role(args, seed, "mn", "lead_off", fx["lead_off"][0], f"{fx['code']} IGLead", verified=0)
    owner = fx["owner"][0]
    for key in ("co1", "co2"):
        company(args, seed, "mn", key, owner, org(args, seed, "mn", f"mn{key}", "Company", owner)["id"])
    org(args, seed, "mn", "mncol", "College", by)  # codes W4B<seed>MN...: organisation codes are unique

    def m(key, tier, user=None, **kw):
        return mentor(args, seed, "mn", key, user or fx[key][0], tier, by, **kw)

    def prefer(key, note=None):
        both(args, "UPDATE mentor_application SET preferred_ig_ids = %s, verification_note = "
             + ("%s" if note else "NULL") + " WHERE id = %s", json.dumps([ig]), *([note] if note else []),
             fx["app"][key])
    for key in ("p_ig", "p_ig2"):
        m(key, "IG_MENTOR", status="PENDING")
        prefer(key)
    m("p_co", "COMPANY_MENTOR", status="PENDING", scope=o["co1"])
    m("r_rej", "IG_MENTOR", status="REJECTED")
    prefer("r_rej", f"{t} not yet")
    m("m_ig", "IG_MENTOR", igs=[ig])
    m("m_off", "IG_MENTOR", igs=[ig], active=0)
    m("d_on", "CAMPUS_MENTOR", scope=o["col"])
    m("m_co", "IG_MENTOR", igs=[ig])
    m("m_co_co", "COMPANY_MENTOR", fx["m_co"][0], status="PENDING", scope=o["co1"], profile=False, grant=True,
      created=LATER)
    both(args, "UPDATE mentor_application SET status = 'APPROVED', verified_by_id = %s, verified_at = %s WHERE id = %s",
         by, LATER, fx["app"]["m_co_co"])
    m("m_co_ca", "CAMPUS_MENTOR", fx["m_co"][0], status="PENDING", scope=o["col"], profile=False, grant=True)


def mn_write_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "mn:", P, fx, seed, check=("mn",))
    t, ig, ig2, o, app, nope = mark(seed), fx["ig"], fx["ig2"], fx["orgs"], fx["app"], fx["nope"]
    link = "https://www.linkedin.com/in/w4b-parity"
    good = {"about": f"{t} about me", "expertise": "Rust, SQL", "hours": "2-5", "reason": f"{t} wants to mentor",
            "linkedin": link, "mentor_tier": "IG_MENTOR", "preferred_ig_ids": [ig]}
    # 3.1 register, status, change company, preferred IGs
    for name, body in (("campus", {"mentor_tier": "CAMPUS_MENTOR", "org": o["col"]}),
                       ("company college org", {"mentor_tier": "COMPANY_MENTOR", "org": o["col"]}),
                       ("company no org", {"mentor_tier": "COMPANY_MENTOR"}),
                       ("bad linkedin", {"linkedin": "https://example.com/in/me"}),
                       ("long linkedin", {"linkedin": "https://www.linkedin.com/in/" + "x" * 50}),
                       ("no igs", {"preferred_ig_ids": []}),
                       ("unknown ig", {"preferred_ig_ids": [nope]}),
                       ("bad hours", {"hours": "99"})):
        add(f"w register {name}", "POST", "register/", "stranger", {**good, **body}, mask=MASK)
    add("w register anon", "POST", "register/", None, good)
    add("w register ig", "POST", "register/", "a_ig", good, mask=MASK)
    add("w register ig again", "POST", "register/", "a_ig", good, mask=MASK)
    add("w register company", "POST", "register/", "a_co",
        {**good, "mentor_tier": "COMPANY_MENTOR", "org": o["co1"]}, mask=MASK)
    add("w register get", "GET", "register/", "a_ig", mask=MASK)
    add("w status applicant", "GET", "status/", "a_co", mask=MASK)
    add("w register get rejected", "GET", "register/", "r_rej", mask=MASK)
    add("w register patch rejected", "PATCH", "register/", "r_rej",
        {"id": app["r_rej"], "about": f"{t} second try", "linkedin": "https://www.linkedin.com/in/w4b-again"},
        mask=MASK)
    add("w register patch approved", "PATCH", "register/", "m_ig", {"id": app["m_ig"], "about": f"{t} x"}, mask=MASK)
    add("w register patch other's", "PATCH", "register/", "stranger", {"id": app["p_ig"], "about": "x"}, mask=MASK)
    add("w register patch unknown", "PATCH", "register/", "r_rej", {"id": nope, "about": "x"}, mask=MASK)
    add("w register patch no id", "PATCH", "register/", "r_rej", {"about": "x"}, mask=MASK)
    pig = f"{app['m_ig']}/preferred-igs/"
    add("w preferred-igs get", "GET", pig, "m_ig", mask=MASK)
    add("w preferred-igs same", "PATCH", pig, "m_ig", {"preferred_ig_ids": [ig]}, mask=MASK)
    add("w preferred-igs add", "PATCH", pig, "m_ig", {"preferred_ig_ids": [ig, ig2]}, mask=MASK)
    add("w preferred-igs again", "PATCH", pig, "m_ig", {"preferred_ig_ids": [ig, ig2]}, mask=MASK)
    add("w preferred-igs other's", "PATCH", f"{app['p_ig']}/preferred-igs/", "m_ig", {"preferred_ig_ids": [ig2]})
    add("w preferred-igs learner", "PATCH", pig, "stranger", {"preferred_ig_ids": [ig2]})
    for name, who, body in (("company", "m_co", {"org_id": o["co2"], "reason": f"{t} moving"}),
                            ("college org", "m_co", {"org_id": o["col"], "reason": f"{t} campus"}),
                            ("ig tier", "m_off", {"org_id": o["co2"], "reason": f"{t} ig"}),
                            ("unknown org", "m_co", {"org_id": nope}), ("no org", "m_co", {}),
                            ("learner", "stranger", {"org_id": o["co2"]})):
        add(f"w change-company {name}", "POST", "change-company/", who, body, mask=MASK)
    # 3.2 verify and grants
    v = lambda key: f"verify/{app[key]}/"  # noqa: E731
    yes = {"status": "APPROVED"}
    add("w verify by stranger", "PATCH", v("p_ig"), "stranger", yes)
    add("w verify unknown by stranger", "PATCH", f"verify/{nope}/", "stranger", yes)
    add("w verify unknown", "PATCH", f"verify/{nope}/", "boss", yes)
    add("w verify own", "PATCH", v("p_co"), "p_co", yes)
    add("w verify company by admin", "PATCH", v("p_co"), "boss", yes)
    add("w verify company by lead", "PATCH", v("p_co"), "lead", yes)
    add("w verify company", "PATCH", v("p_co"), "owner", yes, mask=MASK)
    add("w verify company again", "PATCH", v("p_co"), "owner", {"status": "REJECTED", "verification_note": "x"})
    add("w verify ig by owner", "PATCH", v("p_ig"), "owner", yes)
    add("w verify ig by lead", "PATCH", v("p_ig"), "lead", yes, mask=MASK)
    add("w verify ig by unverified lead", "PATCH", v("p_ig2"), "lead_off", yes, mask=MASK)
    add("w verify bad status", "PATCH", v("p_ig2"), "boss", {"status": "GRANT_REVOKED"}, mask=MASK)
    add("w reject no note", "PATCH", v("r_rej"), "boss", {"status": "REJECTED"}, mask=MASK)
    add("w reject", "PATCH", v("r_rej"), "boss", {"status": "REJECTED", "verification_note": f"{t} not this time"},
        mask=MASK)
    g = lambda key: f"{app[key]}/grants/"  # noqa: E731
    add("w grants by owner", "GET", g("m_co_co"), "owner", mask=MASK)
    add("w grants by admin", "GET", g("m_co"), "boss", mask=MASK)
    add("w grants by stranger", "GET", g("m_co_co"), "stranger")
    add("w grants unknown by stranger", "GET", f"{nope}/grants/", "stranger")
    sw = "persona/switch/"
    add("w persona pending scope", "POST", sw, "m_co",
        {"persona": "mentor", "scope_type": "CAMPUS_MENTOR", "scope_id": o["col"]}, mask=MASK)
    add("w persona company", "POST", sw, "m_co",
        {"persona": "mentor", "scope_type": "COMPANY_MENTOR", "scope_id": o["co1"]}, mask=MASK)
    add("w persona current", "GET", "persona/current/", "m_co", mask=MASK)
    rv = f"{g('m_co_co')}{fx['grant']['m_co_co']}/"
    add("w revoke by stranger", "DELETE", rv, "stranger")
    add("w revoke other app's grant", "DELETE", f"{g('m_co_co')}{fx['grant']['m_co']}/", "owner")
    add("w revoke unknown app", "DELETE", f"{nope}/grants/{fx['grant']['m_co_co']}/", "owner")
    add("w revoke", "DELETE", rv, "owner", mask=MASK)
    add("w revoke again", "DELETE", rv, "owner")
    add("w persona after revoke", "GET", "persona/status/", "m_co", mask=MASK)
    add("w persona lost scope", "POST", sw, "m_co",
        {"persona": "mentor", "scope_type": "COMPANY_MENTOR", "scope_id": o["co1"]}, mask=MASK)
    add("w reapprove revoked", "PATCH", v("m_co_co"), "owner", yes, mask=MASK)
    add("w persona fallback", "POST", sw, "m_co", {"persona": "mentor"}, mask=MASK)
    add("w status many", "GET", "status/", "m_co", mask=MASK)
    # 3.3 assign, unassign, deactivate, reactivate
    a = lambda *keys: [fx[k][1] for k in keys]  # noqa: E731
    for name, who, body in (("by learner", "stranger", {"user_muids": a("as1"), "mentor_tier": "MENTOR"}),
                            ("unknown muid", "boss", {"user_muids": a("as1") + ["nobody-w4b@mulearn"],
                                                      "mentor_tier": "MENTOR"}),
                            ("empty", "boss", {"user_muids": [], "mentor_tier": "MENTOR"}),
                            ("company no org", "boss", {"user_muids": a("as4"), "mentor_tier": "COMPANY_MENTOR"}),
                            ("campus company org", "boss", {"user_muids": a("as3"), "mentor_tier": "CAMPUS_MENTOR",
                                                            "org_id": o["co1"]}),
                            ("mentor", "boss", {"user_muids": a("as1", "as2"), "mentor_tier": "MENTOR",
                                                "about": f"{t} assigned"}),
                            ("ig", "boss", {"user_muids": a("as2"), "mentor_tier": "IG_MENTOR", "ig_ids": [ig, ig2]}),
                            ("campus", "boss", {"user_muids": a("as3"), "mentor_tier": "CAMPUS_MENTOR",
                                                "org_id": o["col"]}),
                            ("company", "boss", {"user_muids": a("as4"), "mentor_tier": "COMPANY_MENTOR",
                                                 "org_id": o["co1"], "hours": "1-2"}),
                            ("campus again", "boss", {"user_muids": a("as3"), "mentor_tier": "CAMPUS_MENTOR",
                                                      "org_id": o["col"]}),
                            ("deactivated mentor", "boss", {"user_muids": a("m_off"), "mentor_tier": "MENTOR"})):
        add(f"w assign {name}", "POST", "admin/assign/", who, body, mask=MASK)
    add("w overview campus", "GET", "overview/", "as3", mask=MASK,
        before=cold([f":1:mentor_dash_scope:CAMPUS_MENTOR:{o['col']}"]))
    add("w unassign ig", "DELETE", f"admin/assign/{fx['as2'][1]}/?mentor_tier=IG_MENTOR", "boss", mask=MASK)
    add("w unassign", "DELETE", f"admin/assign/{fx['as1'][1]}/", "boss", mask=MASK)
    add("w unassign no profile", "DELETE", f"admin/assign/{fx['stranger'][1]}/", "boss")
    add("w unassign unknown", "DELETE", "admin/assign/nobody-w4b@mulearn/", "boss")
    add("w unassign by learner", "DELETE", f"admin/assign/{fx['as3'][1]}/", "stranger")
    um = fx["um"]
    add("w deactivate no reason", "POST", f"admin/deactivate/{um['d_on']}/", "boss", {})
    add("w deactivate by learner", "POST", f"admin/deactivate/{um['d_on']}/", "stranger", {"reason": "x"})
    add("w deactivate", "POST", f"admin/deactivate/{um['d_on']}/", "boss", {"reason": f"{t} on a break"}, mask=MASK)
    add("w deactivate unknown", "POST", f"admin/deactivate/{fx['nope']}/", "boss", {"reason": "x"})
    add("w public profile deactivated", "GET", f"public/profile/{um['d_on']}/", "stranger", mask=MASK)
    add("w revoke by admin", "DELETE", f"{g('d_on')}{fx['grant']['d_on']}/", "boss", mask=MASK)
    add("w public profile revoked", "GET", f"public/profile/{um['d_on']}/", "stranger", mask=MASK)
    add("w persona deactivated", "POST", sw, "m_off", {"persona": "mentor"}, mask=MASK)
    add("w reactivate by learner", "POST", f"admin/reactivate/{um['m_off']}/", "stranger", {})
    add("w reactivate", "POST", f"admin/reactivate/{um['m_off']}/", "boss", {}, mask=MASK)
    add("w reactivate unknown", "POST", f"admin/reactivate/{fx['nope']}/", "boss", {})
    add("w persona reactivated", "POST", sw, "m_off", {"persona": "mentor"}, mask=MASK)
    add("w persona learner", "POST", sw, "m_off", {"persona": "learner"}, mask=MASK)
    add("w persona bad", "POST", sw, "m_off", {"persona": "admin"})
    add("w persona by learner", "POST", sw, "stranger", {"persona": "mentor"})
    # 3.4 profile and reads of the new state
    add("w profile", "PATCH", "profile/", "m_ig", {"about": f"{t} updated", "expertise": "Go", "hours": "5-10",
                                                   "linkedin": "https://www.linkedin.com/in/w4b-m-ig"}, mask=MASK)
    add("w profile long linkedin", "PATCH", "profile/", "m_ig",
        {"linkedin": "https://www.linkedin.com/in/" + "y" * 50}, mask=MASK)
    add("w profile bad hours", "PATCH", "profile/", "m_ig", {"hours": "99"}, mask=MASK)
    add("w profile learner", "PATCH", "profile/", "stranger", {"about": "x"})
    for name, path in (("profile", "profile/"), ("completion", "profile/completion/"), ("activity", "activity/"),
                       ("analytics", "analytics/personal/"), ("persona status", "persona/status/"),
                       ("persona current", "persona/current/")):
        add(f"w {name} get", "GET", path, "m_ig", mask=MASK)
    add("w public profile", "GET", f"public/profile/{um['m_ig']}/", "stranger", mask=MASK)
    add("w public availability", "GET", f"public/availability/{um['m_ig']}/", "stranger", mask=MASK)
    add("w detail", "GET", f"detail/{app['p_co']}/", "boss", mask=MASK)
    add("w deactivated list", "GET", f"admin/deactivated/?search={fx['d_on'][1]}", "boss", mask=MASK)
    reqs[-1]["after"] = lambda args: forget_mn(args, fx)
    return reqs


def forget_mn(args, fx: dict) -> None:
    drop_cache(f":1:mentor_dash_scope:CAMPUS_MENTOR:{fx['orgs']['col']}")
    forget_people(args, fx["users"], fx["snap"], list(fx["orgs"].values()), fx["companies"])


def mn_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    return people_rows(db, meta["fx"]["users"])
