"""Wave 4c, muComics (`mc:`): the reader, comment, upload, chapter and page writes that `comics_writes` sends.

- Reader: likes and bookmarks (a repeat answers 409; the counters move, never below 0, W4-MUC-12), the status, the
  dashboard lists and reading progress (bad chapters and pages, a list body W4-MUC-19).
- Comments: lists of a draft, an archived chapter and a deleted comic (W4-MUC-2, W4-MUC-9, W4-MUC-18), replies
  and their refusals, edits and deletes by the author, a burst of eleven creates from one account in one request
  (`comics_even.flood` sends the first ten; W4-MUC-4; every other account stays under Rust's ten creates a minute,
  so only the burst meets the limit), and moderation by the Comic Admin and by an Admin (W4-MUC-5). Each comment
  both servers make waits a second first (`comics_even.spaced`), so no two share a `created_at` second.
- Uploads (`chapters/upload-url/`, a PNG stored by each server in its local media folder): each target, a missing
  target (W4-MUC-3), refusals. Keys a request needs come from the `uploaded` hook, so each server gets one of its
  own; a free relative key or an outside URL is W4-MUC-3.
- Chapters and pages: reads of drafts and of a deleted comic's rows, creates (numbers a deleted row holds,
  W4-MUC-7; slugs W4-MUC-8), edits, a reorder that keeps the order and one that swaps two pages (W4-MUC-6),
  register, moving a page into another chapter (W4-MUC-1), unarchive (W4-MUC-10) and the creator steps.
"""

from __future__ import annotations

from .c_common import UPLOAD, mark, multipart, nth, png
from .comics_even import flood, spaced, unburst

PDF = b"%PDF-1.4\n1 0 obj<</Type/Catalog>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF\n"


def reader_requests(add, fx: dict, seed: int) -> None:
    c, ch, nope = fx["comic"], fx["chapter"], fx["nope"]
    p = c["p"]
    for kind in ("likes", "bookmarks"):
        add(f"w {kind} add", "POST", f"reader/comics/{p}/{kind}/", "reader")
        add(f"w {kind} add again", "POST", f"reader/comics/{p}/{kind}/", "reader")
        add(f"w {kind} add held", "POST", f"reader/comics/{p}/{kind}/", "reader2")
        add(f"w {kind} add draft", "POST", f"reader/comics/{c['d']}/{kind}/", "reader")
        add(f"w {kind} add deleted", "POST", f"reader/comics/{c['x']}/{kind}/", "reader")
        add(f"w {kind} add unknown", "POST", f"reader/comics/{nope}/{kind}/", "reader")
        add(f"w {kind} add anon", "POST", f"reader/comics/{p}/{kind}/", None)
        add(f"w {kind} status", "GET", f"reader/comics/{p}/interaction-status/", "reader")
        add(f"w {kind} remove", "DELETE", f"reader/comics/{p}/{kind}/", "reader")
        add(f"w {kind} remove again", "DELETE", f"reader/comics/{p}/{kind}/", "reader")
        add(f"w {kind} remove held", "DELETE", f"reader/comics/{p}/{kind}/", "reader2")
        add(f"w {kind} remove at zero", "DELETE", f"reader/comics/{p}/{kind}/", "stranger")
    add("w status none", "GET", f"reader/comics/{p}/interaction-status/", "stranger")
    add("w status deleted", "GET", f"reader/comics/{c['x']}/interaction-status/", "reader2")
    pr = f"reader/comics/{p}/progress/"
    page = nth((2, 3), seed)
    add("w progress save", "PUT", pr, "reader", {"last_chapter_id": ch["p1"], "last_page_number": page})
    add("w progress update", "PUT", pr, "reader", {"last_chapter_id": ch["p1"], "last_page_number": 1})
    add("w progress chapter only", "PUT", pr, "reader2", {"last_chapter_id": ch["p1"]})
    add("w progress empty", "PUT", pr, "stranger", {})
    add("w progress page without chapter", "PUT", pr, "reader", {"last_page_number": 1})
    add("w progress draft chapter", "PUT", pr, "reader", {"last_chapter_id": ch["p2"], "last_page_number": 1})
    add("w progress other comic chapter", "PUT", pr, "reader", {"last_chapter_id": ch["q1"]})
    add("w progress deleted page", "PUT", pr, "reader", {"last_chapter_id": ch["p1"], "last_page_number": 4})
    add("w progress unknown page", "PUT", pr, "reader", {"last_chapter_id": ch["p1"], "last_page_number": 99})
    add("w progress text page", "PUT", pr, "reader", {"last_chapter_id": ch["p1"], "last_page_number": "two"})
    add("w progress list body", "PUT", pr, "reader", [ch["p1"], 1])
    add("w progress draft comic", "PUT", f"reader/comics/{c['d']}/progress/", "reader", {})
    add("w progress anon", "PUT", pr, None, {"last_chapter_id": ch["p1"]})
    add("w progress read", "GET", pr, "reader")
    add("w progress read none", "GET", f"reader/comics/{c['q']}/progress/", "reader")
    for who in ("reader", "reader2"):
        add(f"w me {who}", "GET", "reader/me/", who)
        add(f"w me bookmarks {who}", "GET", "reader/me/bookmarks/", who)
        add(f"w me progress {who}", "GET", "reader/me/progress/", who)
    add("w me progress page 2", "GET", "reader/me/progress/?perPage=1&pageIndex=2", "reader2")


