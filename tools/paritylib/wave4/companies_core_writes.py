"""Wave 4b `co:` write requests (companies part 1, discovery E §3.1-§3.5) on the rows `companies_core.setup_co` adds.
Every request checks the `co` rows (the seed's companies, their organisations and members, co-admin links, jobs and
rules, applications, mentor profiles, applications and grants, Company and Mentor role links, the notifications and
audit rows the seed's people and companies caused). Numbered differences are sent as they are (W4-COM-2..-9, -11,
-12, -15, -18, -19, -22, -24, -26..-28, -30, -31). Order matters: the co-admin cap is hit before and after the
answers, the mentor's job cap before the reviews, and the profile edits come last (they rename `coacme`). The last
request removes what the seed made.
"""

from __future__ import annotations

import time

from .b_common import NEW, adder, chain, drop_cache, fixed, iso, mark, slug
from .companies_core import CO, forget_co

MASK = NEW + (r"\.response(.*\.)?(company_id|verified_at|revoked_at|approved_at|verification_requested_at|"
              r"verified_since|deleted_at)",)


def co_write_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "co:", CO, fx, seed, check=("co",))
    for part in (lifecycle, delegates, company_mentors, jobs, views, applications, profile):
        part(add, fx, seed)
    reqs[-1]["after"] = chain(reqs[-1].get("after"), lambda args: forget_co(args, fx, seed))
    return reqs


def registration(fx: dict, seed: int, key: str, **kw) -> dict:
    return {"name": f"{mark(seed)} co {key}", "description": "A parity company registered during the run.",
            "short_pitch": "We build parity tools.", "industry_sector": "Software", "company_size": "1-10",
            "email": f"{slug(seed)}co-{key}@company.parity.example", "website_link": "https://fresh.parity.example",
            "linkedin_url": "https://www.linkedin.com/company/parity", "location": "Kochi",
            "district_id": fx["district"], "state_id": fx["state"], "country_id": fx["country"],
            "legal_name": f"{mark(seed)} co {key} Pvt Ltd", "registration_number": f"REG-{seed}-{key}",
            "tax_id": f"TAX-{seed}", "founded_year": 2020, "remote_policy": "hybrid", "tech_stack": ["Rust", "SQL"],
            "perks": ["Remote days"], "verification_document_url": f"https://docs.parity.example/{key}.pdf", **kw}


