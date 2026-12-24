"""Wave 2 accounts cases (`crates/accounts`): the signup form's reference lists and its place search.

All are reads: every seed's reads run on fresh copies before any write, so neither Django's ten-minute
Redis copies of the lists nor Rust's 60-second ones can disagree with the rows. The POST lists change
nothing and run in the read phase too.
"""

from __future__ import annotations

import urllib.parse

from ..core import sql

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
