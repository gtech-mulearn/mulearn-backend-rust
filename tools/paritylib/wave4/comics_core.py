"""Wave 4c, muComics (`mc:`, `/api/v1/muComics/`): fixtures, the read phase, the setup, the rows a write checks and
the cleanup. The write requests are in `comics_writes` (comics, genres, contributors, genre links) and
`comics_chapters` (uploads, chapters, pages, comments, moderation, the reader).

The parity copy holds no comic, genre or Comic Admin, so the read phase sends the empty lists, unknown ids and
refusals (anonymous, a bad token, a plain learner, the Admin's genre filters and moderation list). `setup_mc` adds,
in both copies: the Comic Admin role (shared id, kept until no link holds it) for `cadmin`; genres g1, g3 (active)
and g2 (inactive); comics P (published), D (draft), A (archived), X (published, deleted) by `creator` and Q
(published) by `author2`; contributors (`editor` an editor and `writer` a writer of P, `editor` an editor of D);
genre links; chapters of P numbered 1 (published), 2 (draft), 3 (archived) and 4 (deleted), D's draft, X's and
Q's published ones; pages (P1 has 1-3 and a deleted 4, P2 has 1 and a deleted 2); comments (replies, a deleted
one, one on the draft and one on the deleted comic; each its own minute, `SAID`); a like, a bookmark and reading
progress of `reader2`.
Titles start `W4C<seed> mc`, slugs `w4c<seed>-mc-`. Writes check `mc`: every row of the seed's comics and genres
(uploaded file keys read as `<upload>`, since each server names its own files), audit rows and the write users'
role links.
"""

from __future__ import annotations

from ..core import sql
from .c_common import (WHEN, adder, admin, cast, drop_links, drop_role, fixed, forget, insert, mark, people, quoted,
                       role, scrub, servers, shared, shared_role, slug)
from .comics_even import ours

C = "/api/v1/muComics/"
NAMES = ("creator", "editor", "writer", "reader", "reader2", "stranger", "cadmin", "newbie", "author2")
COMIC_ADMIN = shared("role-comic-admin")
COMICS = {"p": ("published", "creator", 0), "d": ("draft", "creator", 0), "a": ("archived", "creator", 0),
          "x": ("published", "creator", 1), "q": ("published", "author2", 0)}
CHAPTERS = {"p1": ("p", 1, "published", 0), "p2": ("p", 2, "draft", 0), "p3": ("p", 3, "archived", 0),
            "p4": ("p", 4, "published", 1), "d1": ("d", 1, "draft", 0), "x1": ("x", 1, "published", 0),
            "q1": ("q", 1, "published", 0)}
PAGES = {"pg1": ("p1", 1, 0), "pg2": ("p1", 2, 0), "pg3": ("p1", 3, 0), "pg4": ("p1", 4, 1), "pg5": ("p2", 1, 0),
         "pg6": ("x1", 1, 0), "pg7": ("q1", 1, 0), "pg8": ("p2", 2, 1)}
# comment: (comic, chapter, parent, author, deleted)
COMMENTS = {"c1": ("p", None, None, "reader", 0), "c2": ("p", None, "c1", "creator", 0),
            "c3": ("p", "p1", None, "reader2", 0), "c4": ("p", None, None, "reader2", 1),
            "c5": ("d", None, None, "editor", 0), "c6": ("x", None, None, "reader", 0)}
# each comment's created_at: one minute apart, c6 (on the deleted comic X) the oldest, so lists newest first
# have one order on both servers and c6 comes last
SAID = {k: f"2026-12-05 09:{n:02d}:00" for n, k in enumerate(("c6", "c1", "c2", "c3", "c4", "c5"))}
GENRES = {"g1": ("Action", 1), "g2": ("Noir", 0), "g3": ("Drama", 1)}
LINKS = {"p-creator": ("p", "creator", "creator"), "p-editor": ("p", "editor", "editor"),
         "p-writer": ("p", "writer", "writer"), "d-creator": ("d", "creator", "creator"),
         "d-editor": ("d", "editor", "editor"), "a-creator": ("a", "creator", "creator"),
         "x-creator": ("x", "creator", "creator"), "q-creator": ("q", "author2", "creator")}
GENRE_LINKS = {"p-g1": ("p", "g1"), "d-g1": ("d", "g1"), "q-g3": ("q", "g3")}