def comment_requests(add, fx: dict, seed: int) -> None:
    m, c, ch, o, nope = f"{mark(seed)} mc", fx["comic"], fx["chapter"], fx["comment"], fx["nope"]
    p = c["p"]
    say = lambda text: {"message": f"{m} {text}"}  # noqa: E731
    for who in (None, "reader", "editor"):
        tag = who or "anon"
        add(f"w comments comic {tag}", "GET", f"comments/comic/{p}/list/", who)
        add(f"w comments draft {tag}", "GET", f"comments/comic/{c['d']}/list/", who)
        add(f"w comments archived chapter {tag}", "GET", f"comments/chapter/{ch['p3']}/list/", who)
    add("w comments deleted comic", "GET", f"comments/comic/{c['x']}/list/", "reader")
    add("w comments deleted comic chapter", "GET", f"comments/chapter/{ch['x1']}/list/", "reader")
    add("w comments deleted chapter", "GET", f"comments/chapter/{ch['p4']}/list/", "reader")
    add("w comments chapter", "GET", f"comments/chapter/{ch['p1']}/list/", None)
    add("w comments page 2", "GET", f"comments/comic/{p}/list/?perPage=1&pageIndex=2", "reader")
    add("w comments sort", "GET", f"comments/comic/{p}/list/?sortBy=-created_at", "reader")
    add("w comments unknown", "GET", f"comments/comic/{nope}/list/", "reader")
    on, onc = f"comments/comic/{p}/create/", f"comments/chapter/{ch['p1']}/create/"
    spaced(add("w comment create", "POST", on, "reader", say(nth(("hello", "namaskaram"), seed))))
    spaced(add("w comment reply", "POST", on, "creator", {**say("a reply"), "parent_id": o["c1"]}))
    add("w comment reply to reply", "POST", on, "reader", {**say("deeper"), "parent_id": o["c2"]})
    add("w comment reply other comic", "POST", on, "writer", {**say("elsewhere"), "parent_id": o["c5"]})
    add("w comment reply deleted", "POST", on, "writer", {**say("to a ghost"), "parent_id": o["c4"]})
    add("w comment reply chapter comment", "POST", on, "writer", {**say("wrong door"), "parent_id": o["c3"]})
    add("w comment reply unknown", "POST", on, "writer", {**say("nobody"), "parent_id": nope})
    add("w comment blank", "POST", on, "reader", {"message": "   "})
    add("w comment too long", "POST", on, "reader", {"message": m + "x" * 2000})
    add("w comment anon", "POST", on, None, say("anon"))
    add("w comment on draft", "POST", f"comments/comic/{c['d']}/create/", "stranger", say("on a draft"))
    add("w comment on archived", "POST", f"comments/comic/{c['a']}/create/", "stranger", say("on an archive"))
    add("w comment on deleted", "POST", f"comments/comic/{c['x']}/create/", "author2", say("on a deleted comic"))
    spaced(add("w comment chapter", "POST", onc, "reader2", say("on chapter one")))
    spaced(add("w comment chapter reply", "POST", onc, "reader", {**say("chapter reply"), "parent_id": o["c3"]}))
    add("w comment chapter reply comic comment", "POST", onc, "reader", {**say("mixed"), "parent_id": o["c1"]})
    add("w comment archived chapter", "POST", f"comments/chapter/{ch['p3']}/create/", "stranger", say("archived"))
    add("w comment draft chapter", "POST", f"comments/chapter/{ch['p2']}/create/", "stranger", say("draft"))
    add("w comment deleted comic chapter", "POST", f"comments/chapter/{ch['x1']}/create/", "author2", say("ghost"))
    add("w comment deleted chapter", "POST", f"comments/chapter/{ch['p4']}/create/", "author2", say("deleted"))
    burst = add("w comment burst", "POST", on, "newbie", say("burst"))
    burst["before"], burst["after"] = flood(fx, burst, 10), lambda args: unburst(args, p, fx["newbie"][0])
    add("w comment edit", "PATCH", f"comments/{o['c1']}/", "reader", say("edited"))
    add("w comment edit not author", "PATCH", f"comments/{o['c1']}/", "creator", say("not mine"))
    add("w comment edit deleted", "PATCH", f"comments/{o['c4']}/", "reader2", say("revive"))
    add("w comment edit blank", "PATCH", f"comments/{o['c1']}/", "reader", {"message": ""})
    add("w comment edit anon", "PATCH", f"comments/{o['c1']}/", None, say("anon"))
    add("w comment delete not author", "DELETE", f"comments/{o['c3']}/", "reader")
    add("w comment delete", "DELETE", f"comments/{o['c3']}/", "reader2")
    add("w comment delete again", "DELETE", f"comments/{o['c3']}/", "reader2")
    add("w comment delete parent", "DELETE", f"comments/{o['c1']}/", "reader")
    add("w comments after delete", "GET", f"comments/comic/{p}/list/", "reader")
    mod = "comments/admin/"
    for who in ("cadmin", "admin", "stranger"):
        add(f"w moderation list {who}", "GET", mod, who)
    for tag, q in (("comic", f"comic_id={p}"), ("chapter", f"chapter_id={ch['p1']}"),
                   ("user", f"user_id={fx['reader'][0]}"), ("with deleted", "include_deleted=true"),
                   ("deleted only", "deleted_only=true"), ("page 2", "perPage=2&pageIndex=2"),
                   ("unknown comic", f"comic_id={nope}")):
        add(f"w moderation list {tag}", "GET", f"{mod}?{q}", "cadmin")
    add("w moderation remove", "DELETE", f"{mod}{o['c2']}/", "cadmin")
    add("w moderation remove again", "DELETE", f"{mod}{o['c2']}/", "cadmin")
    add("w moderation remove by admin", "DELETE", f"{mod}{o['c5']}/", "admin")
    add("w moderation remove by learner", "DELETE", f"{mod}{o['c6']}/", "stranger")
    add("w moderation remove unknown", "DELETE", f"{mod}{nope}/", "cadmin")
    add("w moderation list after", "GET", f"{mod}?include_deleted=true", "cadmin")


