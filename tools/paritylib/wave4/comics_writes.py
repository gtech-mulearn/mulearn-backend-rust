"""Wave 4c, muComics (`mc:`), the write phase on `comics_core.setup_mc`'s rows, in this order: genres (create, edit,
deactivate, reinstate; W4-MUC-13 on the create refusals), comics (create by an Admin for a creator, slugs W4-MUC-8,
covers W4-MUC-3, edits by the creator and an editor, reads by each kind of caller W4-MUC-2), contributors and genre
links, then `comics_chapters` (the reader, comments and moderation, uploads, chapters, pages), then the lifecycle
steps: publish, archive, unarchive and delete by the creator and by an Admin (W4-MUC-11), and what a deleted comic
still shows (W4-MUC-9). After a step that only one server takes, `comics_even.even_mc` copies the other copy's
rows over (the Admin's chain of steps on Q only after its last one), so later requests start alike. Every
request checks `mc`; the last one removes what the seed made.
"""

from __future__ import annotations

from .c_common import NEW, UPLOAD, adder, chain, mark, nth, uploaded
from .comics_chapters import chapter_requests, comment_requests, reader_requests
from .comics_core import C, forget_mc
from .comics_even import even_mc

# Each server's own: upload targets and keys, and the time it saved a reading position (`last_read_at`: Django
# answers before Rust, so the two stamps fall a second apart now and then).
MASK = NEW + (r"\.response(.*\.)?(upload_url|image_key|cover_image_key|last_read_at)",)
UPLOAD_PATH = C + "chapters/upload-url/"


def mc_write_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    base = adder(reqs, "mc:", C, fx, seed, check=("mc",))
    add = lambda *a, **kw: base(*a, **{"mask": MASK, **kw})  # noqa: E731

    def up(req: dict, fields: dict, n: int = 1) -> dict:
        req["before"] = uploaded(fx, req, UPLOAD_PATH, fields, n)
        return req

    genre_requests(add, fx, seed)
    comic_requests(add, up, fx, seed)
    contributor_requests(add, fx, seed)
    reader_requests(add, fx, seed)
    comment_requests(add, fx, seed)
    chapter_requests(add, up, fx, seed)
    lifecycle_requests(add, fx, seed)
    even_mc(reqs, seed)
    reqs[-1]["after"] = chain(reqs[-1].get("after"), lambda args: forget_mc(args, fx, seed))
    return reqs


def genre_requests(add, fx: dict, seed: int) -> None:
    m, g, nope = f"{mark(seed)} mc", fx["genre"], fx["nope"]
    new = nth(("Mystery", "Fantasy"), seed)
    add("w genre create", "POST", "comics/genres/", "admin", {"name": f"{m} {new}"})
    add("w genre create padded", "POST", "comics/genres/", "admin", {"name": f"  {m} {new} Two  "})
    add("w genre create taken", "POST", "comics/genres/", "admin", {"name": f"{m} Action"})
    add("w genre create blank", "POST", "comics/genres/", "admin", {"name": "   "})
    add("w genre create no name", "POST", "comics/genres/", "admin", {})
    add("w genre create by learner", "POST", "comics/genres/", "stranger", {"name": f"{m} Learner"})
    add("w genre create anon", "POST", "comics/genres/", None, {"name": f"{m} Anon"})
    add("w genre one", "GET", f"comics/genres/{g['g1']}/", "admin")
    add("w genre one inactive by learner", "GET", f"comics/genres/{g['g2']}/", "stranger")
    add("w genre one unknown", "GET", f"comics/genres/{nope}/", "admin")
    add("w genre rename", "PATCH", f"comics/genres/{g['g3']}/", "admin", {"name": f"{m} Drama {new}"})
    add("w genre rename taken", "PATCH", f"comics/genres/{g['g1']}/", "admin", {"name": f"{m} Noir"})
    add("w genre rename unknown", "PATCH", f"comics/genres/{nope}/", "admin", {"name": f"{m} Nope"})
    add("w genre rename by learner", "PATCH", f"comics/genres/{g['g1']}/", "stranger", {"name": f"{m} Mine"})
    add("w genre deactivate", "DELETE", f"comics/genres/{g['g3']}/", "admin")
    add("w genre deactivate again", "DELETE", f"comics/genres/{g['g3']}/", "admin")
    add("w genre deactivate by learner", "DELETE", f"comics/genres/{g['g1']}/", "stranger")
    add("w genre list inactive", "GET", "comics/genres/?is_active=false", "admin")
    add("w genre reinstate", "POST", f"comics/genres/{g['g3']}/reinstate/", "admin")
    add("w genre reinstate active", "POST", f"comics/genres/{g['g1']}/reinstate/", "admin")
    add("w genre reinstate by learner", "POST", f"comics/genres/{g['g2']}/reinstate/", "stranger")
    add("w genre list anon", "GET", "comics/genres/", None)
    add("w genre list search", "GET", f"comics/genres/?search={new}", "admin")
    add("w genre list sort", "GET", "comics/genres/?sortBy=-name", "admin")
    add("w genre list page 2", "GET", "comics/genres/?perPage=2&pageIndex=2&sortBy=name", "admin")


