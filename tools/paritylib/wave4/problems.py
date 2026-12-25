"""Wave 4a, problem statements (`problem-statements`, discovery G #23-#41): learner, company and admin routes.

Read phase: the public list with every filter and sort, details of published (muLearn's and a verified company's),
draft, unpublished and unknown statements (anonymous and learners), counts, and the admin list, detail and
interactions. Every user and company the seed's statements name exists (`tools/parity_seed_fix.py`).

`setup_problems` adds, identically in both copies: the `Company` role (mu_parity has none, so every company route
would answer 403), granted to the owner of a verified company the read phase never used; statements of that company
(`c_*`), of another verified company (`other`), muLearn ones (`a_*`) and one of the pending company (`pend`,
W4-PRJ-8: Django shows it to learners); and interactions of four learners. Titles are `W4A<seed> ...`, so the rows
check (`ps`) and the seed's last request find every statement, interaction and notification the seed made.
"""

from __future__ import annotations

import urllib.parse

from ..core import sql
from .common import NEW, WHEN, adder, admin, at, both, drop_grants, fixed, grant, iso, learners, mark, shared

P = "/api/v1/dashboard/problem-statements/"
PENDING = "SELECT id FROM company WHERE status <> 'verified' ORDER BY id LIMIT 1"
ROLE = shared("role-company")
# key: (owner, status, deadline in days or None, interactions as (person, status))
STATEMENTS = {
    "c_draft": ("co", "Draft", 10, ()), "c_pub": ("co", "Published", 10, (("l1", "Trying"), ("l2", "Submitted"))),
    "c_unpub": ("co", "Unpublished", 10, ()), "c_past": ("co", "Published", -1, (("l3", "Submitted"),)),
    "c_del": ("co", "Draft", 10, ()), "other": ("other", "Published", 10, ()),
    "a_draft": (None, "Draft", 20, ()), "a_pub": (None, "Published", 20, (("l4", "Trying"),)),
    "a_del": (None, "Draft", None, ()), "pend": ("pend", "Published", 15, ()),
}


def problem_read_fixtures(db: str, seed: int) -> dict:
    def pick(query: str) -> str:
        rows = sql(db, query)
        return rows[min(seed - 1, len(rows) - 1)][0]
    reader, stranger = learners(db, "ps", seed, 2)
    # `took_ps` is a published statement others interacted with (the reader did not); `co_pub` a published
    # statement of a verified company.
    return {"reader": reader, "stranger": stranger, "admin": admin(db),
            "took_ps": pick("""SELECT DISTINCT p.id FROM problem_statement p JOIN problem_statement_interaction i
                               ON i.problem_statement_id = p.id WHERE p.status = 'Published' ORDER BY p.id"""),
            "pub": pick("SELECT id FROM problem_statement WHERE status = 'Published' AND source = 'mulearn' ORDER BY id"),
            "co_pub": pick("""SELECT p.id FROM problem_statement p JOIN company c ON c.id = p.company_id
                              WHERE p.status = 'Published' AND c.status = 'verified' AND c.deleted_at IS NULL
                              ORDER BY p.id"""),
            "draft": pick("SELECT id FROM problem_statement WHERE status = 'Draft' ORDER BY id"),
            "unpub": pick("SELECT id FROM problem_statement WHERE status = 'Unpublished' ORDER BY id"),
            "company_id": pick("SELECT company_id FROM problem_statement WHERE company_id IS NOT NULL ORDER BY id"),
            "community": pick("SELECT id FROM organization WHERE org_type = 'Community' ORDER BY id")}