def lifecycle(add, fx: dict, seed: int) -> None:
    r, m, cos = "register/", mark(seed), fx["companies"]
    good = lambda key, **kw: registration(fx, seed, key, **kw)  # noqa: E731
    add("w register anon", "POST", r, None, good("anon"))
    add("w register no document", "POST", r, "reg2", {k: v for k, v in good("reg2").items()
                                                      if k != "verification_document_url"})
    add("w register long pitch", "POST", r, "reg2", good("reg2", short_pitch="word " * 151))
    add("w register district mismatch", "POST", r, "reg2", good("reg2", state_id=fx["other_state"]))
    add("w register taken name", "POST", r, "reg2", good("reg2", name=f"{m} co coacme"))
    add("w register bad perks", "POST", r, "reg2", good("reg2", perks="free lunch"))
    add("w register", "POST", r, "registrant", good("fresh"), mask=MASK)
    add("w register again", "POST", r, "registrant", good("fresh2"))
    add("w status registrant", "GET", "status/", "registrant", mask=MASK)
    add("w register edit", "PATCH", r, "registrant", {"description": "Edited before review.",
                                                      "industry_sector": "Fintech"}, mask=MASK)
    add("w register no ascii name", "POST", r, "reg3", good("reg3", name="ಕನ್ನಡ ಕಂಪನಿ"), mask=MASK)  # W4-COM-31
    add("w register edit none", "PATCH", r, "applier", {"description": "Nothing to edit."})
    add("w register edit verified", "PATCH", r, "owner", {"description": "Already verified."})
    v = lambda key: f"verify/{cos[key]}/"  # noqa: E731
    add("w verify learner", "PATCH", v("copend"), "applicant", {"status": "verified"})
    add("w verify bad status", "PATCH", v("copend"), "admin", {"status": "approved"})
    add("w verify no document", "PATCH", v("conodoc"), "admin", {"status": "verified"})
    add("w verify", "PATCH", v("copend"), "admin", {"status": "verified"}, mask=MASK)  # W4-COM-3, -20
    add("w verify again", "PATCH", v("copend"), "admin", {"status": "verified"})
    add("w verify unknown", "PATCH", f"verify/{fixed(seed, 'co', 'nobody')}/", "admin", {"status": "verified"})
    add("w reject no reason", "PATCH", v("corej"), "admin", {"status": "rejected"})
    add("w reject", "PATCH", v("corej"), "admin", {"status": "rejected", "rejection_reason": f"{m} co unreadable"})
    add("w status rejected", "GET", "status/", "rejown", mask=MASK)
    add("w resubmit registration", "PATCH", r, "rejown",
        {"description": "New documents attached.", "verification_document_url": "https://docs.parity.example/v2.pdf"},
        mask=MASK)
    add("w verify adopt", "PATCH", v("coadopt"), "admin", {"status": "verified"}, mask=MASK)  # W4-COM-26
    add("w detail verified", "GET", f"{cos['copend']}/", "admin", mask=MASK)  # W4-COM-5
    add("w profile verified owner", "GET", "profile/", "pendown", mask=MASK)
    add("w public verified", "GET", f"profile/public/{fx['slugs']['copend']}/", None, client=f"10.7{seed}.3.1",
        mask=MASK)
    add("w deactivate co-admin", "POST", "deactivate/", "selfco")
    add("w deactivate learner", "POST", "deactivate/", "applicant")
    add("w deactivate", "POST", "deactivate/", "selfown")  # W4-COM-9
    add("w deactivate again", "POST", "deactivate/", "selfown")
    add("w status deactivated", "GET", "status/", "selfown", mask=MASK)
    add("w invitations deactivated", "GET", "admin-link/invitations/", "selfinv", mask=MASK)
    a = lambda key, act: f"{cos[key]}/{act}/"  # noqa: E731
    add("w profile dual", "GET", "profile/", "dual", mask=MASK)  # W4-COM-2: before codeact's link is revoked
    add("w admin deactivate learner", "POST", a("codeact", "deactivate"), "applicant")
    add("w admin deactivate pending", "POST", a("corej", "deactivate"), "admin")
    add("w admin deactivate", "POST", a("codeact", "deactivate"), "admin")
    add("w admin deactivate again", "POST", a("codeact", "deactivate"), "admin")
    add("w reactivate learner", "POST", a("codeact", "reactivate"), "applicant")
    add("w reactivate", "POST", a("codeact", "reactivate"), "admin")
    add("w reactivate again", "POST", a("codeact", "reactivate"), "admin")
    add("w reactivate unknown", "POST", f"{fixed(seed, 'co', 'nobody')}/reactivate/", "admin")
    add("w summary", "GET", "summary/", "admin")  # W4-COM-15
    add("w list mine", "GET", f"list/?search={m} co&sortBy=name", "admin", mask=MASK)
    add("w list deactivated", "GET", f"list/?status=deactivated&search={m} co", "admin", mask=MASK)
    add("w list pending page 2", "GET", f"list/?status=pending&search={m} co&perPage=2&pageIndex=2", "admin",
        mask=MASK)
    add("w verify deactivated", "PATCH", v("coself"), "admin", {"status": "verified"}, mask=MASK)  # W4-COM-30
    add("w register bad link", "POST", r, "reg2", good("reg2", website_link="javascript:alert(1)"))  # W4-COM-28