def comic_requests(add, up, fx: dict, seed: int) -> None:
    m, c, mu = f"{mark(seed)} mc", fx["comic"], lambda k: fx[k][1]  # noqa: E731
    name = nth(("orbit", "harbour"), seed)
    new = {"title": f"{m} new {name}", "description": f"{m} new comic", "creator_muid": mu("creator")}
    add("w comic create", "POST", "comics/", "admin", new)
    add("w comic create same title", "POST", "comics/", "admin", {**new, "creator_muid": mu("author2")})
    add("w comic create malayalam", "POST", "comics/", "admin",
        {"title": "മലയാളം കോമിക്", "description": f"{m} malayalam", "creator_muid": mu("newbie")})
    up(add("w comic create upload cover", "POST", "comics/", "admin",
           {**new, "title": f"{m} covered {name}", "cover_image_key": UPLOAD.format(0)}), {"comic_id": c["q"]})
    add("w comic create url cover", "POST", "comics/", "admin",
        {**new, "title": f"{m} url cover", "cover_image_key": "https://example.com/w4c/cover.png"})
    add("w comic create free key", "POST", "comics/", "admin",
        {**new, "title": f"{m} free key", "cover_image_key": f"comics/chapters/w4c{seed}-free.png"})
    add("w comic create bad key", "POST", "comics/", "admin",
        {**new, "title": f"{m} bad key", "cover_image_key": "../secret.png"})
    add("w comic create no creator", "POST", "comics/", "admin", {"title": f"{m} nobody"})
    add("w comic create unknown creator", "POST", "comics/", "admin", {**new, "creator_muid": "nobody@mulearn"})
    add("w comic create blank title", "POST", "comics/", "admin", {**new, "title": "  "})
    add("w comic create by creator", "POST", "comics/", "creator", {**new, "title": f"{m} self"})
    add("w comic create anon", "POST", "comics/", None, new)
    p, d = c["p"], c["d"]
    add("w comic edit by editor", "PATCH", f"comics/{p}/", "editor", {"description": f"{m} edited by the editor"})
    add("w comic edit by writer", "PATCH", f"comics/{p}/", "writer", {"description": f"{m} by the writer"})
    add("w comic edit by admin", "PATCH", f"comics/{p}/", "admin", {"description": f"{m} by an admin"})
    add("w comic edit anon", "PATCH", f"comics/{p}/", None, {"description": f"{m} anon"})
    add("w comic rename", "PATCH", f"comics/{d}/", "creator", {"title": f"{m} comic d {name}"})
    add("w comic rename blank", "PATCH", f"comics/{d}/", "creator", {"title": ""})
    add("w comic edit url cover", "PATCH", f"comics/{p}/", "creator",
        {"cover_image_key": "https://example.com/w4c/p.png"})
    add("w comic edit free key", "PATCH", f"comics/{p}/", "creator",
        {"cover_image_key": f"comics/chapters/w4c{seed}-other.png"})
    up(add("w comic edit upload cover", "PATCH", f"comics/{p}/", "creator", {"cover_image_key": UPLOAD.format(0)}),
       {"comic_id": p})
    add("w comic edit no cover", "PATCH", f"comics/{d}/", "creator", {"cover_image_key": None})
    add("w comic edit deleted", "PATCH", f"comics/{c['x']}/", "creator", {"description": f"{m} gone"})
    for who in (None, "stranger", "editor", "creator", "admin"):
        tag = who or "anon"
        add(f"w comic list {tag}", "GET", "comics/", who)
        add(f"w comic draft {tag}", "GET", f"comics/{d}/", who)
        add(f"w comic archived {tag}", "GET", f"comics/{c['a']}/", who)
    add("w comic deleted", "GET", f"comics/{c['x']}/", "creator")
    add("w comic list status draft", "GET", "comics/?status=draft", "stranger")
    add("w comic list status archived", "GET", "comics/?status=archived", "creator")
    add("w comic list genre", "GET", f"comics/?genre={fx['gslug']['g1']}", None)
    add("w comic list genres", "GET", f"comics/?genre={fx['gslug']['g1']},{fx['gslug']['g3']}", "admin")
    add("w comic list inactive genre", "GET", f"comics/?genre={fx['gslug']['g2']}", "admin")
    add("w comic list search", "GET", f"comics/?search={name}", "admin")
    add("w comic list sort", "GET", "comics/?sortBy=-title&search=comic", "admin")  # no two titles alike
    add("w comic list page 2", "GET", "comics/?perPage=2&pageIndex=2&sortBy=title", "admin")