def mc_read_fixtures(db: str, seed: int) -> dict:
    return {"learner": people(db, "mc", seed, 1)[0], "admin": admin(db), "nope": fixed(seed, "mc", "nope")}


def mc_read_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "mc:", C, fx, seed)
    n = fx["nope"]
    for path in ("comics/", "comics/?status=draft", "comics/genres/", f"comics/{n}/", f"comics/genres/{n}/",
                 f"comics/{n}/contributors/", f"comments/comic/{n}/list/", f"comments/chapter/{n}/list/",
                 f"chapters/?comic_id={n}", "reader/me/", "comments/admin/", f"reader/comics/{n}/progress/"):
        add(f"anon {path}", "GET", path)
    add("bad token comics/", "GET", "comics/", None, token="not-a-token")
    add("bad token comments", "GET", f"comments/comic/{n}/list/", None, token="not-a-token")
    for path in ("comics/", "comics/?status=bad", "comics/?status=archived", "comics/?genre=w4c-none", "comics/genres/",
                 "comics/genres/?is_active=false", "reader/me/", "reader/me/bookmarks/", "reader/me/progress/",
                 "comments/admin/", f"reader/comics/{n}/interaction-status/", f"reader/comics/{n}/progress/",
                 f"chapters/?comic_id={n}", "chapters/", f"chapters/{n}/", f"chapters/{n}/pages/"):
        add(f"learner {path}", "GET", path, "learner")
    for path in ("comics/genres/?is_active=false", "comics/genres/?is_active=true", "comics/genres/?sortBy=name",
                 "comics/?sortBy=title", f"comics/?perPage={seed}&pageIndex=2", "comments/admin/",
                 "comments/admin/?include_deleted=true", "comments/admin/?deleted_only=true"):
        add(f"admin {path}", "GET", path, "admin")
    return reqs


def mc_write_fixtures(db: str, seed: int) -> dict:
    crowd = people(db, "mc", seed, len(NAMES) + 1)[1:]
    f = lambda name: fixed(seed, "mc", name)  # noqa: E731
    return {**cast(NAMES, crowd), "users": [c[0] for c in crowd], "admin": admin(db), "nope": f("nope"),
            "comic": {k: f(f"comic-{k}") for k in COMICS}, "chapter": {k: f(f"chapter-{k}") for k in CHAPTERS},
            "page": {k: f(f"page-{k}") for k in PAGES}, "comment": {k: f(f"comment-{k}") for k in COMMENTS},
            "genre": {k: f(f"genre-{k}") for k in GENRES}, "link": {k: f(f"link-{k}") for k in LINKS},
            "glink": {k: f(f"glink-{k}") for k in GENRE_LINKS},
            "gslug": {k: f"{slug(seed)}mc-{v[0].lower()}" for k, v in GENRES.items()}}


