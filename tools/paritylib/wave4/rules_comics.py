"""Wave 4c muComics (`mc:`) rules for the reads and the not-found answers; the write rules are in
`comics_rules_writes`, and `RULES` holds both. Codes are the bug numbers of `docs/modules/comics/README.md`.
Facts about the setup rows come from `comics_core`'s tables (`comics_facts`), since a replay finds the write
phase's rows gone.

- W4-MUC-5 `admin_moderation_list`: the moderation list asked by an Admin: Django's 403 role refusal; Rust's list
  in the read phase empty, the copy holding no comment of a live comic; in the write phase only the seed's
  comments, none on the deleted comic X, the count at least the page.
- W4-MUC-2 `hidden` (confidential notes): the requests in `HIDDEN`, each naming a setup comic or chapter the
  README's visibility rule keeps from the caller (`comics_facts.sees_*`): Rust's not-found answer (status and
  text in the table, an empty `response`, no row changed); Django's answer and change read back against that
  target (a create: one comment with the text sent, and its comic's count).
- W4-MUC-9 `gone`: the requests in `GONE` name a chapter (or its page) of a deleted comic, or a deleted chapter:
  Rust's not-found answer as in `hidden`; Django's 200 naming that chapter (or the page, by its id), any change
  it made naming that chapter.
- W4-MUC-9 `moderation_hides_deleted`: a moderation list: Django's page without the comments of deleted comics
  is Rust's page, in the same order; Django's count is Rust's plus the setup comments of deleted comics the
  filters (`comic_id`, `chapter_id`, `user_id`, `include_deleted`, `deleted_only`) admit.
- W4-MUC-2 `comic_list_hidden` (confidential notes), W4-MUC-14 `comic_list_order`: a `comics/` list Django
  answered in one page: Rust's items are those of Django's the README's visibility rule admits for the caller
  (`comics_facts.item_seen`), in any order, Rust's in id order (or the `sortBy` field's), its count its number
  of items. The first when the two lists differ in length.
- W4-MUC-2 `chapter_list_hidden` (confidential notes), W4-MUC-17 `chapter_list_order`: a `chapters/?comic_id=`
  list: as the comic lists, for published chapters or a caller who manages the comic; Rust's order by number,
  then id.
- W4-MUC-14 `genre_list_order`, `contributor_list_order`: genre and contributor lists without `sortBy`: the same
  items (contributor link ids aside: each server makes its own), Rust's in id order, the same pagination.
- W4-MUC-8 `malayalam_slug`: Django's empty slug, Rust's the row id's first 8 characters; nothing else differs.
- W4-MUC-13 `genre_refusal_code`: a genre create both refuse with the same message: only `statusCode` differs
  (Django "", Rust 400), no row changed.
- W4-MUC-19 `progress_list_body`: Django's 500, Rust's 400 "Validation failed." with DRF's text for a list body,
  no row changed.
- W4-MUC-20 `embedded_contributor_order`: a comic list, detail or edit whose only differences are the order of a
  comic's `contributors`: the same comics with the same fields, each comic's contributors alike (each server's
  own link ids and times aside), Rust's in link id order (Django's in the order its key reads them: user id).
- W4-MUC-17 `page_list_order`: a `chapters/{id}/pages/` list without `sortBy` in one page: the same pages of that
  chapter and the same pagination, Rust's by number, then id.
- W4-MUC-2 `deleted_comment_author` (confidential notes): a comment list where only the `user` of deleted
  comments differs: each is a setup comment, by the author `COMMENTS` names, and Rust's list is Django's, in order,
  with that `user` empty (the comments module's rule).
"""

from __future__ import annotations

import re

from ..core import sql
from .comics_core import CHAPTERS, COMICS, COMMENTS, PAGES
from .comics_facts import (ROLE_TEXT, alike, bare, caller, change, fx, item_seen, items, key_of, m, manages, pages,
                           query, route, sees_chapter, sees_comic, short, still)
from .comics_rules_writes import RULES as WRITES
from .rules_answers import body, django_failed, says

