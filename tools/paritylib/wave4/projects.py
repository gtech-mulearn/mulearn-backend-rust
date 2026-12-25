"""Wave 4a, dashboard projects (`projects`, discovery G #1-#22): reads on the seed's projects (read phase) and writes
on the seed's own projects (write phase).

Read phase: lists with every filter and sort, a seed draft listed with `?status=draft` and read by a stranger
(W4-PRJ-11), an unknown id (a 500 on Django, W4-PRJ-2), and the 8 method/path combinations Django routes but cannot
answer (W4-PRJ-1: 500, Rust 405). Every user the seed's projects name exists (`tools/parity_seed_fix.py`).

`setup_projects` adds, identically in both copies and with fixed ids (titles `W4A<seed> ...`), projects of `owner`:
`pub` (published, a link, a skill, a linked member, a vote and two comments), `draft` (with the same member),
`victim` (edited and deleted by a stranger, W4-PRJ-10), and `del`/`del_admin` to delete (`del` with an image). The
create sends a logo and images both servers accept (`big_png`: over the 1 KB minimum both set for an image). The edit
sends none; `w edit images` sends `del` an image just before its delete (Django refuses images on an edit, W4-PRJ-14),
so no later request depends on it. Writes check the
seed's projects and every child row (`pj`, with the logo and the image count); Django sends no notifications here.
"""

from __future__ import annotations

import hashlib
import json
import struct
import zlib

from ..core import sql
from .common import NEW, adder, admin, at, both, fixed, learners, mark

P = "/api/v1/dashboard/projects/"
KEYS = ("pub", "draft", "victim", "del", "del_admin", "link", "skill", "m_member", "v_voter2", "c_commenter",
        "c_commenter2", "image", "del_image")


def form(fields: dict, files: list[tuple]) -> dict:
    """A multipart body; `files` is a list of (field, filename, type, bytes), so a field may repeat."""
    b = "parity-boundary-w4a"
    parts = [f'--{b}\r\nContent-Disposition: form-data; name="{k}"\r\n\r\n{v}\r\n'.encode() for k, v in fields.items()]
    for k, name, ctype, data in files:
        parts.append(f'--{b}\r\nContent-Disposition: form-data; name="{k}"; filename="{name}"\r\nContent-Type: '
                     f'{ctype}\r\n\r\n'.encode() + data + b"\r\n")
    return {"body": b"".join(parts) + f"--{b}--\r\n".encode(), "ctype": f"multipart/form-data; boundary={b}"}