def setup_mc(args, fx: dict, seed: int) -> None:
    servers(args, fx)
    m, s, by = mark(seed), slug(seed), fx["admin"][0]
    u = {k: fx[k][0] for k in NAMES}
    shared_role(args, COMIC_ADMIN, "Comic Admin", by)
    role(args, seed, "mc", "cadmin", u["cadmin"], "Comic Admin")
    stamp = lambda who: {"updated_by": who, "updated_at": WHEN, "created_by": who, "created_at": WHEN}  # noqa: E731
    for k, (name, active) in GENRES.items():
        insert(args, "genre", {"id": fx["genre"][k], "name": f"{m} mc {name}", "slug": fx["gslug"][k],
                               "is_active": active, **stamp(by)})
    counts = {"p": (1, 3, 1)}
    for k, (status, owner, gone) in COMICS.items():
        like, comment, mark_ = counts.get(k, (0, 0, 0))
        insert(args, "comic", {"id": fx["comic"][k], "title": f"{m} mc comic {k}", "slug": f"{s}mc-comic-{k}",
                               "description": f"{m} mc comic {k}", "cover_image_key": f"comics/chapters/{s}{k}.png",
                               "status": status, "like_count": like, "comment_count": comment, "bookmark_count": mark_,
                               "published_at": WHEN if status != "draft" else None,
                               "deleted_at": WHEN if gone else None, "deleted_by": by if gone else None,
                               **stamp(u[owner])})
    for k, (comic, who, kind) in LINKS.items():
        insert(args, "comic_contributor_link", {"id": fx["link"][k], "comic_id": fx["comic"][comic], "user_id": u[who],
                                                "contributor_type": kind, "created_by": by, "created_at": WHEN})
    for k, (comic, genre) in GENRE_LINKS.items():
        insert(args, "comic_genre_link", {"id": fx["glink"][k], "comic_id": fx["comic"][comic],
                                          "genre_id": fx["genre"][genre], "created_by": by, "created_at": WHEN})
    for k, (comic, number, status, gone) in CHAPTERS.items():
        owner = u[COMICS[comic][1]]
        insert(args, "chapter", {"id": fx["chapter"][k], "comic_id": fx["comic"][comic], "title": f"{m} mc chapter {k}",
                                 "slug": f"{s}mc-chapter-{k}", "description": f"{m} chapter {k}",
                                 "chapter_number": f"{number}.00", "cover_image_key": None, "status": status,
                                 "published_at": WHEN if status != "draft" else None,
                                 "deleted_at": WHEN if gone else None, "deleted_by": owner if gone else None,
                                 **stamp(owner)})
    for k, (chapter, number, gone) in PAGES.items():
        insert(args, "chapter_page", {"id": fx["page"][k], "chapter_id": fx["chapter"][chapter], "page_number": number,
                                      "image_key": f"comics/chapters/{s}{k}.png", "deleted_at": WHEN if gone else None,
                                      "deleted_by": u["creator"] if gone else None, **stamp(u["creator"])})
    for k, (comic, chapter, parent, who, gone) in COMMENTS.items():
        insert(args, "comic_comment", {"id": fx["comment"][k], "comic_id": fx["comic"][comic],
                                       "chapter_id": fx["chapter"][chapter] if chapter else None,
                                       "parent_id": fx["comment"][parent] if parent else None, "user_id": u[who],
                                       "message": f"{m} mc comment {k}", "deleted_at": WHEN if gone else None,
                                       "deleted_by": u[who] if gone else None, **stamp(u[who]),
                                       "created_at": SAID[k], "updated_at": SAID[k]})
    r2, p = u["reader2"], fx["comic"]["p"]
    for table in ("comic_like_link", "comic_bookmark_link"):
        insert(args, table, {"id": fixed(seed, "mc", table), "comic_id": p, "user_id": r2, "created_by": r2,
                             "created_at": WHEN})
    insert(args, "comic_reading_progress", {"id": fixed(seed, "mc", "progress"), "user_id": r2, "comic_id": p,
                                            "last_chapter_id": fx["chapter"]["p1"], "last_page_number": 2,
                                            "updated_at": WHEN, "created_at": WHEN})


def _comics(seed: int) -> str:
    return f"SELECT c.id FROM comic c WHERE {ours(f'{mark(seed)} mc')}"