HIDDEN = {"w comic draft stranger": ("d", 400, "Comic not found."),
          "w comic archived stranger": ("a", 400, "Comic not found."),
          "w comic archived editor": ("a", 400, "Comic not found."),
          "w contributors draft by learner": ("d", 400, "Comic not found."),
          "w comments draft anon": ("d", 404, "Comic not found"), "w comments draft reader": ("d", 404, "Comic not found"),
          "w comments archived chapter anon": ("p3", 404, "Chapter not found"),
          "w comments archived chapter reader": ("p3", 404, "Chapter not found"),
          "w comment on draft": ("d", 404, "Comic not found"), "w comment on archived": ("a", 404, "Comic not found"),
          "w comment archived chapter": ("p3", 404, "Chapter not found"),
          "w comment draft chapter": ("p2", 404, "Chapter not found"),
          "w chapter draft stranger": ("p2", 404, "Chapter not found."),
          "w pages draft stranger": ("p2", 404, "Chapter not found.")}
GONE = {"w comments deleted comic chapter": ("x1", 404, "Chapter not found"),
        "w comments deleted chapter": ("p4", 404, "Chapter not found"),
        "w comment deleted comic chapter": ("x1", 404, "Chapter not found"),
        "w comment deleted chapter": ("p4", 404, "Chapter not found"),
        "w chapter of deleted comic": ("x1", 404, "Chapter not found."),
        "w pages of deleted comic": ("x1", 404, "Chapter not found."),
        "w page create deleted comic": ("x1", 404, "Chapter not found."),
        "w page edit deleted comic": ("x1", 404, "Page not found.", "pg6"),
        "w page delete deleted comic": ("x1", 404, "Page not found.", "pg6"),
        "w deleted comic chapter": ("d1", 404, "Chapter not found."),
        "w deleted comic pages": ("d1", 404, "Chapter not found."),
        "w deleted comic chapter edit": ("d1", 404, "Chapter not found."),
        "w deleted comic chapter comment": ("d1", 404, "Chapter not found")}
# comic D is deleted by `w comic delete` (both servers take it) before the `w deleted comic` requests
DELETED_IN_RUN = {"d"}
PROGRESS_LIST = {"non_field_errors": ["Invalid data. Expected a dictionary, but got list."]}


def refused(res: dict, status: int, text: str) -> bool:
    return says(res, status, text) and body(res) == {}


def names(f: dict, res: dict, target: str) -> bool:
    """Django's answer is about setup comic or chapter `target` (each item, or the body, that names one)."""
    rid = f["comic"].get(target) or f["chapter"].get(target)
    keys = ("comic_id", "id") if target in COMICS else ("chapter_id", "chapter", "id")
    b = body(res)
    got = items(res) if items(res) is not None else [b]
    if isinstance(b, dict) and "status" in b and b.get("id") == rid:
        state = COMICS[target][0] if target in COMICS else CHAPTERS[target][2]
        if b["status"] != state:
            return False
    return all(not any(k in r for k in keys) or any(r.get(k) == rid for k in keys) for r in got if isinstance(r, dict))


def commented(req: dict, c: dict) -> bool:
    """Django's change is one comment with the text sent (and its comic's count)."""
    new = [r for r in c["added"] if r[0] == "comment"]
    rest = [r for r in c["added"] + c["removed"] if r[0] not in ("comment", "comic")]
    gone = [r for r in c["removed"] if r[0] == "comment"]
    return len(new) == 1 and not rest and not gone and new[0][2].split("|")[3] == req["body"]["message"][:60]


def admin_moderation_list(req, dj, rs, diffs, ctx):
    got = items(rs)
    if req["method"] != "GET" or route(req) != "comments/admin/" or caller(req) != "admin" or got is None:
        return None
    count = pages(rs).get("count", -1)
    if not says(dj, 403, ROLE_TEXT) or count < len(got):
        return None
    f = fx(req)
    if "comic" not in f:
        live = sql(ctx["args"].rs_db, """SELECT COUNT(*) FROM comic_comment o JOIN comic c ON c.id = o.comic_id
                                         WHERE c.deleted_at IS NULL""")[0][0]
        return "Django refuses an Admin; Rust lists the copy's comments, none" if not got and count == 0 \
            and live == "0" else None
    gone = {f["comic"][k] for k, v in COMICS.items() if v[2]}
    if not all(str(i.get("comic_title")).startswith(m(req)) and i.get("comic_id") not in gone for i in got):
        return None
    return f"Django refuses an Admin; Rust lists {count} comments of the seed's live comics"