def contributor_requests(add, fx: dict, seed: int) -> None:
    c, ln, mu, nope = fx["comic"], fx["link"], lambda k: fx[k][1], fx["nope"]  # noqa: E731
    p = c["p"]
    role = nth(("artist", "colorist"), seed)
    add("w contributors anon", "GET", f"comics/{p}/contributors/", None)
    add("w contributors role", "GET", f"comics/{p}/contributors/?role=editor", "reader")
    add("w contributors none of role", "GET", f"comics/{p}/contributors/?role=colorist", "reader")
    add("w contributors draft by learner", "GET", f"comics/{c['d']}/contributors/", "stranger")
    add("w contributors deleted", "GET", f"comics/{c['x']}/contributors/", "creator")
    add("w contributor add", "POST", f"comics/{p}/contributors/", "creator", {"muid": mu("reader"), "role": role})
    add("w contributor add again", "POST", f"comics/{p}/contributors/", "creator", {"muid": mu("reader"), "role": role})
    add("w contributor add creator role", "POST", f"comics/{p}/contributors/", "creator",
        {"muid": mu("reader"), "role": "creator"})
    add("w contributor add unknown", "POST", f"comics/{p}/contributors/", "creator",
        {"muid": "nobody@mulearn", "role": "writer"})
    add("w contributor add no role", "POST", f"comics/{p}/contributors/", "creator", {"muid": mu("reader")})
    add("w contributor add by admin", "POST", f"comics/{p}/contributors/", "admin",
        {"muid": mu("newbie"), "role": "editor"})
    add("w contributor add by editor", "POST", f"comics/{p}/contributors/", "editor",
        {"muid": mu("reader2"), "role": "writer"})
    add("w contributor add deleted comic", "POST", f"comics/{c['x']}/contributors/", "creator",
        {"muid": mu("reader"), "role": "writer"})
    add("w contributor role", "PATCH", f"comics/{p}/contributors/{ln['p-writer']}/", "creator", {"role": "artist"})
    add("w contributor role bad", "PATCH", f"comics/{p}/contributors/{ln['p-writer']}/", "creator", {"role": "boss"})
    add("w contributor role other comic", "PATCH", f"comics/{p}/contributors/{ln['d-editor']}/", "creator",
        {"role": "writer"})
    add("w contributor role by learner", "PATCH", f"comics/{p}/contributors/{ln['p-writer']}/", "stranger",
        {"role": "writer"})
    add("w contributor role creator link", "PATCH", f"comics/{p}/contributors/{ln['p-creator']}/", "creator",
        {"role": "editor"})
    add("w contributor remove by learner", "DELETE", f"comics/{p}/contributors/{ln['p-writer']}/", "stranger")
    add("w contributor remove", "DELETE", f"comics/{p}/contributors/{ln['p-writer']}/", "creator")
    add("w contributor remove again", "DELETE", f"comics/{p}/contributors/{ln['p-writer']}/", "creator")
    add("w contributor remove unknown", "DELETE", f"comics/{p}/contributors/{nope}/", "admin")
    add("w contributors after", "GET", f"comics/{p}/contributors/", "admin")
    g, gl = fx["genre"], fx["glink"]
    add("w genre link", "POST", f"comics/{p}/genres/", "editor", {"genre_id": g["g3"]})
    add("w genre link again", "POST", f"comics/{p}/genres/", "editor", {"genre_id": g["g3"]})
    add("w genre link inactive", "POST", f"comics/{p}/genres/", "creator", {"genre_id": g["g2"]})
    add("w genre link unknown", "POST", f"comics/{p}/genres/", "creator", {"genre_id": nope})
    add("w genre link by admin", "POST", f"comics/{c['d']}/genres/", "admin", {"genre_id": g["g3"]})
    add("w genre link by reader", "POST", f"comics/{p}/genres/", "reader", {"genre_id": g["g1"]})
    add("w genre link deleted comic", "POST", f"comics/{c['x']}/genres/", "creator", {"genre_id": g["g1"]})
    add("w genre unlink other comic", "DELETE", f"comics/{p}/genres/{gl['d-g1']}/", "creator")
    add("w genre unlink by reader", "DELETE", f"comics/{p}/genres/{gl['p-g1']}/", "reader")
    add("w genre unlink", "DELETE", f"comics/{p}/genres/{gl['p-g1']}/", "admin")
    add("w genre unlink again", "DELETE", f"comics/{p}/genres/{gl['p-g1']}/", "admin")
    add("w comic detail genres", "GET", f"comics/{p}/", "reader")


