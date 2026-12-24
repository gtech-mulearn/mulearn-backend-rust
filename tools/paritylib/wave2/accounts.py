"""Wave 2 accounts cases (`crates/accounts`): the signup form's reference lists and its place search
(reads), and the onboarding writes (chosen domains and end goals, organisation requests, the Discord link).

Every seed's reads run on fresh copies before any write, so neither Django's ten-minute Redis copies of the
lists nor Rust's 60-second ones can disagree with the rows; the POST lists change nothing and run there too.
The writes take two active users with no domains, end goals or organisation requests, from the end of the
user table (the user cases pick from its start): `writer` for the cases both servers make alike, `refused`
for those that leave an intended difference, which run last. connect-discord is sent only where both
servers answer before Django's call to the real Discord.
"""

from __future__ import annotations

import urllib.parse

from ..core import mint, placeholders, sql
from .signup import signup_fixtures

A = "/api/v1/register"
NOWHERE = "zz-nowhere"
# (case, path) of the GET lists; the dashboard sends the department list a query it ignores.
GET_LISTS = (("roles", "role/list/"), ("colleges", "colleges/"), ("departments", "department/list/?search=&perPage=20"),
             ("companies", "company/list/"), ("countries", "country/list/"), ("communities", "community/list/"),
             ("aois", "area-of-interest/list/"))


def account_fixtures(db: str, seed: int) -> dict:
    def most(org_type: str) -> str:
        return sql(db, """SELECT district_id FROM organization WHERE org_type = %s AND district_id IS NOT NULL
                          GROUP BY district_id ORDER BY COUNT(*) DESC, district_id LIMIT 1""", org_type)[0][0]

    district, state, country = sql(db, f"""SELECT d.name, s.name, c.name FROM district d JOIN zone z ON z.id = d.zone_id
                                             JOIN state s ON s.id = z.state_id JOIN country c ON c.id = s.country_id
                                           ORDER BY d.id LIMIT 1 OFFSET {seed}""")[0]
    title = sql(db, f"SELECT title FROM organization WHERE org_type = 'College' ORDER BY id LIMIT 1 OFFSET {seed}")[0][0]
    return {
        "country": sql(db, "SELECT country_id FROM state ORDER BY id LIMIT 1")[0][0],
        "state": sql(db, """SELECT z.state_id FROM district d JOIN zone z ON z.id = d.zone_id
                            GROUP BY z.state_id ORDER BY COUNT(*) DESC, z.state_id LIMIT 1""")[0][0],
        "school_district": most("School"), "college_district": most("College"),
        # A word of a college's title, cut short: a typeahead search.
        "fragment": max(title.split(), key=len)[:4],
        "district": district, "state_name": state, "country_name": country,
        "writers": writer_fixtures(db, seed),
        "signup": signup_fixtures(db, seed),
    }


def place(q: str) -> str:
    return f"{A}/location/?" + urllib.parse.urlencode({"q": q})


