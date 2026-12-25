"""Wave 4c muComics (`mc:`) rules for the writes Rust answers or makes differently (`rules_comics` holds the
reads and `RULES`). Row changes are the `mc` rows of `comics_core.ROWS`.

- W4-MUC-3 `keys` (confidential notes): the requests in `KEYS`: Rust's 400 with the text the table names (under
  the field, or as the general message of a register) and no row changed; Django's 200 and its change read back
  (the key sent), or for the requests in `DJANGO_KEY` Django's own 400 and no row changed.
- W4-MUC-3 `upload_target` (confidential notes): the requests in `UPLOADS`: Rust's 400 `TARGET`; Django's answer
  in the table; no row changed.
- W4-MUC-4 `burst` (confidential notes): `w comment burst`: Rust's 429 with DRF's throttle text, its limit as the
  README gives it; Django's 200; the comments made (the burst account's on comic P, Django's one more, the
  request's) and P's count moved by each server's number of them.
- W4-MUC-5 `moderator_audit`: a removal both servers take: the same change, the comment marked deleted, and
  Rust's one added audit row `COMIC_COMMENT_REMOVE` naming the moderator and the comment's author.
- W4-MUC-5 `admin_removes`: an Admin's removal: Django's 403 role refusal and no change; Rust's 200, the comment
  marked deleted by the Admin (its comic's count may move), the audit row.
- W4-MUC-6 `reorder`: Django's 500 and no change; Rust's 400 for a text number and no change, or its 200 with
  each page of the chapter at the number sent.
- W4-MUC-7 `number_reuse`: a number a deleted chapter or page holds (Django's unique-set 400) or a register in a
  chapter with a deleted page (Django's 500), no Django change; Rust's 200: the new row at the number sent (a
  register: one above the chapter's highest number, deleted pages included) and the deleted row moved above
  that number, still deleted.
- W4-MUC-1 `page_chapter_fixed` (confidential notes): `w page move chapter`: Rust's 400 under `chapter` and no
  change; Django's 200 and its change read back.
- W4-MUC-10 `chapter_unarchive`: Django's 404 page (no such route) and no change; Rust's refusal (a non-creator,
  a chapter not archived) and no change, or its 200 with the archived chapter a draft and nothing else changed.
- W4-MUC-11 `admin_steps`: the creator's steps an Admin takes (`STEPS`): Django's 403 "Only the comic creator
  can ..." and no change; Rust's 200 naming the target, which is left in the step's state, updated by the
  Admin (a deleted chapter's pages deleted with it), nothing else changed.
"""

from __future__ import annotations

import re

from .c_common import slug
from .comics_core import CHAPTERS, COMICS, COMMENTS, PAGES
from .comics_facts import ROLE_TEXT, caller, change, fx, key_of, m, route, short, still
from .rules_answers import body, django_failed, general, rows_of, says, without

URL_TEXT = "File must be an uploaded file, not a URL."
KEY_TEXT = "File key must be an uploaded file."
KEYS = {"w comic create url cover": ("cover_image_key", URL_TEXT), "w comic create free key": ("cover_image_key", KEY_TEXT),
        "w comic edit url cover": ("cover_image_key", URL_TEXT), "w comic edit free key": ("cover_image_key", KEY_TEXT),
        "w chapter create url cover": ("cover_image_key", URL_TEXT), "w chapter edit free key": ("cover_image_key", KEY_TEXT),
        "w page create url": ("image_key", URL_TEXT), "w page create free key": ("image_key", KEY_TEXT),
        "w page edit free key": ("image_key", KEY_TEXT), "w register free key": (None, KEY_TEXT),
        "w register url": (None, URL_TEXT), "w comic create bad key": ("cover_image_key", KEY_TEXT),
        "w page create bad key": ("image_key", KEY_TEXT)}
DJANGO_KEY = {"w comic create bad key": ("cover_image_key", "File key must be a plain relative path."),
              "w page create bad key": ("image_key", "File key must not contain '?', '#' or '%'.")}
TARGET = "chapter_id or comic_id is required."
UPLOADS = {"w upload no target": (200, "File uploaded successfully."),
           "w upload no target admin": (200, "File uploaded successfully."),
           "w upload no target learner": (403, "You do not have permission to upload comic files.")}
THROTTLED = re.compile(r"Request was throttled\. Expected available in \d+ seconds?\.")
REMOVED = "Comment removed by moderator"
NOT_POSITIVE = "Page numbers must be positive integers starting from 1."
UNIQUE = {"w chapter create deleted number": "The fields comic, chapter_number must make a unique set.",
          "w page create deleted number": "The fields chapter, page_number must make a unique set."}