def hidden(req, dj, rs, diffs, ctx):
    got = HIDDEN.get(short(req))
    if not got or not refused(rs, *got[1:]) or dj["status"] != 200:
        return None
    target, who = got[0], caller(req)
    if sees_comic(who, target) if target in COMICS else sees_chapter(who, target):
        return None
    cdj, crs = change(diffs)
    made = commented(req, cdj) if req["method"] == "POST" else still(cdj)
    if not still(crs) or not made or not names(fx(req), dj, target):
        return None
    return f"{target} is not for {who or 'an anonymous caller'} (confidential notes): Rust answers {got[1]} {got[2]!r}"


def gone(req, dj, rs, diffs, ctx):
    got = GONE.get(short(req))
    if not got or not refused(rs, *got[1:3]) or dj["status"] != 200:
        return None
    ch, page = got[0], got[3] if len(got) > 3 else None
    if page and (PAGES[page][0] != ch or (body(dj) or {}).get("id") != fx(req)["page"][page]):
        return None
    comic = CHAPTERS[ch][0]
    if not (CHAPTERS[ch][3] or COMICS[comic][2] or comic in DELETED_IN_RUN):
        return None
    cdj, crs = change(diffs)
    title = f"chapter {ch}"
    if not still(crs) or not all(r[0] == "comic" or title in r[1] or title in r[2] for r in cdj["added"] + cdj["removed"]):
        return None
    return f"{ch} is deleted or under a deleted comic: Rust answers {got[1]} {got[2]!r}" \
        if page or names(fx(req), dj, ch) else None


def deleted_comments(req: dict) -> int:
    """The setup comments of deleted comics the moderation list's filters admit."""
    f, q = fx(req), query(req)
    every, only = q.get("include_deleted") == "true", q.get("deleted_only") == "true"
    n = 0
    for k, (comic, chapter, _, who, gone_) in COMMENTS.items():
        if not COMICS[comic][2] or (gone_ and not (every or only)) or (only and not gone_):
            continue
        if q.get("comic_id", f["comic"][comic]) != f["comic"][comic] or q.get("user_id", f[who][0]) != f[who][0]:
            continue
        if "chapter_id" in q and (chapter is None or q["chapter_id"] != f["chapter"][chapter]):
            continue
        n += 1
    return n


def moderation_hides_deleted(req, dj, rs, diffs, ctx):
    a, b = items(dj), items(rs)
    if req["method"] != "GET" or route(req) != "comments/admin/" or a is None or b is None or "comic" not in fx(req):
        return None
    f = fx(req)
    gone_ = {f["comic"][k] for k, v in COMICS.items() if v[2]}
    kept = [i for i in a if i.get("comic_id") not in gone_]
    want = deleted_comments(req)
    if not want or len(a) - len(kept) > want or [alike([x], [y]) for x, y in zip(kept, b)].count(False) \
            or len(kept) != len(b) or pages(dj).get("count") != pages(rs).get("count", 0) + want:
        return None
    return f"Django also lists {want} comment(s) of the deleted comic; the rest alike, in order"


def ordered(req: dict, got: list, by_id) -> bool:
    sort = query(req).get("sortBy")
    if not sort:
        return got == sorted(got, key=by_id)
    vals = [str(i.get(sort.lstrip("-"))).casefold() for i in got]
    return vals == sorted(vals, reverse=sort.startswith("-"))


def comic_list(req, dj, rs):
    """(items Rust left out, True) for a `comics/` list Rust answers as `comic_list_*` say; None otherwise."""
    a, b = items(dj), items(rs)
    if req["method"] != "GET" or route(req) != "comics/" or a is None or b is None or pages(dj).get("totalPages") != 1:
        return None
    f, who = fx(req), caller(req)
    muid = f[who][1] if who and who in f else None
    seen = [i for i in a if item_seen(i, muid, who == "admin")]
    if not alike(seen, b) or pages(rs).get("count") != len(b) or not ordered(req, b, lambda i: i["id"]):
        return None
    return len(a) - len(seen)


def comic_list_hidden(req, dj, rs, diffs, ctx):
    n = comic_list(req, dj, rs)
    return f"Rust lists {n} comic(s) fewer, per the README's visibility (confidential notes)" if n else None