def account_reads(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []

    def add(name, path, method="GET", **kw):
        reqs.append({"name": f"a:{name}", "method": method, "path": path if path.startswith("/") else f"{A}/{path}",
                     "token": None, "meta": {"seed": seed}, **kw})

    def post(name, path, body, **kw):
        add(name, path, "POST", body=body, **kw)

    for name, path in GET_LISTS:
        add(name, path)
    add("roles-bad-token", "role/list/", token="not-a-token")
    post("roles-post", "role/list/", {})
    for name, path, field, parent in (("states", "state/list/", "country", fx["country"]),
                                      ("districts", "district/list/", "state", fx["state"]),
                                      ("schools", "schools/list/", "district", fx["school_district"])):
        post(name, path, {field: parent})
        post(f"{name}-form", path, {field: parent}, form=True)
        post(f"{name}-no-parent", path, {})
        post(f"{name}-null-parent", path, {field: None})
        post(f"{name}-unknown-parent", path, {field: 7})
        post(f"{name}-list-body", path, [parent])
    district = fx["college_district"]
    post("college-district", "college/list/", {"district": district})
    post("college-district-search", "college/list/", {"district": district, "search": f" {fx['fragment'][:1]} "})
    post("college-search", "college/list/", {"search": fx["fragment"]})
    post("college-search-form", "college/list/", {"search": fx["fragment"].lower()}, form=True)
    post("college-all", "college/list/", {})
    post("college-blank", "college/list/", {"district": "", "search": ""})
    post("college-search-list", "college/list/", {"search": ["x"]})
    post("college-search-number", "college/list/", {"search": 5})
    post("college-list-body", "college/list/", [district])
    for name, q in (("district", fx["district"]), ("state", fx["state_name"]), ("country", fx["country_name"].lower()),
                    ("terms", f"{fx['district']}, {NOWHERE}"), ("nowhere", NOWHERE),
                    ("empty-term", f"{fx['district']},,{NOWHERE}"), ("blank", " , "),
                    ("six-terms", ",".join([NOWHERE] * 5 + [fx["state_name"]]))):
        add(f"location-{name}", place(q), meta={"seed": seed, "q": q})
    add("location-empty", place(""))
    add("location-missing", f"{A}/location/")
    return reqs


ACTIVE = "u.suspended_at IS NULL AND u.suspended_by IS NULL"
FRESH = f"""{ACTIVE}
    AND NOT EXISTS (SELECT 1 FROM user_domains d WHERE d.user_id = u.id)
    AND NOT EXISTS (SELECT 1 FROM user_endgoals g WHERE g.user_id = u.id)
    AND NOT EXISTS (SELECT 1 FROM unverified_organization o WHERE o.created_by = u.id)"""


def writer_fixtures(db: str, seed: int) -> dict:
    two = sql(db, f"SELECT u.id, u.muid FROM user u WHERE {FRESH} ORDER BY u.id DESC LIMIT 2 OFFSET {2 * (seed - 1)}")
    return {"writer": two[0], "refused": two[1], "dept": sql(db, "SELECT id FROM department ORDER BY id LIMIT 1")[0][0]}


WRITE_CHECKS = {
    "a_domains": "SELECT user_id, domain_name FROM user_domains WHERE user_id IN ({ids}) ORDER BY 1, 2",
    "a_goals": "SELECT user_id, endgoal_name FROM user_endgoals WHERE user_id IN ({ids}) ORDER BY 1, 2",
    "a_orgs": """SELECT created_by, title, org_type, IFNULL(graduation_year, '-'), IFNULL(department_id, '-'),
                        IFNULL(verified, '-') FROM unverified_organization WHERE created_by IN ({ids}) ORDER BY 1, 2, 3""",
}


def writer_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    ids = [meta["writers"]["writer"][0], meta["writers"]["refused"][0]]
    return sql(db, WRITE_CHECKS[check].format(ids=placeholders(len(ids))), *ids)


def account_writes(fx: dict, seed: int) -> list[dict]:
    w = fx["writers"]
    tok = {k: mint(*w[k]) for k in ("writer", "refused")}
    reqs: list[dict] = []

    def add(name, method, path, who="writer", body=None, **kw):
        sent = {} if body is None else {"body": body}
        reqs.append({"name": f"a:w-{name}", "method": method, "path": f"{A}/{path}", "token": tok.get(who),
                     "meta": {"seed": seed, "writers": w}, "check": tuple(WRITE_CHECKS), **sent, **kw})

    add("domains-anon", "POST", "select-domains/", who=None, body={"domains": ["AI"]})
    add("domains-set", "POST", "select-domains/", body={"domains": ["AI", "Web"]})
    add("domains-replace", "POST", "select-domains/", body={"domains": ["Data"]})
    for name, body in (("empty", {"domains": []}), ("missing", {}), ("text", {"domains": "AI"})):
        add(f"domains-{name}", "POST", "select-domains/", body=body)
    add("domains-form", "POST", "select-domains/", body={"domains": ["AI", "Web"]}, form=True)
    add("domains-list-body", "POST", "select-domains/", body=["AI"])
    add("endgoals-set", "POST", "select-endgoals/", body={"endgoals": ["Job", "Startup"]})
    add("endgoals-empty", "POST", "select-endgoals/", body={"endgoals": []})
    add("org-anon", "POST", "organization/create/", who=None, body={"title": "x", "org_type": "College"})
    add("org-missing", "POST", "organization/create/", body={})
    add("org-bad", "POST", "organization/create/",
        body={"title": " ", "org_type": "University", "graduation_year": "soon", "department": "nope"})
    add("org-create", "POST", "organization/create/",
        body={"title": f"W2R Parity College {seed}", "org_type": "College", "graduation_year": 2027,
              "department": w["dept"]})
    add("org-form", "POST", "organization/create/", form=True,
        body={"title": f"W2R Parity School {seed}", "org_type": "School", "graduation_year": "", "department": ""})
    add("discord-anon", "GET", "connect-discord/?code=x", who=None)
    add("discord-no-code", "GET", "connect-discord/")
    add("discord-start", "GET", "connect-discord/start/")
    # Email verification (new in Rust; none of these mails a code).
    for name, method, path, who, body in (
            ("ev-status", "GET", "/api/v1/email-verification/status/", "writer", None),
            ("ev-status-anon", "GET", "/api/v1/email-verification/status/", None, None),
            ("ev-send-invalid", "POST", f"{A}/email-code/", None, {"email": "not-an-email"}),
            ("ev-verify-none", "POST", f"{A}/email-code/verify/", None,
             {"email": f"parity-nobody-{seed}@example.test", "code": "123456"}),
            ("ev-confirm-none", "POST", "/api/v1/email-verification/verify/confirm/", "writer", {"code": "123456"})):
        sent = {} if body is None else {"body": body}
        reqs.append({"name": f"a:w-{name}", "method": method, "path": path, "token": tok.get(who),
                     "meta": {"seed": seed, "writers": w}, "check": tuple(WRITE_CHECKS), **sent})
    # Last, on `refused`: each leaves an intended difference.
    add("domains-dedupe", "POST", "select-domains/", who="refused", body={"domains": [" Web ", "web", "AI", "", 5]})
    add("domains-long", "POST", "select-domains/", who="refused", body={"domains": ["x" * 101]})
    add("domains-eleven", "POST", "select-domains/", who="refused", body={"domains": [f"d{i}" for i in range(11)]})
    add("org-big-year", "POST", "organization/create/", who="refused",
        body={"title": "W2R Big Year", "org_type": "School", "graduation_year": 3_000_000_000})
    return reqs