def upload_requests(add, fx: dict, seed: int) -> None:
    c, ch, nope = fx["comic"], fx["chapter"], fx["nope"]
    u = "chapters/upload-url/"
    file = lambda data=None, name="w4c.png", kind="image/png": {"file": (name, kind, data or png(seed))}  # noqa: E731
    send = lambda name, who, fields, files: add(name, "POST", u, who, **multipart(fields, files))  # noqa: E731
    send("w upload comic", "creator", {"comic_id": c["p"]}, file())
    send("w upload chapter", "editor", {"chapter_id": ch["p1"]}, file())
    send("w upload both", "creator", {"chapter_id": ch["p1"], "comic_id": c["p"]}, file())
    send("w upload pdf", "creator", {"chapter_id": ch["p2"]}, file(PDF, "w4c.pdf", "application/pdf"))
    send("w upload no target", "creator", {}, file())
    send("w upload no target admin", "admin", {}, file())
    send("w upload no target learner", "stranger", {}, file())
    send("w upload by learner", "stranger", {"comic_id": c["p"]}, file())
    send("w upload by writer", "writer", {"comic_id": c["p"]}, file())
    send("w upload by admin", "admin", {"comic_id": c["q"]}, file())
    send("w upload archived chapter", "creator", {"chapter_id": ch["p3"]}, file())
    send("w upload deleted comic chapter", "creator", {"chapter_id": ch["x1"]}, file())
    send("w upload deleted chapter", "creator", {"chapter_id": ch["p4"]}, file())
    send("w upload deleted comic", "creator", {"comic_id": c["x"]}, file())
    send("w upload mismatch", "creator", {"chapter_id": ch["p1"], "comic_id": c["d"]}, file())
    send("w upload unknown chapter", "creator", {"chapter_id": nope}, file())
    send("w upload no file", "creator", {"comic_id": c["p"]}, {})
    send("w upload not an image", "creator", {"comic_id": c["p"]}, file(b"plain text, not a picture"))
    send("w upload anon", None, {"comic_id": c["p"]}, file())