def problem_read_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "ps:", P, fx, seed)
    nope = fixed(seed, "ps", "nope")
    for q in ("", "?perPage=3&pageIndex=2", "?source=company", "?source=mulearn", "?source=Company",
              "?source=community", "?category=" + urllib.parse.quote("AI / ML"), "?category=ai/ml", "?skill=python",
              "?skill=PYTHON", "?skill=" + urllib.parse.quote("UX research"), "?open_only=true", "?open_only=1",
              f"?company_id={fx['company_id']}", f"?community_id={fx['community']}", "?search=mulearn",
              "?search=speech", "?sortBy=deadline", "?sortBy=-title", "?sortBy=published_at", "?sortBy=bogus"):
        add(f"list{q}", "GET", q, "reader")
    add("list anon", "GET", "", None)
    for key in ("pub", "co_pub", "draft", "unpub", "took_ps"):
        add(f"detail {key}", "GET", f"{fx[key]}/", "reader")
    add("detail stranger", "GET", f"{fx['took_ps']}/", "stranger")
    add("detail anon", "GET", f"{fx['pub']}/", None)
    add("detail unknown", "GET", f"{nope}/", "reader")
    for who in ("reader", None):
        add(f"interaction {who}", "GET", f"{fx['took_ps']}/interaction/", who)
    add("interaction draft", "GET", f"{fx['draft']}/interaction/", "reader")
    add("counts", "GET", f"{fx['took_ps']}/interaction/counts/", "reader")
    add("counts unpublished", "GET", f"{fx['unpub']}/interaction/counts/", "reader")
    add("counts anon", "GET", f"{fx['pub']}/interaction/counts/", None)
    a = "admin/"
    for q in ("", "?perPage=4&pageIndex=2", "?status=Draft", "?status=draft", "?status=Unpublished",
              "?source=company", f"?company_id={fx['company_id']}", f"?community_id={fx['community']}",
              "?search=mulearn", "?search=test", "?category=sustainability", "?sortBy=title", "?sortBy=-deadline",
              "?sortBy=updated_at"):
        add(f"admin list{q}", "GET", a + q, "admin")
    for key in ("draft", "co_pub", "unpub"):
        add(f"admin detail {key}", "GET", f"{a}{fx[key]}/", "admin")
    add("admin detail unknown", "GET", f"{a}{nope}/", "admin")
    for q in ("", "?status=Trying", "?status=trying", "?status=Submitted", "?sortBy=name", "?sortBy=-submitted_at",
              "?search=a"):
        add(f"admin interactions{q}", "GET", f"{a}{fx['took_ps']}/interactions/{q}", "admin")
    add("admin list by learner", "GET", a, "reader")
    add("admin interactions by learner", "GET", f"{a}{fx['took_ps']}/interactions/", "reader")
    add("company list by learner", "GET", "company/", "reader")
    add("company list by admin", "GET", "company/", "admin")
    add("company detail by learner", "GET", f"company/{fx['pub']}/", "reader")
    return reqs


def problem_write_fixtures(db: str, seed: int) -> dict:
    people = learners(db, "ps", seed, 10)[2:]
    names = ("solver", "l1", "l2", "l3", "l4", "obo", "obo2", "outsider")
    cos = sql(db, """SELECT c.id, u.id, u.muid FROM company c JOIN user u ON u.id = c.company_user_id
                     WHERE c.status = 'verified' AND c.deleted_at IS NULL ORDER BY c.id DESC""")
    co, other = cos[seed - 1], cos[seed + 1]
    return {**dict(zip(names, people)), "admin": admin(db), "co": co[1:], "company": co[0], "other_co": other[0],
            "pending": sql(db, PENDING)[0][0],
            "community": sql(db, "SELECT id FROM organization WHERE org_type = 'Community' ORDER BY id")[seed][0],
            "ids": {k: fixed(seed, "ps", k) for k in STATEMENTS}}