def delegates(add, fx: dict, seed: int) -> None:
    k, links = "admin-link/", fx["links"]
    muid = lambda who: {"muid": fx[who][1]}  # noqa: E731
    add("w invite over cap", "POST", k, "owner", muid("newbie"))  # 6 accepted or pending
    add("w invite by co-admin", "POST", k, "coadmin", muid("newbie"))
    add("w invite learner", "POST", k, "applicant", muid("newbie"))
    add("w invite unknown", "POST", k, "owner", {"muid": f"nobody-{slug(seed)}co@mulearn"})
    add("w invite missing", "POST", k, "owner", {})
    add("w invite self", "POST", k, "owner", muid("owner"))
    add("w invite accepted", "POST", k, "owner", muid("coadmin"))
    add("w invitations", "GET", f"{k}invitations/", "invitee", mask=MASK)
    add("w invitations none", "GET", f"{k}invitations/", "newbie")
    r = lambda key: f"{k}{links[key]}/respond/"  # noqa: E731
    add("w respond other", "POST", r("invitee"), "decliner", {"accept": True})
    add("w respond accept", "POST", r("invitee"), "invitee", {"accept": True})
    add("w respond again", "POST", r("invitee"), "invitee", {"accept": True})
    add("w respond string false", "POST", r("stringy"), "stringy", {"accept": "false"})  # W4-COM-11
    add("w respond decline", "POST", r("decliner"), "decliner", {"accept": False})
    add("w leave", "DELETE", f"{k}{links['leaver']}/leave/", "leaver")
    add("w leave again", "DELETE", f"{k}{links['leaver']}/leave/", "leaver")
    add("w leave pending", "DELETE", f"{k}{links['cancelled']}/leave/", "cancelled")
    add("w revoke by co-admin", "DELETE", f"{k}{links['revokee']}/", "coadmin")
    add("w revoke", "DELETE", f"{k}{links['revokee']}/", "owner")
    add("w cancel", "DELETE", f"{k}{links['cancelled']}/", "owner")
    add("w revoke again", "DELETE", f"{k}{links['revokee']}/", "owner")
    add("w revoke other company", "DELETE", f"{k}{links['dual_b']}/", "owner")
    add("w reinvite declined", "POST", k, "owner", muid("decliner"))
    add("w invite", "POST", k, "owner", muid("newbie"))
    add("w invite cap", "POST", k, "owner", muid("member2"))  # 5 again
    add("w links", "GET", f"{k}list/", "owner", mask=MASK)
    add("w links co-admin", "GET", f"{k}list/", "invitee", mask=MASK)
    add("w links mentor", "GET", f"{k}list/", "mentor")
    add("w invitations newbie", "GET", f"{k}invitations/", "newbie", mask=MASK)
    add("w respond default", "POST", f"{k}{links['decliner']}/respond/", "decliner", {})  # `accept` defaults to true


def company_mentors(add, fx: dict, seed: int) -> None:
    n, a, m, acme = "mentor/nominate/", "mentor/apply/", mark(seed), fx["companies"]["coacme"]
    muid = lambda who, **kw: {"muid": fx[who][1], **kw}  # noqa: E731
    add("w nominate learner", "POST", n, "applicant", muid("member"))
    add("w nominate mentor", "POST", n, "mentor", muid("member"))
    add("w nominate unknown", "POST", n, "owner", {"muid": f"nobody-{slug(seed)}co@mulearn"})
    add("w nominate self", "POST", n, "owner", muid("owner"))
    add("w nominate outsider", "POST", n, "owner", muid("applicant"))
    add("w nominate existing", "POST", n, "owner", muid("mentor"))
    add("w nominate", "POST", n, "owner", muid("member", reason=f"{m} co reviews every pull request"), mask=MASK)
    add("w nominate again", "POST", n, "owner", muid("member"))
    add("w nominate by co-admin", "POST", n, "coadmin", muid("member2"), mask=MASK)
    apply = {"company_id": acme, "about": f"{m} co mentor applicant", "expertise": "Rust, testing",
             "reason": f"{m} co wants to give back", "hours": "2-5"}
    # Django stores the seconds only: one second after the nomination, so `mentor/list/`'s newest first has no tie
    add("w mentor apply", "POST", a, "applier", apply, mask=MASK, before=lambda: time.sleep(1.1))
    add("w mentor apply again", "POST", a, "applier", apply)
    add("w mentor apply owner", "POST", a, "owner", {"company_id": acme})
    add("w mentor apply co-admin", "POST", a, "coadmin", {"company_id": acme})
    add("w mentor apply pending company", "POST", a, "applicant5", {"company_id": fx["companies"]["corej"]})
    add("w mentor apply unknown", "POST", a, "applicant5", {"company_id": fixed(seed, "co", "nobody")})
    add("w mentor apply bad hours", "POST", a, "applicant5", {**apply, "hours": "lots"})
    add("w mentor apply missing company", "POST", a, "applicant5", {"about": "Who?"})
    add("w mentor list", "GET", "mentor/list/", "owner", mask=MASK)
    add("w mentor list co-admin", "GET", "mentor/list/", "coadmin", mask=MASK)
    add("w mentor list mentor", "GET", "mentor/list/", "mentor")