def chapter_requests(add, up, fx: dict, seed: int) -> None:
    m, c, ch, nope = f"{mark(seed)} mc", fx["comic"], fx["chapter"], fx["nope"]
    p, name = c["p"], nth(("dawn", "dusk"), seed)
    upload_requests(add, fx, seed)
    lst = f"chapters/?comic_id={p}"
    for who in (None, "stranger", "editor"):
        tag = who or "anon"
        add(f"w chapters {tag}", "GET", lst, who)
        add(f"w chapter draft {tag}", "GET", f"chapters/{ch['p2']}/", who)
        add(f"w pages draft {tag}", "GET", f"chapters/{ch['p2']}/pages/", who)
    for tag, q in (("draft", "&status=draft"), ("bad status", "&status=bad"), ("search", f"&search=chapter p{seed}"),
                   ("sort", "&sortBy=-chapter_number"), ("page 2", "&perPage=2&pageIndex=2&sortBy=chapter_number")):
        add(f"w chapters {tag}", "GET", lst + q, "editor")
    add("w chapters no comic", "GET", "chapters/", "editor")
    add("w chapters unknown comic", "GET", f"chapters/?comic_id={nope}", "editor")
    add("w chapters deleted comic", "GET", f"chapters/?comic_id={c['x']}", "creator")
    add("w chapter published", "GET", f"chapters/{ch['p1']}/", None)
    add("w chapter deleted", "GET", f"chapters/{ch['p4']}/", "creator")
    add("w chapter of deleted comic", "GET", f"chapters/{ch['x1']}/", "creator")
    add("w pages", "GET", f"chapters/{ch['p1']}/pages/", None)
    add("w pages sort", "GET", f"chapters/{ch['p1']}/pages/?sortBy=-page_number", None)
    add("w pages page 2", "GET", f"chapters/{ch['p1']}/pages/?perPage=2&pageIndex=2", None)
    add("w pages of deleted comic", "GET", f"chapters/{ch['x1']}/pages/", "creator")
    new = {"comic": p, "title": f"{m} chapter {name}", "description": f"{m} a new chapter", "chapter_number": 5}
    add("w chapter create", "POST", "chapters/", "editor", new)
    add("w chapter create taken number", "POST", "chapters/", "editor",
        {**new, "title": f"{m} one", "chapter_number": 1})
    add("w chapter create deleted number", "POST", "chapters/", "editor",
        {**new, "title": f"{m} four", "chapter_number": 4})
    add("w chapter create same title", "POST", "chapters/", "creator",
        {**new, "title": f"{m} chapter p1", "chapter_number": 6})
    add("w chapter create half", "POST", "chapters/", "creator", {**new, "title": f"{m} half", "chapter_number": "1.5"})
    add("w chapter create negative", "POST", "chapters/", "creator", {**new, "chapter_number": -1})
    up(add("w chapter create upload cover", "POST", "chapters/", "editor",
           {**new, "title": f"{m} covered", "chapter_number": 7, "cover_image_key": UPLOAD.format(0)}),
       {"comic_id": p})
    add("w chapter create url cover", "POST", "chapters/", "editor",
        {**new, "title": f"{m} url", "chapter_number": 8, "cover_image_key": "https://example.com/w4c/ch.png"})
    add("w chapter create by writer", "POST", "chapters/", "writer", {**new, "chapter_number": 9})
    add("w chapter create by admin", "POST", "chapters/", "admin", {**new, "title": f"{m} admin", "chapter_number": 10})
    add("w chapter create no comic", "POST", "chapters/", "editor", {"title": f"{m} lost", "chapter_number": 11})
    add("w chapter create deleted comic", "POST", "chapters/", "creator", {**new, "comic": c["x"], "chapter_number": 2})
    add("w chapter create anon", "POST", "chapters/", None, new)
    p2 = f"chapters/{ch['p2']}/"
    add("w chapter edit", "PATCH", p2, "editor", {"title": f"{m} chapter p2 {name}", "description": f"{m} edited"})
    add("w chapter edit taken number", "PATCH", p2, "editor", {"chapter_number": 1})
    add("w chapter edit move", "PATCH", p2, "editor", {"comic": c["d"]})
    add("w chapter edit free key", "PATCH", p2, "editor", {"cover_image_key": f"comics/chapters/w4c{seed}-c.png"})
    add("w chapter edit by learner", "PATCH", p2, "stranger", {"description": f"{m} mine"})
    add("w chapter edit archived", "PATCH", f"chapters/{ch['p3']}/", "creator", {"description": f"{m} frozen"})
    page_requests(add, up, fx, seed)
    add("w chapter publish by editor", "POST", f"{p2}publish/", "editor")
    add("w chapter publish archived", "POST", f"chapters/{ch['p3']}/publish/", "creator")
    add("w chapter publish", "POST", f"{p2}publish/", "creator")
    add("w chapter publish again", "POST", f"{p2}publish/", "creator")
    add("w chapter archive by learner", "POST", f"{p2}archive/", "stranger")
    add("w chapter archive", "POST", f"chapters/{ch['p1']}/archive/", "creator")
    add("w chapter archive again", "POST", f"chapters/{ch['p1']}/archive/", "creator")
    add("w chapter unarchive by editor", "POST", f"chapters/{ch['p3']}/unarchive/", "editor")
    add("w chapter unarchive", "POST", f"chapters/{ch['p3']}/unarchive/", "creator")
    add("w chapter unarchive draft", "POST", f"chapters/{ch['d1']}/unarchive/", "creator")
    add("w chapter publish by admin", "POST", f"chapters/{ch['d1']}/publish/", "admin")
    add("w chapter delete by editor", "DELETE", p2, "editor")
    add("w chapter delete", "DELETE", p2, "creator")
    add("w chapter delete again", "DELETE", p2, "creator")
    add("w chapters after", "GET", lst, "creator")