STEPS = {"w chapter publish by admin": ("chapter", "d1", "publish", "published"),
         "w comic archive by admin": ("comic", "q", "archive", "archived"),
         "w comic unarchive by admin": ("comic", "q", "unarchive", "draft"),
         "w comic publish by admin": ("comic", "q", "publish", "published"),
         "w chapter archive by admin": ("chapter", "q1", "archive", "archived"),
         "w chapter delete by admin": ("chapter", "q1", "delete", "deleted"),
         "w comic delete by admin": ("comic", "q", "delete", "deleted")}
# the detail fields of `comics_core.ROWS`: comic (status, comment count, deleted, updated_by), chapter (number,
# status, deleted, updated_by), page (number, image, deleted), comment (user, message, deleted, deleted_by)
COMIC, CHAPTER, PAGE, COMMENT = (3, 5, 8, 11), (1, 4, 6, 7), (0, 1, 2), (2, 3, 4, 5)


def parts(row: list) -> list[str]:
    return row[2].split("|")


def error(res: dict, field: str | None, text: str) -> bool:
    return res["status"] == 400 and general(res) == ([{field: [text]}] if field else [text]) and body(res) in ({}, None)


def keys(req, dj, rs, diffs, ctx):
    got = KEYS.get(short(req))
    cdj, crs = change(diffs)
    if not got or not error(rs, *got) or not still(crs):
        return None
    theirs = DJANGO_KEY.get(short(req))
    if theirs:
        return "both refuse the key, each with its own text" if error(dj, *theirs) and still(cdj) else None
    b = req.get("body") or {}
    sent = b.get("cover_image_key") or b.get("image_key") or (b.get("image_keys") or [None])[0]
    if dj["status"] != 200 or not sent or not any(sent in r[2] for r in cdj["added"]):
        return None
    return f"Rust refuses the key {sent!r} (confidential notes); Django's change read back"


def upload_target(req, dj, rs, diffs, ctx):
    got = UPLOADS.get(short(req))
    cdj, crs = change(diffs)
    if not got or not says(dj, *got) or not says(rs, 400, TARGET) or not still(cdj) or not still(crs):
        return None
    return f"Rust wants the upload's chapter or comic (confidential notes); Django's {got[0]} as the table says"


def burst(req, dj, rs, diffs, ctx):
    g = general(rs)
    if short(req) != "w comment burst" or rs["status"] != 429 or not g or len(g) != 1 or body(rs) != {}:
        return None
    if not THROTTLED.fullmatch(str(g[0])) or not says(dj, 200, "Comment created successfully"):
        return None
    f, p = fx(req), f"{m(req)} comic p"
    cdj, crs = change(diffs)
    mine = lambda c: [r for r in c["added"] if r[0] == "comment"]  # noqa: E731
    a, b = mine(cdj), mine(crs)
    if len(a) != len(b) + 1 or len(b) < 1 or not all(r[1] == p and parts(r)[COMMENT[0]] == f["newbie"][0] for r in a + b):
        return None
    rest = list(a)
    for r in b:
        if r not in rest:
            return None
        rest.remove(r)
    if parts(rest[0])[COMMENT[1]] != req["body"]["message"][:60]:
        return None
    for c, n in ((cdj, len(a)), (crs, len(b))):
        new, old = rows_of(c, "comic")
        if len(new) != 1 or len(old) != 1 or new[0][1] != p or c["removed"] != old:
            return None
        if int(parts(new[0])[COMIC[1]]) - int(parts(old[0])[COMIC[1]]) != n or len(c["added"]) != n + 1:
            return None
    return f"{len(a)} creates in a row: Rust's README limit refuses the last (confidential notes)"


def removal(req) -> str | None:
    hit = re.fullmatch(r"comments/admin/([^/]+)/", route(req))
    return key_of(fx(req), "comment", hit.group(1)) if hit and req["method"] == "DELETE" else None


def removed(req, c: dict, k: str) -> bool:
    """`c` marks setup comment `k` deleted by the caller, its comic's count aside, and adds Rust's audit row."""
    f, text = fx(req), f"{m(req)} comment {k}"
    new = [r for r in c["added"] if r[0] == "comment"]
    old = [r for r in c["removed"] if r[0] == "comment"]
    if len(new) != 1 or len(old) != 1 or parts(new[0])[COMMENT[1]] != text or parts(old[0])[COMMENT[1]] != text:
        return False
    if parts(new[0])[COMMENT[2]:COMMENT[3] + 1] != ["deleted", req["meta"]["user"]]:
        return False
    sal = rows_of(c, "sal")
    author = f[COMMENTS[k][3]][0]
    if sal != ([["sal", req["meta"]["user"], f"COMIC_COMMENT_REMOVE|{author}|comic_comment"]], []):
        return False
    return all(r[0] in ("comment", "comic", "sal") for r in c["added"] + c["removed"])


