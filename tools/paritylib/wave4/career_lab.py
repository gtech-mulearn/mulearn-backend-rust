"""Wave 4b `cl:`: the career lab (discovery E §3.13, ops #84-#90) under `/api/v1/dashboard/career-lab/`: hiring posts
for Admins and Associates (list with every `_apply_filters` filter, create, detail, partial PUT, hard delete, the CSV
export and the CSV import).

Reads use the seed's hiring rows, the Admin, a seed Associate and a learner. `setup_cl` grants Associate to a learner
the read phase never used and adds three hiring posts (`W4B<seed> cl ...` organisations, fixed ids): one to edit, one
to delete and one left as it is, which the write-phase export reads. Imports send small CSV files built here: one
good and one bad row; an exported-format file (its system columns are ignored); a file that is not UTF-8; and a
2001-row file (W4-CAR-3: Rust caps an import at 2000 rows; its row check counts the posts per organisation, as the
full diff would hold every row). The last request removes the seed's posts and the grant.
"""

from __future__ import annotations

from ..core import sql
from .b_common import NEW, WHEN, adder, admin, chain, fixed, forget, insert, mark, multipart, nth, people, role

CL = "/api/v1/dashboard/career-lab/"
COLUMNS = ("posted_date", "role", "organization", "title", "location", "lastdate", "applylink", "jdlink", "duration",
           "remuneration", "vacancies", "extracontent")
POSTS = {"edit": "2027-02-01", "gone": "2027-02-02", "keep": "2026-11-30"}  # key -> lastdate


def cl_read_fixtures(db: str, seed: int) -> dict:
    rows = sql(db, """SELECT id, organization, role, COALESCE(location, ''), COALESCE(duration, ''),
                      COALESCE(title, '') FROM hiring WHERE duration IS NOT NULL AND title IS NOT NULL ORDER BY id""")
    pick = nth(rows, seed)
    assoc = sql(db, """SELECT u.id, u.muid FROM user_role_link rl JOIN role r ON r.id = rl.role_id
                       JOIN user u ON u.id = rl.user_id WHERE r.title = 'Associate' AND rl.verified = 1
                       AND rl.is_active = 1 ORDER BY u.id""")
    return {"admin": admin(db), "associate": nth(assoc, seed), "learner": people(db, "cl", seed, 1)[0],
            "hiring": pick[0], "organization": pick[1], "role": pick[2], "location": pick[3], "duration": pick[4],
            "title": pick[5].split(":")[0]}


def cl_read_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "cl:", CL, fx, seed)
    h = "hiring/"
    add("r list anon", "GET", h)
    for who in ("learner", "admin", "associate"):
        add(f"r list {who}", "GET", h, who)
    queries = {"page 2": "perPage=10&pageIndex=2", "search": f"search={fx['role'].split()[0]}",
               "sort lastdate": "sortBy=lastdate", "sort organization": "sortBy=-organization&perPage=5",
               "ongoing": "status=ongoing", "previous": "status=previous&sortBy=-lastdate", "all": "status=all",
               "organization": f"organization={fx['organization']}", "role": f"role={fx['role']}",
               "location": f"location={fx['location']}", "duration": f"duration={fx['duration']}",
               "title": f"title={fx['title']}", "vacancies": f"min_vacancies={seed}&max_vacancies={seed + 5}",
               "bad vacancies": "min_vacancies=many&max_vacancies=x",
               "lastdate range": "lastdate_from=2026-09-01&lastdate_to=2026-12-31",
               "posted range": "posted_date_from=2026-08-01&posted_date_to=2026-10-31",
               "bad dates": "lastdate_from=31-12-2026&posted_date_to=soon",
               "combined": f"status=previous&organization={fx['organization']}&sortBy=posted_date&perPage=3"}
    for name, q in queries.items():
        add(f"r list {name}", "GET", f"{h}?{q}", "associate" if name in ("search", "ongoing") else "admin")
    d = f"{h}{fx['hiring']}/"
    for name, path, who in (("detail", d, "admin"), ("detail associate", d, "associate"),
                            ("detail learner", d, "learner"), ("detail anon", d, None),
                            ("detail unknown", f"{h}{fixed(seed, 'cl', 'no-post')}/", "admin")):
        add(f"r {name}", "GET", path, who)
    c = f"{h}csv/"
    add("r csv", "GET", c, "admin")  # W4-CAR-1: unbounded today
    add("r csv filtered", "GET", f"{c}?status=ongoing&organization=Company", "associate")
    for who in ("learner", None):
        add(f"r csv {who or 'anon'}", "GET", c, who)
    return reqs