def page_requests(add, up, fx: dict, seed: int) -> None:
    ch, pg, nope = fx["chapter"], fx["page"], fx["nope"]
    p1, p2 = f"chapters/{ch['p1']}/pages/", f"chapters/{ch['p2']}/pages/"
    order = lambda *pairs: {"page_orders": [{"id": pg[k], "page_number": n} for k, n in pairs]}  # noqa: E731
    keep = order(("pg1", 1), ("pg2", 2), ("pg3", 3))
    add("w reorder keep", "POST", f"{p1}reorder/", "editor", keep)
    add("w reorder missing page", "POST", f"{p1}reorder/", "editor", order(("pg1", 2), ("pg2", 1)))
    add("w reorder duplicate id", "POST", f"{p1}reorder/", "editor", order(("pg1", 1), ("pg1", 2), ("pg3", 3)))
    add("w reorder duplicate number", "POST", f"{p1}reorder/", "editor", order(("pg1", 1), ("pg2", 1), ("pg3", 3)))
    add("w reorder zero", "POST", f"{p1}reorder/", "editor", order(("pg1", 0), ("pg2", 2), ("pg3", 3)))
    add("w reorder text number", "POST", f"{p1}reorder/", "editor",
        {"page_orders": [{"id": pg["pg1"], "page_number": "2"}, {"id": pg["pg2"], "page_number": 1},
                         {"id": pg["pg3"], "page_number": 3}]})
    add("w reorder other chapter page", "POST", f"{p1}reorder/", "editor", order(("pg1", 1), ("pg5", 2), ("pg3", 3)))
    add("w reorder empty", "POST", f"{p1}reorder/", "editor", {"page_orders": []})
    add("w reorder by learner", "POST", f"{p1}reorder/", "stranger", keep)
    add("w reorder archived", "POST", f"chapters/{ch['p3']}/pages/reorder/", "creator", {"page_orders": []})
    swap = nth(((("pg1", 2), ("pg2", 1), ("pg3", 3)), (("pg1", 3), ("pg2", 2), ("pg3", 1))), seed)
    add("w reorder swap", "POST", f"{p1}reorder/", "editor", order(*swap))
    up(add("w page create", "POST", p2, "editor", {"page_number": 3, "image_key": UPLOAD.format(0)}),
       {"chapter_id": ch["p2"]})
    up(add("w page create deleted number", "POST", p2, "editor", {"page_number": 2, "image_key": UPLOAD.format(0)}),
       {"chapter_id": ch["p2"]})
    up(add("w page create taken number", "POST", p2, "editor", {"page_number": 1, "image_key": UPLOAD.format(0)}),
       {"chapter_id": ch["p2"]})
    up(add("w page create zero", "POST", p2, "editor", {"page_number": 0, "image_key": UPLOAD.format(0)}),
       {"chapter_id": ch["p2"]})
    add("w page create url", "POST", p2, "editor", {"page_number": 9, "image_key": "https://example.com/w4c/9.png"})
    add("w page create free key", "POST", p2, "editor",
        {"page_number": 10, "image_key": f"comics/chapters/w4c{seed}-10.png"})
    add("w page create bad key", "POST", p2, "editor", {"page_number": 11, "image_key": "x.html#.png"})
    add("w page create no image", "POST", p2, "editor", {"page_number": 12})
    add("w page create by learner", "POST", p2, "stranger",
        {"page_number": 13, "image_key": "https://example.com/a.png"})
    add("w page create archived", "POST", f"chapters/{ch['p3']}/pages/", "creator",
        {"page_number": 1, "image_key": "https://example.com/a.png"})
    add("w page create deleted comic", "POST", f"chapters/{ch['x1']}/pages/", "creator",
        {"page_number": 2, "image_key": "https://example.com/a.png"})
    reg = lambda k: f"chapters/{ch[k]}/pages/register/"  # noqa: E731
    up(add("w register", "POST", reg("d1"), "creator", {"image_keys": [UPLOAD.format(0), UPLOAD.format(1)]}),
       {"chapter_id": ch["d1"]}, n=2)
    up(add("w register after deleted", "POST", reg("p1"), "editor", {"image_keys": [UPLOAD.format(0)]}),
       {"chapter_id": ch["p1"]})
    add("w register free key", "POST", reg("p2"), "editor", {"image_keys": [f"comics/chapters/w4c{seed}-r.png"]})
    add("w register url", "POST", reg("p2"), "editor", {"image_keys": ["https://example.com/w4c/r.png"]})
    add("w register empty", "POST", reg("p2"), "editor", {"image_keys": []})
    add("w register not a list", "POST", reg("p2"), "editor", {"image_keys": "comics/chapters/a.png"})
    add("w register by learner", "POST", reg("p2"), "stranger", {"image_keys": ["https://example.com/a.png"]})
    add("w register archived", "POST", reg("p3"), "creator", {"image_keys": ["https://example.com/a.png"]})
    add("w pages after register", "GET", f"chapters/{ch['d1']}/pages/", "creator")
    one = lambda k: f"chapters/pages/{pg[k]}/"  # noqa: E731
    add("w page edit number", "PATCH", one("pg3"), "editor", {"page_number": 7})
    add("w page edit taken number", "PATCH", one("pg3"), "editor", {"page_number": 2})
    add("w page edit free key", "PATCH", one("pg3"), "editor", {"image_key": f"comics/chapters/w4c{seed}-e.png"})
    up(add("w page edit upload", "PATCH", one("pg3"), "editor", {"image_key": UPLOAD.format(0)}),
       {"chapter_id": ch["p1"]})
    add("w page edit other comic", "PATCH", one("pg7"), "editor", {"page_number": 5})
    add("w page edit deleted comic", "PATCH", one("pg6"), "creator", {"page_number": 5})
    add("w page edit deleted", "PATCH", one("pg4"), "creator", {"page_number": 6})
    add("w page edit by learner", "PATCH", one("pg3"), "stranger", {"page_number": 8})
    add("w page move chapter", "PATCH", one("pg3"), "editor", {"chapter": ch["q1"]})
    add("w page delete by learner", "DELETE", one("pg2"), "stranger")
    add("w page delete", "DELETE", one("pg2"), "editor")
    add("w page delete again", "DELETE", one("pg2"), "editor")
    add("w page delete deleted comic", "DELETE", one("pg6"), "creator")
    add("w page delete unknown", "DELETE", f"chapters/pages/{nope}/", "editor")
    add("w pages after", "GET", p1, "editor")
    add("w pages q after move", "GET", f"chapters/{ch['q1']}/pages/", "author2")

