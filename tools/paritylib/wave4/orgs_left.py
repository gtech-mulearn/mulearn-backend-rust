"""Wave 4b `og:`: the organisation leftovers of wave 3 (discovery A #23-#29 and the partner lists): the merge preview
and merge, the transfer, the import and its template, the partner institute lists under `protected/organisation/`,
the karma routes and every method and path pair Django always failed on (W3-ORG-1, -2), and the uncalled aliases
(affiliation and department twins, `institutes/edit|delete/` twins). Write requests are in `orgs_left_writes`.

Reads use the seed: two small Company organisations (merge previews), a College, a district with Colleges and
Companies and one with Schools and Colleges (partner and district lists), the seed's affiliations and departments,
the Admin and a learner. `setup_og` adds, in both copies with fixed ids, titles `W4B<seed> og <key>` and codes
`W4B<seed>OG...`: four affiliations, two departments, twelve organisations (merge, transfer, cross-type, self,
alias and affiliation-use cases) with overlapping memberships, and a `Manage Organization` capability holder. The
first write adds a draft event the merge source organises (W3-ORG-4); the last removes everything the seed made.
"""

from __future__ import annotations

from types import SimpleNamespace

from ..core import sql
from .b_common import (KEY, WHEN, adder, admin, at, broken, drop_cache, fixed, forget, insert, keyed, mark, member,
                       nth, org, people, slug)

ROOT = "/api/v1/"
D, P = "dashboard/organisation/", "protected/organisation/"
VERSION = ":1:dynamic_access:version"  # both servers key capability grants on it (wave2/team.py)
ORGS = {"ogdst": "College", "ogsrc": "College", "ogco1": "Company", "ogtdst": "College", "ogtsrc": "College",
        "ogtself": "College", "ogco2": "Company", "ogcdst": "Community", "ogcsrc": "Community",
        "ogaled": "Community", "ogalpt": "College", "ogaffo": "College"}
AFFS = ("affa", "affused", "afffree", "affren")
DEPTS = ("dep1", "dep2")
# membership key: (member index, organisation key, verified); m1 is in both merge sides, m4 in both transfer sides
LINKS = {"dst-0": (0, "ogdst", 1), "dst-1": (1, "ogdst", 0), "src-1": (1, "ogsrc", 1), "src-2": (2, "ogsrc", 1),
         "co1-3": (3, "ogco1", 1), "co2-3": (3, "ogco2", 1), "tdst-4": (4, "ogtdst", 1), "tsrc-4": (4, "ogtsrc", 0),
         "tsrc-5": (5, "ogtsrc", 1), "csrc-2": (2, "ogcsrc", 1), "self-5": (5, "ogtself", 1)}

PLACE = """SELECT d.id, d.name FROM district d
           WHERE EXISTS (SELECT 1 FROM organization o WHERE o.district_id = d.id AND o.org_type = 'College')
             AND EXISTS (SELECT 1 FROM organization o WHERE o.district_id = d.id AND o.org_type = '{other}')
           ORDER BY d.id"""
SMALL = """SELECT o.id, o.code FROM organization o WHERE o.org_type = '{kind}'
           ORDER BY (SELECT COUNT(*) FROM user_organization_link l WHERE l.org_id = o.id), o.id"""
NOWHERE = "Nowhere W4B"


def og_read_fixtures(db: str, seed: int) -> dict:
    pick = lambda q, off=0: nth(sql(db, q), seed, off)  # noqa: E731
    cos = sql(db, SMALL.format(kind="Company"))
    return {"admin": admin(db), "learner": people(db, "og", seed, 1)[0],
            "district": pick(PLACE.format(other="Company"))[1], "schools": pick(PLACE.format(other="School"))[1],
            "dst": nth(cos, seed), "src": nth(cos, seed, 1), "college": pick(SMALL.format(kind="College")),
            "aff": pick("SELECT id, title FROM org_affiliation ORDER BY id"),
            "dept": pick("SELECT id, title FROM department ORDER BY id"),
            "code": pick("SELECT code FROM organization WHERE org_type = 'College' ORDER BY id", 2)[0]}