def cl_write_fixtures(db: str, seed: int) -> dict:
    p = people(db, "cl", seed, 3)
    return {"admin": admin(db), "assoc": p[1], "learner": p[2],
            "ids": {k: fixed(seed, "cl", f"post-{k}") for k in POSTS}, "role": fixed(seed, "cl", "role-assoc")}


def setup_cl(args, fx: dict, seed: int) -> None:
    role(args, seed, "cl", "assoc", fx["assoc"][0], "Associate")
    by = fx["admin"][0]
    for key, last in POSTS.items():
        insert(args, "hiring", {"id": fx["ids"][key], "posted_date": "2026-11-01", "role": f"{mark(seed)} cl {key} role",
                                "organization": f"{mark(seed)} cl {key} org", "title": f"{mark(seed)} cl {key} post",
                                "location": "Kochi", "lastdate": last, "applylink": "https://jobs.parity.example/apply",
                                "jdlink": "https://jobs.parity.example/jd", "duration": "3 months",
                                "remuneration": "10000/month", "vacancies": 2, "extracontent": "Parity posting.",
                                "created_by_id": by, "updated_by_id": by, "created_at": WHEN, "updated_at": WHEN})


def csv_file(rows: list[dict], header: tuple = COLUMNS) -> bytes:
    lines = [",".join(header)] + [",".join(str(r.get(c, "")) for c in header) for r in rows]
    return ("\r\n".join(lines) + "\r\n").encode()


def upload(data: bytes, name: str = "hiring.csv") -> dict:
    return multipart({}, {"file": (name, "text/csv", data)})


