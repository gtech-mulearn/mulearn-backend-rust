"""Wave 4c, role grants (`rg:`), the write phase on `role_grants.setup_rg`'s rows: single grants and revokes
(`user-role/`) of the plain role, Intern (onboarding into team T), Intern Lead (a promotion and a new Lead), Mentor
(IG, campus and company tiers) and Company (the company, its organisation and the member link); bulk grants
(`bulk-assign/<role>/`) with per-user results for Intern and Intern Lead and the refusals for Mentor and Company;
the XLSX import (`bulk-assign-excel/`, the workbook built here); and the template after the setup. Each kind of
refusal is sent once: a stranger, the caller's own roles, unknown users, roles and teams, an inactive team, missing
fields. Every request checks `rg`; the last one removes what the seed made.
"""

from __future__ import annotations

from .c_common import adder, chain, mark, multipart, nth, workbook
from .role_grants import R, forget_rg, rg_dates

XLSX = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"


def rg_write_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "rg:", R, fx, seed, check=("rg",))
    m, ro, t, o, ig, nope = mark(seed), fx["roles"], fx["team"], fx["orgs"], fx["ig"], fx["nope"]
    uid = lambda k: fx[k][0]  # noqa: E731
    dates = rg_dates()
    one = lambda who, title, **kw: {"user_id": uid(who), "role_id": ro[title], **kw}  # noqa: E731
    # user-role/ POST
    add("w grant plain", "POST", "user-role/", "admin", one("p1", "Plain"))
    add("w grant plain again", "POST", "user-role/", "admin", one("p1", "Plain"))
    add("w grant own role", "POST", "user-role/", "admin", {"user_id": fx["admin"][0], "role_id": ro["Plain"]})
    add("w grant unknown user", "POST", "user-role/", "admin", {"user_id": nope, "role_id": ro["Plain"]})
    add("w grant unknown role", "POST", "user-role/", "admin", {"user_id": uid("p2"), "role_id": nope})
    add("w grant no role", "POST", "user-role/", "admin", {"user_id": uid("p2")})
    add("w grant by stranger", "POST", "user-role/", "stranger", one("p2", "Plain"))
    add("w grant anon", "POST", "user-role/", None, one("p2", "Plain"))
    add("w grant intern", "POST", "user-role/", "admin", one("i1", "Intern", team_id=t["t"], **dates))
    add("w grant intern no team", "POST", "user-role/", "admin", one("i2", "Intern"))
    add("w grant intern inactive team", "POST", "user-role/", "admin", one("i2", "Intern", team_id=t["x"], **dates))
    add("w grant intern unknown team", "POST", "user-role/", "admin", one("i2", "Intern", team_id=nope, **dates))
    add("w grant intern no dates", "POST", "user-role/", "admin", one("i2", "Intern", team_id=t["t"]))
    add("w grant lead promote", "POST", "user-role/", "admin", one("i_old", "Intern Lead", team_id=t["t"]))
    add("w grant lead new", "POST", "user-role/", "admin", one("l1", "Intern Lead", team_id=t["t"], **dates))
    add("w grant mentor ig", "POST", "user-role/", "admin", one("m_ig", "Mentor", mentor_tier="IG_MENTOR", ig_ids=[ig]))
    add("w grant mentor ig no igs", "POST", "user-role/", "admin", one("m_bad", "Mentor", mentor_tier="IG_MENTOR"))
    add("w grant mentor unknown ig", "POST", "user-role/", "admin",
        one("m_bad", "Mentor", mentor_tier="IG_MENTOR", ig_ids=[nope]))
    add("w grant mentor no tier", "POST", "user-role/", "admin", one("m_bad", "Mentor"))
    add("w grant mentor bad tier", "POST", "user-role/", "admin", one("m_bad", "Mentor", mentor_tier="GURU"))
    add("w grant mentor campus", "POST", "user-role/", "admin",
        one("m_campus", "Mentor", mentor_tier="CAMPUS_MENTOR", org_id=o["col"]))
    add("w grant mentor company", "POST", "user-role/", "admin",
        one("m_co", "Mentor", mentor_tier="COMPANY_MENTOR", org_id=o["co"]))
    add("w grant mentor wrong org", "POST", "user-role/", "admin",
        one("m_bad", "Mentor", mentor_tier="CAMPUS_MENTOR", org_id=o["co"]))
    add("w grant mentor no org", "POST", "user-role/", "admin", one("m_bad", "Mentor", mentor_tier="COMPANY_MENTOR"))
    add("w grant mentor again", "POST", "user-role/", "admin", one("m_ig", "Mentor", mentor_tier="IG_MENTOR",
                                                                     ig_ids=[ig]))
    name = f"{m} rg {nth(('Acme', 'Globex'), seed)}"
    add("w grant company", "POST", "user-role/", "admin",
        one("c_new", "Company", company_name=name, company_description=f"{m} builds parity tools"))
    add("w grant company no description", "POST", "user-role/", "admin", one("p2", "Company", company_name=name))
    add("w grant company again", "POST", "user-role/", "admin",
        one("c_old", "Company", company_name=f"{m} rg old", company_description=f"{m} again"))
    # user-role/ DELETE
    two = lambda who, title: {"user_id": uid(who), "role_id": ro[title]}  # noqa: E731
    add("w revoke plain", "DELETE", "user-role/", "admin", two("p3", "Plain"))
    add("w revoke plain again", "DELETE", "user-role/", "admin", two("p3", "Plain"))
    add("w revoke intern", "DELETE", "user-role/", "admin", two("i_old", "Intern"))
    add("w revoke lead", "DELETE", "user-role/", "admin", two("l1", "Intern Lead"))
    add("w revoke mentor", "DELETE", "user-role/", "admin", two("m_old", "Mentor"))
    add("w revoke company", "DELETE", "user-role/", "admin", two("c_old", "Company"))
    add("w revoke own", "DELETE", "user-role/", "admin", {"user_id": fx["admin"][0], "role_id": ro["Admins"]})
    add("w revoke not held", "DELETE", "user-role/", "admin", two("p1", "Mentor"))
    add("w revoke no body", "DELETE", "user-role/", "admin", {})
    add("w revoke by stranger", "DELETE", "user-role/", "stranger", two("p1", "Plain"))
    # bulk-assign/<role>/ POST
    b = lambda title: f"bulk-assign/{ro[title]}/"  # noqa: E731
    add("w bulk plain", "POST", b("Plain"), "admin", {"users": [uid("b1"), uid("b2")]})
    add("w bulk plain unknown user", "POST", b("Plain"), "admin", {"users": [uid("b3"), nope]})
    add("w bulk plain self", "POST", b("Plain"), "admin", {"users": [fx["admin"][0], uid("b3")]})
    add("w bulk plain not a list", "POST", b("Plain"), "admin", {"users": uid("b3")})
    add("w bulk intern", "POST", b("Intern"), "admin",
        {"users": [uid("b3"), uid("i1"), nope], "team_id": t["t"], **dates})
    add("w bulk intern no team", "POST", b("Intern"), "admin", {"users": [uid("x1")]})
    add("w bulk intern inactive team", "POST", b("Intern"), "admin", {"users": [uid("x1")], "team_id": t["x"], **dates})
    add("w bulk intern empty", "POST", b("Intern"), "admin", {"users": [], "team_id": t["t"], **dates})
    add("w bulk intern self", "POST", b("Intern"), "admin", {"users": [fx["admin"][0]], "team_id": t["t"], **dates})
    add("w bulk lead promote", "POST", b("Intern Lead"), "admin", {"users": [uid("b3")], "team_id": t["t"]})
    add("w bulk mentor", "POST", b("Mentor"), "admin", {"users": [uid("x1")]})
    add("w bulk company", "POST", b("Company"), "admin", {"users": [uid("x1")]})
    add("w bulk unknown role", "POST", f"bulk-assign/{nope}/", "admin", {"users": [uid("x1")]})
    add("w bulk by stranger", "POST", b("Plain"), "stranger", {"users": [uid("x1")]})
    add("w bulk list after", "PUT", f"{b('Plain')}?search={fx['b1'][1]}", "admin", {})
    add("w bulk list intern after", "PUT", f"{b('Intern')}?search={fx['b3'][1]}", "admin", {})
    # bulk-assign-excel/
    head, plain, code = ["muid", "role", "team", "join_date", "end_date"], fx["plain_title"], fx["code"]
    book = lambda rows, h=head: multipart({}, {"user_roles_list": ("roles.xlsx", XLSX, workbook([h, *rows]))})  # noqa: E731
    muid = lambda k: fx[k][1]  # noqa: E731
    add("w excel", "POST", "bulk-assign-excel/", "admin", **book([
        [muid("x1"), plain], [muid("x2"), "Intern", code["t"], dates["join_date"], dates["end_date"]],
        [muid("x3"), "Intern"], [muid("x3"), "Intern Lead", code["x"]], ["nobody-w4c@mulearn", plain],
        [muid("x1"), "No Such Role"], [muid("x1"), plain], [fx["admin"][1], plain], [muid("b1"), plain],
        [muid("x2"), "Mentor"]]))
    add("w excel lead", "POST", "bulk-assign-excel/", "admin",
        **book([[muid("x2"), "Intern Lead", code["t"].lower()]]))
    add("w excel missing role column", "POST", "bulk-assign-excel/", "admin",
        **book([[muid("x1"), code["t"]]], ["muid", "team"]))
    add("w excel empty", "POST", "bulk-assign-excel/", "admin",
        **multipart({}, {"user_roles_list": ("roles.xlsx", XLSX, workbook([]))}))
    add("w excel no file", "POST", "bulk-assign-excel/", "admin", **multipart({"note": "none"}, {}))
    add("w excel by stranger", "POST", "bulk-assign-excel/", "stranger", **book([[muid("x1"), plain]]))
    add("w template after", "GET", "base-template/", "admin")
    add("w template by stranger", "GET", "base-template/", "stranger")
    reqs[-1]["after"] = chain(reqs[-1].get("after"), lambda args: forget_rg(args, fx, seed))
    return reqs