def comic_list_order(req, dj, rs, diffs, ctx):
    return "the same comics; Rust's in its fixed order" if comic_list(req, dj, rs) == 0 else None


def chapter_list(req, dj, rs):
    a, b, q = items(dj), items(rs), query(req)
    if req["method"] != "GET" or route(req) != "chapters/" or "comic_id" not in q or a is None or b is None:
        return None
    comic, who = key_of(fx(req), "comic", q["comic_id"]), caller(req)
    if comic is None or pages(dj).get("totalPages") != 1:
        return None
    seen = [i for i in a if i.get("status") == "published" or manages(who, comic)]
    by = lambda i: (float(i["chapter_number"]), i["id"])  # noqa: E731
    if not alike(seen, b) or pages(rs).get("count") != len(b) or not ordered(req, b, by):
        return None
    return len(a) - len(seen)


def chapter_list_hidden(req, dj, rs, diffs, ctx):
    n = chapter_list(req, dj, rs)
    return f"Rust lists {n} chapter(s) fewer, per the README's visibility (confidential notes)" if n else None


def chapter_list_order(req, dj, rs, diffs, ctx):
    return "the same chapters; Rust's by number, then id" if chapter_list(req, dj, rs) == 0 else None


def genre_list_order(req, dj, rs, diffs, ctx):
    a, b = items(dj), items(rs)
    if req["method"] != "GET" or route(req) != "comics/genres/" or "sortBy" in query(req) or a is None or b is None:
        return None
    ids = [i["id"] for i in b]
    return "the same genres; Rust's in id order" if alike(a, b) and ids == sorted(ids) and pages(dj) == pages(rs) \
        else None


def contributor_list_order(req, dj, rs, diffs, ctx):
    a, b = items(dj), items(rs)
    if req["method"] != "GET" or not re.fullmatch(r"comics/[^/]+/contributors/", route(req)) or a is None or b is None:
        return None
    ids = [i["contributor_id"] for i in b]
    if "sortBy" in query(req) or not alike(a, b, ("contributor_id",)) or ids != sorted(ids) or pages(dj) != pages(rs):
        return None
    return "the same contributors; Rust's in link id order"


def malayalam_slug(req, dj, rs, diffs, ctx):
    bd, br = body(dj) or {}, body(rs) or {}
    if short(req) != "w comic create malayalam" or bd.get("slug") != "" or br.get("slug") != str(br.get("id"))[:8]:
        return None
    if not all(d["path"] in (".response.slug", "<rows:mc>") for d in diffs):
        return None
    cdj, crs = change(diffs)
    if cdj["removed"] or crs["removed"] or len(cdj["added"]) != 1 or len(crs["added"]) != 1:
        return None
    a, b = cdj["added"][0], crs["added"][0]
    pa, pb = a[2].split("|"), b[2].split("|")
    if (pa[0], pb[0]) != ("", br["slug"]) or pa[1:] != pb[1:] or a[:2] != b[:2]:
        return None
    return f"a title without Latin letters: Django's slug is empty, Rust's {br['slug']!r}"


def genre_refusal_code(req, dj, rs, diffs, ctx):
    cdj, crs = change(diffs)
    if req["method"] != "POST" or route(req) != "comics/genres/" or dj["status"] != 400 or rs["status"] != 400:
        return None
    if [(d["path"], d["dj"], d["rs"]) for d in diffs] != [(".statusCode", "", 400)] or not still(crs):
        return None
    return "both refuse alike; Django's statusCode is empty"


def progress_list_body(req, dj, rs, diffs, ctx):
    cdj, crs = change(diffs)
    if short(req) != "w progress list body" or not django_failed(dj) or not says(rs, 400, "Validation failed."):
        return None
    return "Django's 500 on a list body; Rust's 400" if body(rs) == PROGRESS_LIST and still(cdj) and still(crs) \
        else None


COMIC_ONE = re.compile(r"comics/[0-9a-f-]{36}/")
PAGE_LIST = re.compile(r"chapters/([0-9a-f-]{36})/pages/")
COMMENT_LIST = re.compile(r"comments/(comic|chapter)/[0-9a-f-]{36}/list/")
IN_CONTRIBUTORS = re.compile(r"\.response(\.data\[\d+\])?\.contributors\[\d+\]\.")
DELETED_TEXT = "[deleted]"