def cl_write_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "cl:", CL, fx, seed, check=("cl",))
    h, m, ids = "hiring/", mark(seed), fx["ids"]
    post = {"posted_date": "2026-12-01", "role": f"{m} cl made role", "organization": f"{m} cl made org",
            "title": f"{m} cl made post", "location": "Remote", "lastdate": "2027-03-01",
            "applylink": "https://jobs.parity.example/apply/1", "jdlink": "https://jobs.parity.example/jd/1",
            "duration": "6 months", "remuneration": "15000/month", "vacancies": 3, "extracontent": "Made by parity."}
    add("w create learner", "POST", h, "learner", post)
    add("w create", "POST", h, "admin", post, mask=NEW)
    add("w create associate", "POST", h, "assoc", {"role": f"{m} cl assoc role", "organization": f"{m} cl assoc org",
                                                   "lastdate": "2027-03-02"}, mask=NEW)
    add("w create missing role", "POST", h, "admin", {"organization": f"{m} cl missing org", "lastdate": "2027-03-03"})
    add("w create bad link", "POST", h, "admin", {**post, "role": f"{m} cl bad link", "applylink": "not a link"})
    add("w create bad date", "POST", h, "admin", {**post, "role": f"{m} cl bad date", "lastdate": "tomorrow"})
    add("w create bad vacancies", "POST", h, "assoc", {**post, "role": f"{m} cl bad vacancies", "vacancies": -2})
    add("w detail", "GET", f"{h}{ids['keep']}/", "assoc")
    e = f"{h}{ids['edit']}/"
    add("w put learner", "PUT", e, "learner", {"title": f"{m} cl learner edit"})
    add("w put", "PUT", e, "admin", {"title": f"{m} cl edit post edited", "vacancies": 5}, mask=NEW)
    add("w put associate", "PUT", e, "assoc", {"location": "Thrissur", "duration": "1 month"}, mask=NEW)
    add("w put bad", "PUT", e, "admin", {"vacancies": -1, "jdlink": "nope"})
    add("w put unknown", "PUT", f"{h}{fixed(seed, 'cl', 'no-post')}/", "admin", {"title": "nothing"})
    g = f"{h}{ids['gone']}/"
    add("w delete learner", "DELETE", g, "learner")
    add("w delete", "DELETE", g, "assoc")
    add("w delete again", "DELETE", g, "admin")
    add("w detail deleted", "GET", g, "admin")
    add("w csv export", "GET", f"{h}csv/?organization={m} cl keep", "admin")
    c = f"{h}csv/"
    good = {"posted_date": "2026-12-02", "role": f"{m} cl imported role", "organization": f"{m} cl imported org",
            "title": f"{m} cl imported post", "location": "Kozhikode", "lastdate": "2027-04-01",
            "applylink": "https://jobs.parity.example/apply/2", "duration": "2 months", "vacancies": 1}
    bad = {"role": f"{m} cl imported bad", "organization": f"{m} cl imported org", "lastdate": "someday",
           "applylink": "not a link"}
    add("w import", "POST", c, "admin", **upload(csv_file([good, bad])))
    exported = ("id", "created_by", "created_at", "updated_by", "updated_at") + COLUMNS
    again = {**good, "id": fixed(seed, "cl", "exported"), "created_by": "someone", "created_at": WHEN,
             "role": f"{m} cl re-imported role"}
    add("w import exported", "POST", c, "assoc", **upload(csv_file([again], exported)))
    add("w import no file", "POST", c, "admin", **multipart({"note": "no file"}, {}))
    add("w import not utf8", "POST", c, "admin", **upload(b"role,organization,lastdate\r\n\xff\xfe\xfa,x,2027-01-01\r\n"))
    add("w import learner", "POST", c, "learner", **upload(csv_file([good])))
    add("w csv export imported", "GET", f"{c}?organization={m} cl imported", "assoc")
    many = [{**good, "role": f"{m} cl bulk {n}", "organization": f"{m} cl bulk org"} for n in range(2001)]
    add("w import 2001 rows", "POST", c, "admin", **upload(csv_file(many)))  # W4-CAR-3
    reqs[-1]["meta"]["rows"] = "count"
    reqs[-1]["after"] = chain(reqs[-1].get("after"), lambda args: forget_cl(args, fx, seed))
    return reqs


ROWS = """SELECT role, organization, COALESCE(title, '-'), COALESCE(location, '-'), lastdate,
          COALESCE(posted_date, '-'), CONCAT_WS(' ', COALESCE(applylink, '-'), COALESCE(jdlink, '-')),
          CONCAT_WS('/', COALESCE(duration, '-'), COALESCE(remuneration, '-'), COALESCE(vacancies, '-')),
          LEFT(COALESCE(extracontent, '-'), 40), COALESCE(created_by_id, '-'), COALESCE(updated_by_id, '-')
          FROM hiring WHERE organization LIKE '{mark} cl %' ORDER BY 2, 1, 3"""


COUNTS = "SELECT organization, COUNT(*) FROM hiring WHERE organization LIKE '{mark} cl %' GROUP BY 1 ORDER BY 1"


def cl_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    """The seed's posts, or (a request with `meta["rows"] == "count"`) their number per organisation."""
    return sql(db, (COUNTS if meta.get("rows") == "count" else ROWS).format(mark=mark(meta["seed"])))


def forget_cl(args, fx: dict, seed: int) -> None:
    forget(args, f"DELETE FROM hiring WHERE organization LIKE '{mark(seed)} cl %'",
           f"DELETE FROM user_role_link WHERE id = '{fx['role']}'")