def og_read_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "og:", ROOT, fx, seed)
    d, sc = fx["district"], fx["schools"]
    # partner list: Django reads the `protectionKey` header (W4-ORG-6: Rust refuses with 403, Django 400)
    for name, value in (("key", KEY), ("wrong key", "wrong-key"), ("empty key", "")):
        add(f"partner {name}", "GET", f"{P}institutes/College/{d}/", **keyed(value))
    add("partner no key", "GET", f"{P}institutes/College/{d}/")
    add("partner learner", "GET", f"{P}institutes/College/{d}/", "learner", **keyed(KEY))
    add("partner lower type", "GET", f"{P}institutes/college/{d}/", **keyed(KEY))  # folded type
    add("partner company", "GET", f"{P}institutes/Company/{d}/", **keyed(KEY))  # W4-ORG-7 order
    add("partner unknown district", "GET", f"{P}institutes/Company/{NOWHERE}/", **keyed(KEY))  # W3-ORG-20
    add("districts", "GET", f"{P}get-institutes/{sc}/")
    add("districts learner", "GET", f"{P}get-institutes/{sc}/", "learner")
    add("districts unknown", "GET", f"{P}get-institutes/{NOWHERE}/")  # W3-ORG-20
    # affiliation options (show/ and its create/ twin), names, the department list twin, the template
    a = f"{D}institutes/org/affiliation/"
    for q in ("", "?perPage=1", "?pageIndex=2&perPage=1", f"?search={fx['aff'][1][:3]}", "?sortBy=-title"):
        add(f"affiliation show{q}", "GET", f"{a}show/{q}", "admin")
    add("affiliation create list", "GET", f"{a}create/?search={fx['aff'][1][:3]}", "admin")
    add("affiliation show learner", "GET", f"{a}show/", "learner")
    add("affiliation names", "GET", f"{D}affiliation/list/", "admin")
    add("affiliation names learner", "GET", f"{D}affiliation/list/", "learner")
    add("departments create list", "GET", f"{D}departments/create/", "admin")
    add("departments create list page 2", "GET", f"{D}departments/create/?pageIndex=2&perPage=3&sortBy=title", "admin")
    add("template", "GET", f"{D}base-template/", "admin")  # W4-ORG-2 bytes
    add("template learner", "GET", f"{D}base-template/", "learner")  # W3-ORG-18
    add("template anonymous", "GET", f"{D}base-template/")
    # merge previews of seed rows (W3-ORG-3: the dashboard sends `source_org` in the query; Django read the body)
    m, dst, src = f"{D}merge_organizations/", fx["dst"], fx["src"]
    add("preview", "GET", f"{m}{dst[0]}/?source_org={src[1]}", "admin")  # W4-ORG-5
    add("preview body", "GET", f"{m}{dst[0]}/", "admin", {"source_org": src[1]})
    add("preview folded", "GET", f"{m}{dst[0]}/?source_org={src[1].lower()}", "admin")
    add("preview no source", "GET", f"{m}{dst[0]}/", "admin")
    add("preview unknown source", "GET", f"{m}{dst[0]}/?source_org=NOPE{seed}", "admin")
    add("preview self", "GET", f"{m}{dst[0]}/?source_org={dst[1]}", "admin")
    add("preview other type", "GET", f"{m}{dst[0]}/?source_org={fx['college'][1]}", "admin")  # W4-ORG-8
    add("preview unknown", "GET", f"{m}{fixed(seed, 'og', 'nowhere')}/?source_org={src[1]}", "admin")
    add("preview learner", "GET", f"{m}{dst[0]}/?source_org={src[1]}", "learner")
    broken(add, always_failing(fx), "admin", D)  # W3-ORG-1, W3-ORG-2: Django 500 (karma with {}: 400)
    return reqs