def moderator_audit(req, dj, rs, diffs, ctx):
    k = removal(req)
    cdj, crs = change(diffs)
    if not k or not says(dj, 200, REMOVED) or not says(rs, 200, REMOVED) or rows_of(cdj, "sal") != ([], []):
        return None
    return f"the same removal of {k}; Rust adds its audit row" if without(crs, "sal") == cdj and removed(req, crs, k) \
        else None


def admin_removes(req, dj, rs, diffs, ctx):
    k = removal(req)
    cdj, crs = change(diffs)
    if not k or caller(req) != "admin" or not says(dj, 403, ROLE_TEXT) or not still(cdj):
        return None
    return f"an Admin removes {k}: Django refuses (Comic Admin only)" if says(rs, 200, REMOVED) and removed(req, crs, k) \
        else None


def reorder(req, dj, rs, diffs, ctx):
    cdj, crs = change(diffs)
    if not route(req).endswith("/pages/reorder/") or not django_failed(dj) or not still(cdj):
        return None
    if short(req) == "w reorder text number":
        return "Django's 500; Rust's 400 for a text number" if says(rs, 400, NOT_POSITIVE) and still(crs) else None
    if short(req) != "w reorder swap" or not says(rs, 200, "Pages reordered successfully.") or body(rs) != {"success": True}:
        return None
    f, s = fx(req), slug(req["meta"]["seed"])
    moves = {key_of(f, "page", o["id"]): o["page_number"] for o in req["body"]["page_orders"]}
    want = sorted([str(n), f"comics/chapters/{s}{k}.png"] for k, n in moves.items() if n != PAGES[k][1])
    got = sorted(parts(r)[:2] for r in crs["added"])
    gone = sorted([str(PAGES[k][1]), f"comics/chapters/{s}{k}.png"] for k, n in moves.items() if n != PAGES[k][1])
    if not want or got != want or sorted(parts(r)[:2] for r in crs["removed"]) != gone:
        return None
    return "Django's 500 on a swap; Rust swaps the pages" if all(r[0] == "page" for r in crs["added"] + crs["removed"]) \
        else None


def moved_out(adds: list, rems: list, at: int, above: float) -> bool:
    """One deleted row moved from its number to one above `above`, nothing else of it changed."""
    if len(rems) != 1 or len(adds) != 1 or adds[0][1] != rems[0][1]:
        return False
    a, b = parts(rems[0]), parts(adds[0])
    return float(b[at]) > above and a[:at] + a[at + 1:] == b[:at] + b[at + 1:] and "deleted" in a


def number_reuse(req, dj, rs, diffs, ctx):
    name, b = short(req), req.get("body") or {}
    cdj, crs = change(diffs)
    if name == "w register after deleted":
        refused = django_failed(dj)
    else:
        refused = name in UNIQUE and dj["status"] == 400 and general(dj) == [{"non_field_errors": [UNIQUE[name]]}]
    if not refused or not still(cdj) or rs["status"] != 200:
        return None
    if name == "w chapter create deleted number":
        n = float(b["chapter_number"])
        new = [r for r in crs["added"] if r[1].endswith(f" / {b['title']}")]
        if not says(rs, 200, f'Chapter "{b["title"]}" created successfully.') or len(new) != 1 \
                or float(parts(new[0])[CHAPTER[0]]) != n:
            return None
        ok = moved_out([r for r in crs["added"] if r not in new], crs["removed"], CHAPTER[0], n)
    elif name == "w page create deleted number":
        n = b["page_number"]
        new = [r for r in crs["added"] if parts(r)[PAGE[0]] == str(n) and parts(r)[PAGE[2]] == "-"]
        if not says(rs, 200, "Page added successfully.") or len(new) != 1:
            return None
        ok = moved_out([r for r in crs["added"] if r not in new], crs["removed"], PAGE[0], n)
    else:
        top = max(n for ch, n, _ in PAGES.values() if ch == "p1")
        ok = (says(rs, 200, "Registered 1 pages successfully.") and not crs["removed"] and len(crs["added"]) == 1
              and parts(crs["added"][0])[PAGE[0]] == str(top + 1) and crs["added"][0][1].endswith("chapter p1"))
    return "a number a deleted row holds: Django refuses or fails, Rust moves the deleted row" if ok else None