def no_rows(diffs: list[dict]) -> bool:
    """No row, header or Discord difference: the answers alone differ."""
    return not any(d["path"].startswith("<") for d in diffs)


def comics_of(req: dict, res: dict) -> list | None:
    """The comics an answer shows: a `comics/` list's items, or the comic of a detail or an edit."""
    r, b = route(req), body(res)
    if req["method"] == "GET" and r == "comics/":
        return items(res)
    if req["method"] in ("GET", "PATCH") and COMIC_ONE.fullmatch(r) and res["status"] == 200 \
            and isinstance(b, dict) and isinstance(b.get("contributors"), list):
        return [b]
    return None


def embedded_contributor_order(req, dj, rs, diffs, ctx):
    a, b = comics_of(req, dj), comics_of(req, rs)
    if not a or b is None or len(a) != len(b) or pages(dj) != pages(rs) or not diffs:
        return None
    if not all(IN_CONTRIBUTORS.match(d["path"]) for d in diffs):
        return None
    rest = lambda c: bare({k: v for k, v in c.items() if k != "contributors"})  # noqa: E731
    for x, y in zip(a, b):
        cx, cy = x.get("contributors"), y.get("contributors")
        if x.get("id") != y.get("id") or rest(x) != rest(y) or not isinstance(cx, list) or not isinstance(cy, list):
            return None
        ids = [c.get("id") for c in cy]
        if not alike(cx, cy) or None in ids or ids != sorted(ids):
            return None
    return "the same contributors; Rust's in link id order"


def page_list_order(req, dj, rs, diffs, ctx):
    a, b, hit = items(dj), items(rs), PAGE_LIST.fullmatch(route(req))
    if req["method"] != "GET" or not hit or "sortBy" in query(req) or a is None or b is None or not no_rows(diffs):
        return None
    if pages(dj) != pages(rs) or pages(rs).get("totalPages") != 1 or pages(rs).get("count") != len(b):
        return None
    by = [(i.get("page_number"), str(i.get("id"))) for i in b]
    if not alike(a, b) or by != sorted(by) or any(i.get("chapter") != hit[1] for i in a + b):
        return None
    return "the same pages; Rust's by number, then id"


def unnamed(c: dict) -> dict:
    """A comment as Rust shows it: once deleted, without its author (W4-MUC-2); its replies alike."""
    out = {**c, "user": None} if c.get("is_deleted") else dict(c)
    if isinstance(c.get("replies"), list):
        out["replies"] = [unnamed(r) for r in c["replies"] if isinstance(r, dict)]
    return out


def deleted_comment_author(req, dj, rs, diffs, ctx):
    a, b = items(dj), items(rs)
    if req["method"] != "GET" or not COMMENT_LIST.fullmatch(route(req)) or a is None or b is None:
        return None
    if pages(dj) != pages(rs) or len(a) != len(b) or not no_rows(diffs):
        return None
    f, named = fx(req), [c for c in a if c.get("is_deleted") and c.get("user")]
    for c in named:
        k = key_of(f, "comment", c.get("id"))
        if k is None or c.get("message") != DELETED_TEXT or c["user"].get("muid") != f[COMMENTS[k][3]][1]:
            return None
    if not named or [bare(unnamed(x)) for x in a] != [bare(y) for y in b]:
        return None
    return f"{len(named)} deleted comment(s) shown without their author (confidential notes)"


RULES = [
    ("W4-MUC-5", admin_moderation_list),
    ("W4-MUC-2", hidden),
    ("W4-MUC-9", gone),
    ("W4-MUC-9", moderation_hides_deleted),
    ("W4-MUC-2", comic_list_hidden),
    ("W4-MUC-14", comic_list_order),
    ("W4-MUC-2", chapter_list_hidden),
    ("W4-MUC-17", chapter_list_order),
    ("W4-MUC-14", genre_list_order),
    ("W4-MUC-14", contributor_list_order),
    ("W4-MUC-8", malayalam_slug),
    ("W4-MUC-13", genre_refusal_code),
    ("W4-MUC-19", progress_list_body),
    ("W4-MUC-20", embedded_contributor_order),
    ("W4-MUC-17", page_list_order),
    ("W4-MUC-2", deleted_comment_author),
] + WRITES