def always_failing(fx: dict) -> list[tuple[str, str, str]]:
    """W3-ORG-1's 20 pairs (handler signatures that cannot take the path) and the two karma creates."""
    code, aid, did = fx["code"], fx["aff"][0], fx["dept"][0]
    a = "institutes/org/affiliation/"
    pairs = [("POST", f"institutes/edit/{code}/", "institutes/edit/{code}/"),
             ("POST", f"institutes/delete/{code}/", "institutes/delete/{code}/"),
             ("PUT", "institutes/create/", "institutes/create/"), ("DELETE", "institutes/create/", "institutes/create/")]
    for method in ("GET", "POST"):
        for p in ("edit", "delete"):
            pairs.append((method, f"{a}{p}/{aid}/", f"{a}{p}/{{id}}/"))
            pairs.append((method, f"departments/{p}/{did}/", f"departments/{p}/{{id}}/"))
    for method in ("PUT", "DELETE"):
        for p in (f"{a}show/", f"{a}create/", "departments/", "departments/create/"):
            pairs.append((method, p, p))
    return pairs + [("POST", "karma-type/create/", "karma-type/create/"), ("POST", "karma-log/create/", "karma-log/create/")]


def og_write_fixtures(db: str, seed: int) -> dict:
    users = people(db, "og", seed, 9)  # [0] is the read learner
    return {"admin": admin(db), "learner": users[1], "cap": users[2], "m": users[3:],
            "district": nth(sql(db, PLACE.format(other="Company")), seed, 1),
            "ids": {k: fixed(seed, "og", f"org-{k}") for k in ORGS},
            "codes": {k: f"{mark(seed)}{k.upper()}"[:12] for k in ORGS},
            "aff": {k: fixed(seed, "og", f"aff-{k}") for k in AFFS},
            "dep": {k: fixed(seed, "og", f"dep-{k}") for k in DEPTS}}


def setup_og(args, fx: dict, seed: int) -> None:
    by = fx["admin"][0]
    fx["args"] = SimpleNamespace(dj_db=args.dj_db, rs_db=args.rs_db)  # for the first write's `before`
    stamp = {"updated_by": by, "updated_at": WHEN, "created_by": by, "created_at": WHEN}
    for k in AFFS:
        insert(args, "org_affiliation", {"id": fx["aff"][k], "title": f"{mark(seed)} og {k}", **stamp})
    for k in DEPTS:
        insert(args, "department", {"id": fx["dep"][k], "title": f"{mark(seed)} og {k}", **stamp})
    for k, kind in ORGS.items():
        aff = fx["aff"]["affused" if k == "ogaffo" else "affa"] if kind == "College" else None
        org(args, seed, "og", k, kind, by, district=fx["district"][0], affiliation=aff)
    for key, (n, k, verified) in LINKS.items():
        member(args, seed, "og", key, fx["m"][n][0], fx["ids"][k], verified)
    insert(args, "dynamic_user", {"id": fixed(seed, "og", "capability"), "type": "Manage Organization",
                                  "user_id": fx["cap"][0], **stamp})
    drop_cache(VERSION)


def event_in(fx: dict, seed: int):
    """`before` of the first write: a draft event scoped to and organised by the merge source (W3-ORG-4), added
    after the 4a areas' writes so none of their lists sees it. `before` runs once per server: add it once."""
    def before() -> None:
        if fx.get("event_added"):
            return
        fx["event_added"] = True
        src, by = fx["ids"]["ogsrc"], fx["admin"][0]
        insert(fx["args"], "events", {
            "id": fixed(seed, "og", "event"), "name": f"{mark(seed)} og event", "title": f"{mark(seed)} og event",
            "slug": f"{slug(seed)}og-event", "description": "parity event", "status": "draft",
            "start_datetime": at(days=10), "end_datetime": at(days=10, hours=3), "venue_type": "online",
            "scope": "campus", "scope_org_id": src, "organiser_type": "campus", "organiser_org_id": src,
            "event_type": "workshop", "event_scope": "coder", "created_by": by, "updated_by": by,
            "created_at": WHEN, "updated_at": WHEN})
    return before