def setup_problems(args, fx: dict, seed: int) -> None:
    a = fx["admin"][0]
    both(args, f"""INSERT IGNORE INTO role (id, title, description, updated_by, updated_at, created_by, created_at)
                   VALUES (%s, 'Company', 'parity: the role mu_parity lacks', %s, '{WHEN}', %s, '{WHEN}')""",
         ROLE, a, a)
    grant(args, seed, "ps", "co", fx["co"][0], "Company")
    company = {"co": fx["company"], "other": fx["other_co"], "pend": fx["pending"], None: None}
    for key, (owner, status, days, interactions) in STATEMENTS.items():
        sid, by = fx["ids"][key], fx["co"][0] if owner == "co" else a
        deadline = "NULL" if days is None else f"'{at(days=days)}'"
        published = f"'{at(days=-2)}', %s" if status != "Draft" else "NULL, NULL"
        cid = "NULL" if company[owner] is None else f"'{company[owner]}'"
        params = [sid, f"{mark(seed)} {key} statement", by, by] + ([by] if status != "Draft" else [])
        both(args, f"""INSERT INTO problem_statement (id, company_id, community_id, title, description, category, skills,
                       deadline, status, source, on_behalf_of, created_by, created_at, updated_by, updated_at,
                       published_at, published_by) VALUES (%s, {cid}, NULL, %s, 'A parity problem statement to solve.',
                       'Testing', '["Python", "Rust"]', {deadline}, '{status}', '{"mulearn" if owner is None else "company"}',
                       NULL, %s, '{at(days=-3)}', %s, '{at(days=-3)}', {published})""", *params)
        for person, state in interactions:
            url, when = ("'https://github.com/mulearn/solution'", f"'{at(hours=-1)}'") if state == "Submitted" \
                else ("NULL", "NULL")
            both(args, f"""INSERT INTO problem_statement_interaction (id, problem_statement_id, user_id, status,
                           submission_url, submitted_at, created_at, updated_at) VALUES (%s, %s, %s, '{state}', {url},
                           {when}, '{at(days=-1)}', '{at(days=-1)}')""",
                 fixed(seed, "ps", f"i-{key}-{person}"), sid, fx[person][0])