def jobs(add, fx: dict, seed: int) -> None:
    m, ids = mark(seed), fx["jobs"]
    j = lambda key: f"jobs/{ids[key]}/"  # noqa: E731
    body = lambda key, **kw: {"title": f"{m} co job {key}", "job_type": "Full-Time", "experience": "0-1",  # noqa: E731
                              "job_description": "Build parity tools.", "location": "Kochi", "salary_range": "4-6 LPA",
                              **kw}
    add("w job learner", "POST", "jobs/", "applicant", body("learner"))
    add("w job idle mentor", "POST", "jobs/", "idle", body("idle"))
    add("w job mentor", "POST", "jobs/", "mentor", body("by mentor"), mask=MASK)
    add("w job mentor cap", "POST", "jobs/", "mentor", body("mentor cap"))  # 5 waiting or returned
    add("w job", "POST", "jobs/", "owner", body("made", duration_value=3, duration_unit="months",
                                                certificate_provided="Yes", hourly_rate="250.50", stipend="10000",
                                                deliverables=["A report"], expires_at=iso(days=40),
                                                rules=[{"rule_type": "min_karma", "rule_value": "10"}]), mask=MASK)
    add("w job co-admin", "POST", "jobs/", "coadmin", body("by co-admin", job_type="Remote"), mask=MASK)
    add("w job lowercase type", "POST", "jobs/", "owner",  # W4-COM-6
        body("lowercase", job_type="full-time", duration_value=2, duration_unit="WEEKS"), mask=MASK)
    add("w job bad type", "POST", "jobs/", "owner", body("bad type", job_type="Freelance"))  # W4-COM-6
    add("w job duration without unit", "POST", "jobs/", "owner", body("duration", duration_value=2))
    add("w job bad rule", "POST", "jobs/", "owner", body("bad rule", rules=[{"rule_type": "min_karma",
                                                                             "rule_value": "lots"}]))  # W4-COM-7
    add("w job no title", "POST", "jobs/", "owner", {"job_type": "Gig"})
    add("w jobs", "GET", f"jobs/?search={m} co job&sortBy=title", "owner", mask=MASK)
    add("w jobs unordered", "GET", "jobs/?perPage=5", "coadmin", mask=MASK)  # W4-COM-22
    add("w jobs mentor", "GET", f"jobs/?search={m} co job&sortBy=title", "mentor", mask=MASK)
    add("w jobs pending", "GET", "jobs/pending/?sortBy=title", "owner", mask=MASK)
    add("w jobs pending co-admin", "GET", "jobs/pending/?search=mentor", "coadmin", mask=MASK)
    add("w jobs pending mentor", "GET", "jobs/pending/", "mentor")
    add("w job approve mentor", "POST", j("p1") + "approve/", "mentor")
    add("w job approve", "POST", j("p1") + "approve/", "owner")
    add("w job approve again", "POST", j("p1") + "approve/", "owner")
    add("w job approve own", "POST", j("mine") + "approve/", "owner")
    add("w job approve by co-admin", "POST", j("mine") + "approve/", "coadmin")
    add("w job approve other company", "POST", j("bpend") + "approve/", "owner")
    add("w job approve unknown", "POST", f"jobs/{fixed(seed, 'co', 'no-job')}/approve/", "owner")
    add("w job reject no reason", "POST", j("p2") + "reject/", "owner", {})
    add("w job reject", "POST", j("p2") + "reject/", "owner", {"reason": f"{m} co not a fit this term"})
    add("w job reject again", "POST", j("p2") + "reject/", "owner", {"reason": "Again."})
    add("w job changes no note", "POST", j("p3") + "request-changes/", "owner", {})
    add("w job changes long note", "POST", j("p4") + "request-changes/", "owner", {"note": "n" * 600})  # W4-COM-19
    add("w job changes mentor", "POST", j("p4") + "request-changes/", "mentor", {"note": "Mine."})
    add("w job changes", "POST", j("p3") + "request-changes/", "coadmin", {"note": f"{m} co add the stipend"})
    add("w job resubmit", "PATCH", j("p3"), "mentor", {"status": "Active", "stipend": "8000"}, mask=MASK)
    add("w job approve revised", "POST", j("p3") + "approve/", "owner")  # W4-COM-4
    add("w job resubmit returned", "PATCH", j("needs"), "mentor", {"status": "Active"}, mask=MASK)
    add("w job edit rejected", "PATCH", j("rejected"), "owner", {"title": f"{m} co job rejected again"})
    add("w job edit mentor", "PATCH", j("edit"), "mentor", {"location": "Remote"}, mask=MASK)  # W4-COM-24
    add("w job edit idle", "PATCH", j("edit"), "idle", {"location": "Remote"}, mask=MASK)  # W4-COM-24
    add("w job edit", "PATCH", j("draft"), "owner", {"status": "Active", "title": f"{m} co job draft live",
                                                     "rules": [{"rule_type": "max_level", "rule_value": "9"}]},
        mask=MASK)
    add("w job edit bad status", "PATCH", j("status"), "owner", {"status": "Bogus"})
    add("w job edit lowercase status", "PATCH", j("status"), "coadmin", {"status": "closed"}, mask=MASK)  # W4-COM-6
    add("w job edit other company", "PATCH", j("bopen"), "owner", {"title": "Not mine."})
    add("w job detail", "GET", j("open"), "owner", mask=MASK)
    add("w job detail co-admin", "GET", j("p3"), "coadmin", mask=MASK)  # W4-COM-4: the note after approval
    add("w job detail mentor hidden", "GET", j("rejected"), "mentor", mask=MASK)  # W4-COM-24
    add("w job detail other company", "GET", j("bopen"), "owner")
    add("w job delete mentor", "DELETE", j("delm"), "mentor")  # W4-COM-24
    add("w job delete idle", "DELETE", j("delm"), "idle")  # W4-COM-24
    add("w job delete learner", "DELETE", j("del"), "applicant")
    add("w job delete", "DELETE", j("del"), "owner")
    add("w job delete again", "DELETE", j("del"), "owner")