def lifecycle_requests(add, fx: dict, seed: int) -> None:
    c, ch = fx["comic"], fx["chapter"]
    p, d, a, q = c["p"], c["d"], c["a"], c["q"]
    add("w comic publish by editor", "POST", f"comics/{d}/publish/", "editor")
    add("w comic publish", "POST", f"comics/{d}/publish/", "creator")
    add("w comic publish again", "POST", f"comics/{d}/publish/", "creator")
    add("w comic publish deleted", "POST", f"comics/{c['x']}/publish/", "creator")
    add("w comic unarchive not archived", "POST", f"comics/{p}/unarchive/", "creator")
    add("w comic unarchive by learner", "POST", f"comics/{a}/unarchive/", "stranger")
    add("w comic unarchive", "POST", f"comics/{a}/unarchive/", "creator")
    add("w comic publish unarchived", "POST", f"comics/{a}/publish/", "creator")
    add("w comic archive by editor", "POST", f"comics/{p}/archive/", "editor")
    add("w comic archive", "POST", f"comics/{p}/archive/", "creator")
    add("w comic archive again", "POST", f"comics/{p}/archive/", "creator")
    add("w comic list after archive", "GET", "comics/", None)
    add("w comic delete by editor", "DELETE", f"comics/{d}/", "editor")
    add("w comic delete", "DELETE", f"comics/{d}/", "creator")
    add("w comic delete again", "DELETE", f"comics/{d}/", "creator")
    d1 = ch["d1"]
    add("w deleted comic chapter", "GET", f"chapters/{d1}/", "creator")
    add("w deleted comic chapters", "GET", f"chapters/?comic_id={d}", "creator")
    add("w deleted comic pages", "GET", f"chapters/{d1}/pages/", "creator")
    add("w deleted comic chapter edit", "PATCH", f"chapters/{d1}/", "creator", {"description": "after the delete"})
    add("w deleted comic chapter comment", "POST", f"comments/chapter/{d1}/create/", "reader",
        {"message": f"{mark(seed)} mc on a deleted comic"})
    add("w deleted comic comments", "GET", f"comments/comic/{d}/list/", "reader")
    add("w comic archive by admin", "POST", f"comics/{q}/archive/", "admin")
    add("w comic unarchive by admin", "POST", f"comics/{q}/unarchive/", "admin")
    add("w comic publish by admin", "POST", f"comics/{q}/publish/", "admin")
    add("w chapter archive by admin", "POST", f"chapters/{ch['q1']}/archive/", "admin")
    add("w chapter delete by admin", "DELETE", f"chapters/{ch['q1']}/", "admin")
    add("w comic delete by admin", "DELETE", f"comics/{q}/", "admin")
    add("w comic list end", "GET", "comics/", "admin")