def big_png(tag: str) -> bytes:
    """A 32x32 PNG of noise drawn from `tag` (about 3 KB, the same bytes on every run): Django and Rust refuse a
    project image under 1 KB ("Image must be at least 1 KB"), so the 1x1 PNG of wave 2 never reaches a write."""
    side = 32
    noise = b"".join(hashlib.sha256(f"{tag}:{n}".encode()).digest() for n in range(side * side * 3 // 32))
    raw = b"".join(b"\x00" + noise[row * side * 3:(row + 1) * side * 3] for row in range(side))

    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", side, side, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))


def project_read_fixtures(db: str, seed: int) -> dict:
    """The read phase calls as learners who own no seed project (strangers to them); the owner's view is in the
    write phase, on the projects `setup_projects` makes."""
    def pick(query: str) -> str:
        rows = sql(db, query)
        return rows[(seed - 1) % len(rows)][0]
    viewer, stranger = learners(db, "pj", seed, 2)
    pub = pick("SELECT id FROM projects WHERE status = 'published' ORDER BY id")
    return {"viewer": viewer, "stranger": stranger, "pub": pub,
            "draft": pick("SELECT id FROM projects WHERE status = 'draft' ORDER BY id"),
            "creator": pick("SELECT created_by FROM projects WHERE status = 'draft' ORDER BY id"),
            "word": sql(db, "SELECT title FROM projects WHERE id = %s", pub)[0][0].split()[0]}


def project_read_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "pj:", P, fx, seed)
    nope = fixed(seed, "pj", "nope")
    for q in ("", "?perPage=5&pageIndex=2", "?perPage=3", f"?search={fx['word']}", "?search=zzqx",
              "?sortBy=upvotes", "?sortBy=-upvotes", "?sortBy=created_at", "?sortBy=title", "?status=draft",
              "?status=archived", "?status=Published", f"?created_by={fx['creator']}",
              f"?created_by={fx['creator']}&status=draft", f"?muid={fx['viewer'][1]}", "?muid=nobody@mulearn"):
        add(f"list{q}", "GET", q, "viewer")
    add("list anon", "GET", "", None)
    for key in ("pub", "draft"):
        add(f"detail {key}", "GET", f"{fx[key]}/", "stranger")
        add(f"members {key}", "GET", f"{fx[key]}/members/", "stranger")
    add("detail unknown", "GET", f"{nope}/", "viewer")
    add("members unknown", "GET", f"{nope}/members/", "viewer")
    pub = fx["pub"]
    for method, path in (("DELETE", f"{pub}/members/"), ("GET", f"{pub}/members/{nope}/"),
                         ("POST", f"{pub}/members/{nope}/"), ("DELETE", "vote/"), ("POST", f"vote/{nope}/"),
                         ("PUT", "comment/"), ("DELETE", "comment/"), ("POST", f"comment/{nope}/")):
        add(f"405 {method} {path.replace(pub, '<p>').replace(nope, '<id>')}", method, path, "viewer", {})
    return reqs


def project_write_fixtures(db: str, seed: int) -> dict:
    people = learners(db, "pj", seed, 10)[2:]
    names = ("owner", "member", "voter", "voter2", "commenter", "commenter2", "stranger", "newbie")
    skills = [r[0] for r in sql(db, "SELECT id FROM skill ORDER BY id LIMIT 2 OFFSET %s" % (seed - 1))]
    return {**dict(zip(names, people)), "admin": admin(db), "skills": skills,
            "ids": {k: fixed(seed, "pj", k) for k in KEYS}}


def setup_projects(args, fx: dict, seed: int) -> None:
    t, ids, o = mark(seed), fx["ids"], fx["owner"][0]
    for key, status in (("pub", "published"), ("draft", "draft"), ("victim", "published"), ("del", "published"),
                        ("del_admin", "published")):
        both(args, f"""INSERT INTO projects (id, title, description, status, created_by, updated_by, created_at,
                       updated_at) VALUES (%s, %s, 'parity project', %s, %s, %s, '{at(days=-3)}', '{at(days=-3)}')""",
             ids[key], f"{t} {key} project", status, o, o)
    pub = ids["pub"]
    both(args, f"""INSERT INTO project_links (id, project_id, label, url, position, created_at)
                   VALUES (%s, %s, 'Repo', 'https://github.com/mulearn/parity', 0, '{at(days=-3)}')""", ids["link"], pub)
    both(args, f"""INSERT INTO project_skill_link (id, project_id, skill_id, created_at) VALUES (%s, %s, %s,
                   '{at(days=-3)}')""", ids["skill"], pub, fx["skills"][0])
    both(args, f"""INSERT INTO project_images (id, project_id, image, created_at) VALUES (%s, %s,
                   'projects/images/w4a-parity.png', '{at(days=-3)}')""", ids["image"], pub)
    both(args, f"""INSERT INTO project_images (id, project_id, image, created_at) VALUES (%s, %s,
                   'projects/images/w4a-parity.png', '{at(days=-3)}')""", ids["del_image"], ids["del"])
    for key, project in (("m_member", pub), ("m_member_draft", ids["draft"])):
        both(args, f"""INSERT INTO project_members (id, project_id, user_id, role, created_by, created_at)
                       VALUES (%s, %s, %s, 'dev', %s, '{at(days=-3)}')""", fixed(seed, "pj", key), project,
             fx["member"][0], o)
    both(args, f"""INSERT INTO projects_votes (id, vote, project_id, user_id, created_by, updated_by, created_at,
                   updated_at) VALUES (%s, 'upvote', %s, %s, %s, %s, '{at(days=-2)}', '{at(days=-2)}')""",
         ids["v_voter2"], pub, fx["voter2"][0], fx["voter2"][0], fx["voter2"][0])
    for key, who in (("c_commenter", "commenter"), ("c_commenter2", "commenter2")):
        both(args, f"""INSERT INTO projects_comments (id, comment, project_id, user_id, created_by, updated_by,
                       created_at, updated_at) VALUES (%s, %s, %s, %s, %s, %s, '{at(days=-2)}', '{at(days=-2)}')""",
             ids[key], f"{t} comment by {who}", pub, fx[who][0], fx[who][0], fx[who][0])


def project_write_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "pj:", P, fx, seed, check=("pj",))
    t, i, (s1, s2) = mark(seed), fx["ids"], fx["skills"]
    pub, draft = i["pub"], i["draft"]
    links = json.dumps([{"label": "Repo", "url": "https://github.com/mulearn/new", "position": 0}])
    good = {"title": f"{t} new project", "description": "built in parity", "status": "published", "links_json": links,
            "skill_ids_json": json.dumps([s1, s2])}
    img = [(field, f"w4a{seed}-{name}.png", "image/png", big_png(f"w4a{seed}-{name}"))
           for field, name in (("logo", "logo"), ("images", "a"), ("images", "b"))]
    add("w create", "POST", "", "owner", mask=NEW, **form(good, img))
    add("w create no title", "POST", "", "owner", mask=NEW, **form({"description": f"{t} untitled"}, []))
    add("w create dup skills", "POST", "", "owner", mask=NEW,
        **form({**good, "title": f"{t} dup skills", "skill_ids_json": json.dumps([s1, s1])}, []))
    add("w create js link", "POST", "", "owner", mask=NEW,
        **form({**good, "title": f"{t} js link", "links_json": json.dumps([{"label": "x", "url": "javascript:alert(1)"}])},
               []))
    add("w create draft", "POST", "", "owner", mask=NEW, **form({**good, "title": f"{t} new draft", "status": "draft"}, []))
    docs = json.dumps([{"label": "Docs", "url": "https://docs.mulearn.org"}])
    add("w edit", "PUT", f"{pub}/", "owner", mask=NEW,
        **form({"title": f"{t} pub edited", "links_json": docs, "skill_ids_json": json.dumps([s2])}, []))
    add("w edit unknown", "PUT", f"{fixed(seed, 'pj', 'nope')}/", "owner", {"title": "x"})
    add("w edit by stranger", "PUT", f"{i['victim']}/", "stranger", {"title": f"{t} defaced"}, mask=NEW)
    add("w delete by stranger", "DELETE", f"{i['victim']}/", "stranger")
    add("w edit images", "PUT", f"{i['del']}/", "owner", mask=NEW,
        **form({}, [("images", f"w4a{seed}-d.png", "image/png", big_png(f"w4a{seed}-d"))]))
    add("w delete", "DELETE", f"{i['del']}/", "owner")
    add("w delete by admin", "DELETE", f"{i['del_admin']}/", "admin")
    add("w delete unknown", "DELETE", f"{fixed(seed, 'pj', 'nope')}/", "owner")
    for name, who, status in (("archive", "owner", "archived"), ("publish", "owner", "published"),
                              ("bad status", "owner", "Published"), ("by member", "member", "draft")):
        add(f"w status {name}", "PATCH", f"{pub}/status/", who, {"status": status}, mask=NEW)
    for key, who in (("draft", "owner"), ("draft", "member"), ("draft", "stranger"), ("pub", "stranger")):
        add(f"w detail {key} {who}", "GET", f"{i[key]}/", who, mask=NEW)  # the edit's links have new ids
    m = f"{pub}/members/"
    for name, who, data in (("add", "owner", {"muid": fx["newbie"][1], "role": "designer"}),
                            ("add again", "owner", {"muid": fx["newbie"][1]}),
                            ("add external", "owner", {"external_name": "Guest Hacker", "role": "mentor"}),
                            ("add two keys", "owner", {"muid": fx["voter"][1], "external_name": "X"}),
                            ("add by member", "member", {"muid": fx["stranger"][1]})):
        add(f"w member {name}", "POST", m, who, data, mask=NEW)
    add("w members", "GET", m, "stranger", mask=NEW)
    add("w member leaves", "DELETE", f"{draft}/members/{fixed(seed, 'pj', 'm_member_draft')}/", "member")
    add("w member removed", "DELETE", f"{m}{i['m_member']}/", "owner")
    add("w member remove unknown", "DELETE", f"{m}{fixed(seed, 'pj', 'nope')}/", "owner")
    for name, who, data in (("up", "voter", {"project": pub, "vote": "upvote"}),
                            ("down", "voter", {"project": pub, "vote": "downvote"}),
                            ("own", "owner", {"project": pub, "vote": "upvote"}),
                            ("draft", "stranger", {"project": draft, "vote": "upvote"}),
                            ("bad", "voter", {"project": pub, "vote": "meh"}),
                            ("unknown project", "voter", {"project": fixed(seed, "pj", "nope"), "vote": "upvote"}),
                            ("no project", "voter", {"vote": "upvote"})):
        add(f"w vote {name}", "POST", "vote/", who, data, mask=NEW)
    add("w unvote other", "DELETE", f"vote/{i['v_voter2']}/", "voter")
    add("w unvote", "DELETE", f"vote/{i['v_voter2']}/", "voter2")
    for name, who, data in (("add", "commenter", {"project": pub, "comment": f"{t} nice"}),
                            ("long", "commenter", {"project": pub, "comment": "c" * 2500}),
                            ("draft", "stranger", {"project": draft, "comment": f"{t} sneaky"}),
                            ("unknown", "commenter", {"project": fixed(seed, "pj", "nope"), "comment": "x"})):
        add(f"w comment {name}", "POST", "comment/", who, data, mask=NEW)
    c1, c2 = i["c_commenter"], i["c_commenter2"]
    add("w comment edit move", "PUT", f"comment/{c1}/", "commenter", {"comment": f"{t} moved", "project": i["draft"]},
        mask=NEW)
    add("w comment edit other", "PUT", f"comment/{c1}/", "stranger", {"comment": "hijack"})
    add("w comment delete by owner", "DELETE", f"comment/{c2}/", "owner")
    add("w comment delete by author", "DELETE", f"comment/{c1}/", "commenter")
    add("w list mine", "GET", f"?created_by={fx['owner'][0]}", "owner", mask=NEW)
    add("w list owner's", "GET", f"?created_by={fx['owner'][0]}", "stranger", mask=NEW)
    add("w list owner's drafts", "GET", f"?created_by={fx['owner'][0]}&status=draft", "stranger", mask=NEW)
    add("w list member's", "GET", f"?muid={fx['member'][1]}", "stranger", mask=NEW)
    add("w list member's own", "GET", f"?muid={fx['member'][1]}", "member", mask=NEW)
    reqs[-1]["after"] = lambda args: forget_projects(args, seed)
    return reqs