def views(add, fx: dict, seed: int) -> None:
    ids = fx["jobs"]
    key = lambda job, addr: f":1:job_view_dedup:{ids[job]}:{addr}"  # noqa: E731
    drop = lambda job, *addrs: (lambda: drop_cache(*(key(job, a) for a in addrs)))  # noqa: E731
    ip = lambda n: f"10.7{seed}.2.{n}"  # noqa: E731
    v = lambda job: f"jobs/{ids[job]}/view/"  # noqa: E731
    add("w view", "POST", v("open"), None, {}, client=ip(1), before=drop("open", ip(1)))
    add("w view repeat", "POST", v("open"), None, {}, client=ip(1))
    add("w view other client", "POST", v("open"), "applicant", {}, client=ip(2), before=drop("open", ip(2)))
    add("w view not listed", "POST", v("rejected"), None, {}, client=ip(3), before=drop("rejected", ip(3)))
    add("w view expired", "POST", v("expired"), None, {}, client=ip(4), before=drop("expired", ip(4)))  # W4-COM-8
    add("w view unknown", "POST", f"jobs/{fixed(seed, 'co', 'no-job')}/view/", None, {}, client=ip(5))
    first, second, hop = f"198.51.100.{seed}", f"198.51.100.{seed + 100}", ip(5)
    add("w view forwarded", "POST", v("open"), None, {}, client=f"{first}, {hop}",
        before=drop("open", first, second, hop))  # W4-COM-27
    add("w view forwarded again", "POST", v("open"), None, {}, client=f"{second}, {hop}")  # W4-COM-27
    j = lambda job: f"jobs/{ids[job]}/analytics/"  # noqa: E731
    add("w analytics", "GET", j("open"), "owner")
    add("w analytics mentor", "GET", j("open"), "mentor")
    add("w analytics idle", "GET", j("open"), "idle")  # W4-COM-24
    add("w analytics deleted", "GET", j("del"), "owner")