def mine(seed: int, alias: str = "o") -> str:
    """The seed's organisations: setup codes and titles, and the imports' (compared folded, as MySQL does)."""
    return f"({alias}.code LIKE '{mark(seed)}OG%' OR {alias}.title LIKE '{mark(seed)} og %')"


def og_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    s, fx = meta["seed"], meta["fx"]
    t, own = f"{mark(s)} og %", mine(s)
    rows = sql(db, f"""SELECT 'org', o.code, o.title, o.org_type, IFNULL(a.title, '-'), IFNULL(d.name, '-'),
                         (SELECT COUNT(*) FROM college k WHERE k.org_id = o.id),
                         (SELECT COUNT(*) FROM user_organization_link l WHERE l.org_id = o.id),
                         (SELECT COUNT(*) FROM user_organization_link l WHERE l.org_id = o.id AND l.verified = 1)
                       FROM organization o LEFT JOIN org_affiliation a ON a.id = o.affiliation_id
                       LEFT JOIN district d ON d.id = o.district_id WHERE {own} ORDER BY o.code, o.title""")
    rows += sql(db, f"""SELECT 'link', u.muid, o.code, l.verified FROM user_organization_link l
                        JOIN organization o ON o.id = l.org_id JOIN user u ON u.id = l.user_id
                        WHERE {own} ORDER BY o.code, u.muid, l.verified""")
    rows += sql(db, f"""SELECT 'affiliation', a.title, (SELECT COUNT(*) FROM organization o WHERE o.affiliation_id = a.id)
                        FROM org_affiliation a WHERE a.title LIKE '{t}' ORDER BY a.title""")
    rows += sql(db, f"SELECT 'department', title FROM department WHERE title LIKE '{t}' ORDER BY title")
    rows += sql(db, f"""SELECT 'event', e.name, IFNULL(so.code, '-'), IFNULL(oo.code, '-') FROM events e
                        LEFT JOIN organization so ON so.id = e.scope_org_id
                        LEFT JOIN organization oo ON oo.id = e.organiser_org_id WHERE e.name LIKE '{t}'""")
    rows += sql(db, """SELECT 'audit', action_type, entity_name, COUNT(*) FROM system_action_log
                       WHERE actor_user_id IN (%s, %s) GROUP BY action_type, entity_name ORDER BY 2, 3""",
                fx["admin"][0], fx["cap"][0])
    return rows


def forget_og(args, fx: dict, seed: int) -> None:
    """Removes everything the seed's setup and requests made, from both copies."""
    t, own = f"{mark(seed)} og %", mine(seed)
    ids = [*fx["ids"].values(), *fx["aff"].values(), *fx["dep"].values()]
    forget(args,
           f"DELETE FROM system_action_log WHERE entity_id IN ({', '.join(repr(i) for i in ids)})",
           f"DELETE s FROM system_action_log s JOIN organization o ON o.id = s.entity_id WHERE {own}",
           f"DELETE s FROM system_action_log s JOIN org_affiliation a ON a.id = s.entity_id WHERE a.title LIKE '{t}'",
           f"DELETE s FROM system_action_log s JOIN department p ON p.id = s.entity_id WHERE p.title LIKE '{t}'",
           f"DELETE FROM events WHERE name LIKE '{t}'",
           f"DELETE l FROM user_organization_link l JOIN organization o ON o.id = l.org_id WHERE {own}",
           f"DELETE k FROM college k JOIN organization o ON o.id = k.org_id WHERE {own}",
           f"DELETE o FROM organization o WHERE {own}",
           f"DELETE FROM org_affiliation WHERE title LIKE '{t}'",
           f"DELETE FROM department WHERE title LIKE '{t}'",
           f"DELETE FROM dynamic_user WHERE id = '{fixed(seed, 'og', 'capability')}'")
    drop_cache(VERSION)