ROWS = """SELECT 'genre', g.name, CONCAT_WS('|', g.slug, g.is_active, g.updated_by) FROM genre g
          WHERE g.name LIKE '{m}%'
          UNION ALL SELECT 'comic', c.title, CONCAT_WS('|', c.slug, IFNULL(LEFT(c.description, 60), '-'),
                 IFNULL(c.cover_image_key, '-'), c.status, c.like_count, c.comment_count, c.bookmark_count,
                 IF(c.published_at IS NULL, '-', 'published'), IF(c.deleted_at IS NULL, '-', 'deleted'),
                 IFNULL(c.deleted_by, '-'), c.created_by, c.updated_by) FROM comic c WHERE {c}
          UNION ALL SELECT 'contrib', c.title, CONCAT_WS('|', l.user_id, l.contributor_type, l.created_by)
          FROM comic_contributor_link l JOIN comic c ON c.id = l.comic_id WHERE {c}
          UNION ALL SELECT 'genre link', c.title, g.name FROM comic_genre_link l JOIN comic c ON c.id = l.comic_id
          JOIN genre g ON g.id = l.genre_id WHERE {c}
          UNION ALL SELECT 'chapter', CONCAT(c.title, ' / ', h.title), CONCAT_WS('|', h.slug, h.chapter_number,
                 IFNULL(LEFT(h.description, 40), '-'), IFNULL(h.cover_image_key, '-'), h.status,
                 IF(h.published_at IS NULL, '-', 'published'), IF(h.deleted_at IS NULL, '-', 'deleted'), h.updated_by)
          FROM chapter h JOIN comic c ON c.id = h.comic_id WHERE {c}
          UNION ALL SELECT 'page', h.title, CONCAT_WS('|', p.page_number, p.image_key,
                 IF(p.deleted_at IS NULL, '-', 'deleted'), p.updated_by) FROM chapter_page p
          JOIN chapter h ON h.id = p.chapter_id JOIN comic c ON c.id = h.comic_id WHERE {c}
          UNION ALL SELECT 'comment', c.title, CONCAT_WS('|', IFNULL(h.title, '-'), IFNULL(LEFT(q.message, 30), '-'),
                 o.user_id, LEFT(o.message, 60), IF(o.deleted_at IS NULL, '-', 'deleted'), IFNULL(o.deleted_by, '-'),
                 o.updated_by)
          FROM comic_comment o JOIN comic c ON c.id = o.comic_id LEFT JOIN chapter h ON h.id = o.chapter_id
          LEFT JOIN comic_comment q ON q.id = o.parent_id WHERE {c}
          UNION ALL SELECT 'like', c.title, l.user_id FROM comic_like_link l JOIN comic c ON c.id = l.comic_id
          WHERE {c}
          UNION ALL SELECT 'bookmark', c.title, l.user_id FROM comic_bookmark_link l JOIN comic c ON c.id = l.comic_id
          WHERE {c}
          UNION ALL SELECT 'progress', c.title, CONCAT_WS('|', r.user_id, IFNULL(h.title, '-'),
                 IFNULL(r.last_page_number, '-')) FROM comic_reading_progress r JOIN comic c ON c.id = r.comic_id
          LEFT JOIN chapter h ON h.id = r.last_chapter_id WHERE {c}
          UNION ALL SELECT 'sal', x.actor_user_id, CONCAT_WS('|', x.action_type, IFNULL(x.subject_user_id, '-'),
                 x.entity_name) FROM system_action_log x WHERE x.actor_user_id IN ({u}) OR x.subject_user_id IN ({u})
          UNION ALL SELECT 'role', l.user_id, CONCAT_WS('|', r.title, l.verified, l.is_active) FROM user_role_link l
          JOIN role r ON r.id = l.role_id WHERE l.user_id IN ({u})"""


def mc_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    users = meta["fx"]["users"] + [meta["fx"]["admin"][0]]
    m = f"{mark(meta['seed'])} mc"
    return scrub(sql(db, (ROWS + " ORDER BY 1, 2, 3").format(m=m, c=ours(m), u=quoted(users))))


def forget_mc(args, fx: dict, seed: int) -> None:
    c, ch, u = _comics(seed), f"SELECT id FROM chapter WHERE comic_id IN ({_comics(seed)})", quoted(fx["users"])
    forget(args, f"DELETE FROM comic_reading_progress WHERE comic_id IN ({c})",
           f"DELETE FROM comic_like_link WHERE comic_id IN ({c})",
           f"DELETE FROM comic_bookmark_link WHERE comic_id IN ({c})",
           f"""DELETE FROM system_action_log WHERE action_type = 'COMIC_COMMENT_REMOVE'
               AND (actor_user_id IN ({u}) OR subject_user_id IN ({u}) OR entity_id IN
               (SELECT id FROM comic_comment WHERE comic_id IN ({c})))""",
           f"DELETE FROM comic_comment WHERE comic_id IN ({c}) AND parent_id IS NOT NULL",
           f"DELETE FROM comic_comment WHERE comic_id IN ({c})",
           f"DELETE FROM chapter_page WHERE chapter_id IN ({ch})",
           f"DELETE FROM chapter WHERE comic_id IN ({c})",
           f"DELETE FROM comic_genre_link WHERE comic_id IN ({c})",
           f"DELETE FROM comic_contributor_link WHERE comic_id IN ({c})",
           f"DELETE c FROM comic c WHERE {ours(f'{mark(seed)} mc')}",
           f"DELETE FROM comic_genre_link WHERE genre_id IN (SELECT id FROM genre WHERE name LIKE '{mark(seed)} mc%')",
           f"DELETE FROM genre WHERE name LIKE '{mark(seed)} mc%'",
           drop_links(fx["users"]), drop_role(COMIC_ADMIN))