def applications(add, fx: dict, seed: int) -> None:
    m, ids, apps = mark(seed), fx["jobs"], fx["apps"]
    ap = lambda job, mount="apply": f"jobs/{ids[job]}/{mount}/"  # noqa: E731
    cv = lambda who: {"resume_link": f"https://cv.parity.example/{slug(seed)}{who}.pdf",  # noqa: E731
                      "cover_letter": f"{m} co {who} would like to join."}
    st = lambda key: f"applications/{apps[key]}/status/"  # noqa: E731
    wd = lambda key: f"applications/{apps[key]}/withdraw/"  # noqa: E731
    rs = lambda key: f"applications/{apps[key]}/resubmit/"  # noqa: E731
    add("w apply anon", "POST", ap("open"), None, cv("anon"))
    for who in ("owner", "coadmin", "mentor", "idle"):  # the company's own people
        add(f"w apply {who}", "POST", ap("open"), who, cv(who))
    add("w apply no resume", "POST", ap("open"), "applicant", {"cover_letter": "No resume."})
    add("w apply", "POST", ap("open"), "applicant", cv("applicant"), mask=MASK)
    add("w apply again", "POST", ap("open"), "applicant", cv("applicant"))
    add("w apply second mount", "POST", ap("open2", "applications"), "applicant2", cv("applicant2"), mask=MASK)
    add("w apply expired", "POST", ap("expired"), "applicant5", cv("applicant5"), mask=MASK)  # W4-COM-8
    add("w apply rule", "POST", ap("rule"), "applicant5", cv("applicant5"))
    add("w apply closed", "POST", ap("closed"), "applicant5", cv("applicant5"))
    add("w apply deleted", "POST", ap("del"), "applicant5", cv("applicant5"))
    add("w apply rejected job", "POST", ap("rejected"), "applicant5", cv("applicant5"))
    add("w applicants", "GET", ap("open", "applications") + "?sortBy=status", "owner", mask=MASK)
    add("w applicants first mount", "GET", ap("open") + "?sortBy=-applied_at", "coadmin", mask=MASK)
    add("w applicants search", "GET", ap("open", "applications") + "?search=Selected", "owner", mask=MASK)
    add("w applicants unordered", "GET", ap("open", "applications"), "owner", mask=MASK)  # W4-COM-22
    add("w applicants mentor", "GET", ap("open", "applications"), "mentor", mask=MASK)  # W4-COM-24
    add("w applicants deleted job", "GET", ap("gone", "applications"), "owner", mask=MASK)  # W4-COM-8
    add("w applicants learner", "GET", ap("open", "applications"), "applicant")
    add("w resubmit pending", "PATCH", rs("pend"), "applicant3", {"cover_letter": "Again."})
    add("w status shortlist", "PATCH", st("pend"), "owner", {"status": "Shortlisted"}, mask=MASK)
    add("w status interview", "PATCH", st("pend"), "coadmin", {"status": "Interview"}, mask=MASK)
    add("w status reject no reason", "PATCH", st("pend"), "owner", {"status": "Rejected"})
    add("w status unknown value", "PATCH", st("pend"), "owner", {"status": "Hired"})  # W4-COM-6
    add("w status selected locked", "PATCH", st("sel"), "owner", {"status": "Rejected", "rejection_reason": "No."})
    add("w status learner", "PATCH", st("pend"), "applicant", {"status": "Selected"})
    add("w status other company", "PATCH", st("pend"), "owner2", {"status": "Selected"})
    add("w status mentor", "PATCH", st("pend"), "mentor", {"status": "In-Review"}, mask=MASK)  # W4-COM-24
    add("w status lowercase reject", "PATCH", st("pend"), "owner", {"status": "rejected"}, mask=MASK)  # W4-COM-6
    add("w resubmit", "PATCH", rs("rej"), "rejected", {"resume_link": "https://cv.parity.example/v2.pdf",
                                                       "cover_letter": f"{m} co updated letter"})
    add("w resubmit other", "PATCH", rs("rej"), "applicant", {"cover_letter": "Not mine."})
    add("w withdraw selected", "DELETE", wd("sel"), "selected")
    add("w withdraw other", "DELETE", wd("rej"), "applicant")
    add("w withdraw", "DELETE", wd("rej"), "rejected")
    add("w withdraw again", "DELETE", wd("rej"), "rejected")
    add("w resubmit withdrawn", "PATCH", rs("rej"), "rejected", {"cover_letter": f"{m} co back again"})
    add("w resubmit closed job", "PATCH", rs("wd"), "withdrawn", {"cover_letter": "Still keen."})  # W4-COM-8
    add("w my applications", "GET", "applications/me/", "rejected", mask=MASK)
    add("w my applications deleted job", "GET", f"applications/me/?search={m}", "applicant4", mask=MASK)
    add("w my applications page", "GET", "applications/me/?perPage=1&pageIndex=1&sortBy=-applied_at", "applicant",
        mask=MASK)
    add("w apply bad link", "POST", ap("open2"), "applicant4", {"resume_link": "javascript:alert(1)"})  # W4-COM-28