def page_chapter_fixed(req, dj, rs, diffs, ctx):
    cdj, crs = change(diffs)
    if short(req) != "w page move chapter" or not error(rs, "chapter", "This field cannot be changed.") or not still(crs):
        return None
    old, new = cdj["removed"], cdj["added"]
    if not says(dj, 200, "Page updated successfully.") or len(old) != 1 or len(new) != 1 or parts(old[0]) != parts(new[0]):
        return None
    moved = old[0][1].endswith("chapter p1") and new[0][1].endswith("chapter q1")
    return "Rust refuses the chapter field (confidential notes); Django's change read back" if moved else None


def chapter_unarchive(req, dj, rs, diffs, ctx):
    hit = re.fullmatch(r"chapters/([^/]+)/unarchive/", route(req))
    cdj, crs = change(diffs)
    page = dj["json"].get("<non-json>", "") if isinstance(dj["json"], dict) else ""
    if not hit or dj["status"] != 404 or "Not Found" not in page or not still(cdj):
        return None
    k, who = key_of(fx(req), "chapter", hit.group(1)), caller(req)
    if k is None:
        return None
    comic, _, status, _ = CHAPTERS[k]
    creator = who == "admin" or COMICS[comic][1] == who
    if says(rs, 403, "Only the comic creator can unarchive this chapter.") and not creator and still(crs):
        return "Django has no unarchive route; Rust refuses a non-creator"
    if says(rs, 400, "Only archived chapters can be unarchived.") and status != "archived" and still(crs):
        return "Django has no unarchive route; Rust refuses a chapter not archived"
    if not says(rs, 200, f'Chapter "{m(req)} chapter {k}" unarchived successfully.') or not creator \
            or status != "archived" or body(rs) != {"id": hit.group(1), "status": "draft"}:
        return None
    old, new = crs["removed"], crs["added"]
    if len(old) != 1 or len(new) != 1 or old[0][1] != new[0][1]:
        return None
    a, b = parts(old[0]), parts(new[0])
    i = CHAPTER[1]
    return "Django has no unarchive route; Rust makes the archived chapter a draft" \
        if (a[i], b[i]) == ("archived", "draft") and a[:i] + a[i + 1:CHAPTER[3]] == b[:i] + b[i + 1:CHAPTER[3]] else None


def admin_steps(req, dj, rs, diffs, ctx):
    got = STEPS.get(short(req))
    cdj, crs = change(diffs)
    if not got or caller(req) != "admin" or not still(cdj):
        return None
    kind, k, verb, state = got
    if not says(dj, 403, f"Only the comic creator can {verb} this {kind}."):
        return None
    title, rid = f"{m(req)} {kind} {k}", fx(req)[kind][k]
    done_text = verb + ("d" if verb.endswith("e") else "ed")
    if not says(rs, 200, f'{kind.title()} "{title}" {done_text} successfully.') or (body(rs) or {}).get("id") != rid:
        return None
    mine = (lambda r: r[0] == "comic" and r[1] == title) if kind == "comic" else \
        (lambda r: r[0] == "chapter" and r[1].endswith(f" / {title}"))
    new, old = [r for r in crs["added"] if mine(r)], [r for r in crs["removed"] if mine(r)]
    if len(new) != 1 or len(old) != 1:
        return None
    at = COMIC if kind == "comic" else CHAPTER
    b = parts(new[0])
    done = b[at[2]] == "deleted" if state == "deleted" else b[at[0] if kind == "comic" else at[1]] == state
    rest = [r for r in crs["added"] + crs["removed"] if not mine(r)]
    pages_too = state == "deleted" and kind == "chapter" and all(r[0] == "page" and r[1] == title for r in rest)
    if not done or b[at[3]] != req["meta"]["user"] or (rest and not pages_too):
        return None
    return f"an Admin may {verb} the {kind}: Django refuses, Rust leaves it {state}"


RULES = [
    ("W4-MUC-3", keys),
    ("W4-MUC-3", upload_target),
    ("W4-MUC-4", burst),
    ("W4-MUC-5", moderator_audit),
    ("W4-MUC-5", admin_removes),
    ("W4-MUC-6", reorder),
    ("W4-MUC-7", number_reuse),
    ("W4-MUC-1", page_chapter_fixed),
    ("W4-MUC-10", chapter_unarchive),
    ("W4-MUC-11", admin_steps),
]