TAGGED = "SELECT id FROM projects WHERE title LIKE %s OR description LIKE %s"


def forget_projects(args, seed: int) -> None:
    like = f"{mark(seed)} %"
    for db in (args.dj_db, args.rs_db):
        for table in ("project_images", "project_links", "project_skill_link", "project_members", "projects_votes",
                      "projects_comments"):
            sql(db, f"DELETE FROM {table} WHERE project_id IN ({TAGGED})", like, like)
        sql(db, "DELETE FROM projects WHERE title LIKE %s OR description LIKE %s", like, like)


ROWS = """SELECT 'p', p.title, CONCAT_WS('|', p.status, p.description, IF(p.logo IS NULL OR p.logo = '', 'no-logo',
                 'logo'), p.created_by, p.updated_by, (SELECT COUNT(*) FROM project_images x WHERE x.project_id = p.id))
          FROM projects p WHERE p.id IN ({t})
          UNION ALL SELECT 'link', p.title, CONCAT_WS('|', l.label, l.url, l.position) FROM project_links l
          JOIN projects p ON p.id = l.project_id WHERE p.id IN ({t})
          UNION ALL SELECT 'skill', p.title, s.skill_id FROM project_skill_link s JOIN projects p ON p.id = s.project_id
          WHERE p.id IN ({t})
          UNION ALL SELECT 'member', p.title, CONCAT_WS('|', IFNULL(m.user_id, '-'), IFNULL(m.external_name, '-'),
                 IFNULL(m.role, '-')) FROM project_members m JOIN projects p ON p.id = m.project_id WHERE p.id IN ({t})
          UNION ALL SELECT 'vote', p.title, CONCAT_WS('|', v.user_id, v.vote) FROM projects_votes v
          JOIN projects p ON p.id = v.project_id WHERE p.id IN ({t})
          UNION ALL SELECT 'comment', p.title, CONCAT_WS('|', c.user_id, LEFT(c.comment, 60), CHAR_LENGTH(c.comment))
          FROM projects_comments c JOIN projects p ON p.id = c.project_id WHERE p.id IN ({t})
          ORDER BY 1, 2, 3"""


def project_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    like = f"{mark(meta['seed'])} %"
    tagged = f"SELECT id FROM projects WHERE title LIKE '{like}' OR description LIKE '{like}'"
    return sql(db, ROWS.format(t=tagged))