def profile(add, fx: dict, seed: int) -> None:
    m, p = mark(seed), "profile/"
    pub = f"profile/public/{fx['slugs']['coacme']}/"
    add("w public acme", "GET", pub, None, client=f"10.7{seed}.3.2", mask=MASK)
    add("w public acme jobs", "GET", f"{pub}jobs/?sortBy=title", None, client=f"10.7{seed}.3.3", mask=MASK)
    add("w profile co-admin", "GET", p, "coadmin", mask=MASK)
    add("w profile mentor", "GET", p, "mentor", mask=MASK)
    add("w profile idle", "GET", p, "idle", mask=MASK)  # W4-COM-24
    add("w profile edit co-admin", "PATCH", p, "coadmin", {"description": "Not the owner."})
    add("w profile edit mentor", "PATCH", p, "mentor", {"description": "Not the owner."})
    add("w profile edit", "PATCH", p, "owner", {"website_link": "https://acme-two.parity.example",
                                                "tech_stack": ["Rust", "Postgres"], "company_size": "51-200",
                                                "culture_text": "We ship small changes."}, mask=MASK)
    add("w profile edit long pitch", "PATCH", p, "owner", {"short_pitch": "word " * 151})
    add("w profile rename", "PATCH", p, "owner", {"name": f"{m} co coacme renamed",
                                                  "legal_name": f"{m} co Acme Pvt Ltd"}, mask=MASK)  # W4-COM-18
    add("w profile unknown field", "PATCH", p, "owner", {"mood": "sunny"}, mask=MASK)
    add("w profile edit big logo", "PATCH", p, "owner", {"logo": "https://cdn.parity.example/" + "a" * 2100},
        mask=MASK)  # W4-COM-12
    add("w profile edit bad logo", "PATCH", p, "owner", {"logo": "javascript:alert(1)"}, mask=MASK)  # W4-COM-28