def problem_write_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "ps:", P, fx, seed, check=("ps",))
    t, i = mark(seed), fx["ids"]
    # Skills repeat in another case and carry spaces (both keep "Python" and "Rust"); none is blank, as DRF's
    # ListField(CharField) refuses a blank item and every create would be a 400 on both servers.
    good = {"title": f"{t} new statement", "description": "Build something useful for campuses.",
            "category": "Testing", "skills": ["Python", "python", " Rust "], "deadline": iso(days=30)}
    # Learners first, while c_pub is still published.
    for name, who, method, key, path, body in (
            ("try", "solver", "PUT", "c_pub", "interaction/", {}), ("try again", "solver", "PUT", "c_pub", "interaction/", {"status": "Trying"}),
            ("try as submitted", "solver", "PUT", "c_pub", "interaction/", {"status": "Submitted"}),
            ("mine", "solver", "GET", "c_pub", "interaction/", None), ("counts", "solver", "GET", "c_pub", "interaction/counts/", None),
            ("submit js", "solver", "PUT", "c_pub", "submission/", {"submission_url": "javascript:alert(1)"}),
            ("submit http", "solver", "PUT", "c_pub", "submission/", {"submission_url": "http://example.com/x"}),
            ("submit", "solver", "PUT", "c_pub", "submission/", {"submission_url": "https://github.com/w4a/solve"}),
            ("resubmit", "solver", "PUT", "c_pub", "submission/", {"submission_url": "https://gitlab.com/w4a/solve"}),
            ("withdraw", "solver", "DELETE", "c_pub", "submission/", None),
            ("withdraw again", "solver", "DELETE", "c_pub", "submission/", None),
            ("leave", "solver", "DELETE", "c_pub", "interaction/", None),
            ("leave again", "solver", "DELETE", "c_pub", "interaction/", None),
            ("try past", "solver", "PUT", "c_past", "interaction/", {}),
            ("submit past", "solver", "PUT", "c_past", "submission/", {"submission_url": "https://github.com/w4a/late"}),
            ("withdraw locked", "l3", "DELETE", "c_past", "submission/", None),
            ("leave locked", "l3", "DELETE", "c_past", "interaction/", None),
            ("try draft", "solver", "PUT", "c_draft", "interaction/", {}),
            ("detail pending company", "solver", "GET", "pend", "", None),
            ("try pending company", "solver", "PUT", "pend", "interaction/", {})):
        add(f"w learner {name}", method, f"{i[key]}/{path}", who, body, mask=NEW)
    add("w learner try unknown", "PUT", f"{fixed(seed, 'ps', 'nope')}/interaction/", "solver", {})
    c = "company/"
    add("w company list", "GET", c, "co", mask=NEW)
    add("w company list drafts", "GET", f"{c}?status=Draft", "co", mask=NEW)
    for name, body in (("", good), (" with company_id", {**good, "title": f"{t} sneaky", "company_id": fx["other_co"]}),
                       (" with muid", {**good, "title": f"{t} with muid", "muid": fx["obo"][1]}),
                       (" short title", {**good, "title": "W4A"}), (" short description", {**good, "description": "short"}),
                       (" past deadline", {**good, "deadline": iso(days=-1)}),
                       (" 16 skills", {**good, "skills": [f"s{n}" for n in range(16)]}), (" empty", {})):
        add(f"w company create{name}", "POST", c, "co", body, mask=NEW)
    for key in ("c_draft", "other", "a_draft"):
        add(f"w company detail {key}", "GET", f"{c}{i[key]}/", "co", mask=NEW)
    add("w company edit", "PATCH", f"{c}{i['c_draft']}/", "co",
        {"title": f"{t} c_draft edited", "skills": ["Go"], "deadline": None}, mask=NEW)
    add("w company edit past deadline", "PATCH", f"{c}{i['c_draft']}/", "co", {"deadline": iso(days=-2)})
    add("w company edit other", "PATCH", f"{c}{i['other']}/", "co", {"title": f"{t} hijacked"})
    add("w company interactions", "GET", f"{c}{i['c_pub']}/interactions/", "co", mask=NEW)
    add("w company interactions submitted", "GET", f"{c}{i['c_pub']}/interactions/?status=Submitted", "co", mask=NEW)
    for name, key, action in (("publish", "c_draft", "publish"), ("publish again", "c_draft", "publish"),
                              ("republish", "c_unpub", "publish"), ("unpublish", "c_pub", "unpublish"),
                              ("unpublish again", "c_pub", "unpublish"), ("unpublish past", "c_past", "unpublish"),
                              ("publish past", "c_past", "publish"), ("publish other", "other", "publish")):
        add(f"w company {name}", "POST", f"{c}{i[key]}/{action}/", "co", mask=NEW)
    add("w learner leave unpublished", "DELETE", f"{i['c_pub']}/interaction/", "l1")
    add("w learner detail unpublished", "GET", f"{i['c_pub']}/", "l2")
    add("w company delete", "DELETE", f"{c}{i['c_del']}/", "co")
    add("w company delete other", "DELETE", f"{c}{i['other']}/", "co")
    add("w company by learner", "POST", c, "outsider", good)
    a = "admin/"
    for name, body in (("", {**good, "title": f"{t} admin new"}),
                       (" for user", {**good, "title": f"{t} admin for user", "muid": fx["obo"][1]}),
                       (" for company", {**good, "title": f"{t} admin for company", "company_id": fx["company"]}),
                       (" for pending company", {**good, "title": f"{t} admin pending", "company_id": fx["pending"]}),
                       (" for community", {**good, "title": f"{t} admin community", "community_id": fx["community"]}),
                       (" for both", {**good, "title": f"{t} admin both", "company_id": fx["company"],
                                      "community_id": fx["community"]}),
                       (" unknown muid", {**good, "title": f"{t} admin ghost", "muid": "nobody@mulearn"}),
                       (" blank links", {**good, "title": f"{t} admin blank", "muid": "", "company_id": ""})):
        add(f"w admin create{name}", "POST", a, "admin", body, mask=NEW)
    for name, body in (("", {"title": f"{t} a_draft edited", "category": "Web"}),
                       (" assign company", {"company_id": fx["company"]}), (" mention", {"muid": fx["obo2"][1]}),
                       (" unlink company", {"company_id": None}), (" blank company", {"company_id": "", "muid": ""}),
                       (" community", {"community_id": fx["community"]}),
                       (" unknown community", {"community_id": fixed(seed, "ps", "nope")})):
        add(f"w admin edit{name}", "PATCH", f"{a}{i['a_draft']}/", "admin", body, mask=NEW)
    add("w admin edit company statement", "PATCH", f"{a}{i['c_unpub']}/", "admin", {"category": "Admin edit"}, mask=NEW)
    add("w admin detail company statement", "GET", f"{a}{i['c_unpub']}/", "admin", mask=NEW)
    for name, key, action in (("publish", "a_draft", "publish"), ("unpublish", "a_pub", "unpublish"),
                              ("publish no deadline", "a_del", "publish")):
        add(f"w admin {name}", "POST", f"{a}{i[key]}/{action}/", "admin", mask=NEW)
    add("w admin interactions", "GET", f"{a}{i['a_pub']}/interactions/", "admin", mask=NEW)
    add("w admin remove interaction", "DELETE", f"{a}{i['a_pub']}/interactions/{fx['l4'][0]}/", "admin")
    add("w admin remove interaction again", "DELETE", f"{a}{i['a_pub']}/interactions/{fx['l4'][0]}/", "admin")
    add("w admin delete", "DELETE", f"{a}{i['a_del']}/", "admin")
    add("w admin delete unknown", "DELETE", f"{a}{fixed(seed, 'ps', 'nope')}/", "admin")
    add("w admin list", "GET", f"{a}?search={t}", "admin", mask=NEW)
    reqs[-1]["after"] = lambda args: forget_problems(args, seed)
    return reqs


TAGGED = "SELECT id FROM problem_statement WHERE title LIKE %s"


def forget_problems(args, seed: int) -> None:
    like = f"{mark(seed)} %"
    for db in (args.dj_db, args.rs_db):
        sql(db, f"DELETE FROM problem_statement_interaction WHERE problem_statement_id IN ({TAGGED})", like)
        sql(db, "DELETE FROM notification WHERE title LIKE '%problem statement%' AND description LIKE %s",
            f'%"{like}"%')
        sql(db, "DELETE FROM problem_statement WHERE title LIKE %s", like)
    drop_grants(args, seed, "ps", ("co",))
    both(args, "DELETE FROM role WHERE id = %s AND NOT EXISTS (SELECT 1 FROM user_role_link WHERE role_id = %s)",
         ROLE, ROLE)


ROWS = """SELECT 'ps', p.title, CONCAT_WS('|', IFNULL(p.company_id, '-'), IFNULL(p.community_id, '-'), p.category,
                 p.skills, IFNULL(LEFT(CAST(p.deadline AS CHAR), 19), '-'), p.status, p.source,
                 IFNULL(p.on_behalf_of, '-'), p.created_by, p.updated_by, IFNULL(p.published_by, '-'),
                 p.published_at IS NULL)
          FROM problem_statement p WHERE p.title LIKE '{like}'
          UNION ALL SELECT 'psi', p.title, CONCAT_WS('|', i.user_id, i.status, IFNULL(i.submission_url, '-'),
                 i.submitted_at IS NULL)
          FROM problem_statement_interaction i JOIN problem_statement p ON p.id = i.problem_statement_id
          WHERE p.title LIKE '{like}'
          UNION ALL SELECT 'nt', n.user_id, CONCAT_WS('|', n.title, n.description, IFNULL(n.created_by, '-'))
          FROM notification n WHERE n.title LIKE '%problem statement%' AND n.description LIKE '%"{like}"%'
          ORDER BY 1, 2, 3"""


def problem_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    return sql(db, ROWS.format(like=f"{mark(meta['seed'])} %"))
