"""Helpers the muComics rules (`rules_comics`, `comics_rules_writes`) share: the request's caller and fixtures, an
answer's list and pagination, list items compared without each server's own values, and who sees a setup comic or
chapter (the rows `comics_core.setup_mc` writes, read from its tables: the write phase's rows are gone from the
copies once a run ends, so a replay cannot read them back).
"""

from __future__ import annotations

import re
import urllib.parse

from .c_common import UPLOADED, mark
from .comics_core import CHAPTERS, COMICS, LINKS, NAMES
from .rules_answers import body, canon, delta, unmasked

ROLE_TEXT = "You do not have the required role to access this page."
COMIC_ONE = re.compile(r"comics/[0-9a-f-]{36}/")


def short(req: dict) -> str:
    return req["name"].removeprefix("mc:")


def fx(req: dict) -> dict:
    return req["meta"]["fx"]


def m(req: dict) -> str:
    return f"{mark(req['meta']['seed'])} mc"


def caller(req: dict) -> str | None:
    """The caller's fixture name (a `NAMES` key, `admin` or `learner`); None when anonymous."""
    uid, f = req["meta"]["user"], fx(req)
    if uid is None:
        return None
    if f.get("admin") and f["admin"][0] == uid:
        return "admin"
    return next((k for k in (*NAMES, "learner") if k in f and f[k][0] == uid), "?")


def query(req: dict) -> dict[str, str]:
    return {k: v[-1] for k, v in urllib.parse.parse_qs(urllib.parse.urlsplit(req["path"]).query).items()}


def route(req: dict) -> str:
    """The path after `/api/v1/muComics/`, without the query."""
    return urllib.parse.urlsplit(req["path"]).path.removeprefix("/api/v1/muComics/")


def items(res: dict) -> list | None:
    b = body(res)
    got = b.get("data") if isinstance(b, dict) and res["status"] == 200 else None
    return got if isinstance(got, list) else None


def comics_of(req: dict, res: dict) -> list | None:
    """The comics an answer shows: a `comics/` list's items, or the comic of a detail or an edit."""
    r, b = route(req), body(res)
    if req["method"] == "GET" and r == "comics/":
        return items(res)
    if req["method"] in ("GET", "PATCH") and COMIC_ONE.fullmatch(r) and res["status"] == 200 \
            and isinstance(b, dict) and isinstance(b.get("contributors"), list):
        return [b]
    return None


def pages(res: dict) -> dict:
    b = body(res)
    return (b.get("pagination") or {}) if isinstance(b, dict) else {}


def bare(v) -> str:
    """`v` as text without new ids, write times and uploaded file names (each server's own)."""
    return UPLOADED.sub("<upload>", canon(unmasked(v)))


def alike(a: list, b: list, drop: tuple = ()) -> bool:
    """The same items in any order, leaving out the keys `drop`."""
    cut = lambda x: {k: v for k, v in x.items() if k not in drop} if isinstance(x, dict) else x  # noqa: E731
    return sorted(bare(cut(x)) for x in a) == sorted(bare(cut(x)) for x in b)


def change(diffs: list[dict]) -> tuple[dict, dict]:
    """(Django's, Rust's) change of the `mc` rows; two empty changes when they are the same."""
    got = delta(diffs, "mc")
    none = {"added": [], "removed": []}
    return got if got else (none, none)


def still(c: dict) -> bool:
    return not c["added"] and not c["removed"]


def key_of(f: dict, kind: str, rid: str) -> str | None:
    return next((k for k, v in f[kind].items() if v == rid), None)


def manages(who: str | None, comic: str) -> bool:
    """`who` is an Admin, the creator or an editor of setup comic `comic` (W4-MUC-2's own rule)."""
    return who == "admin" or COMICS[comic][1] == who or (comic, who, "editor") in LINKS.values()


def sees_comic(who: str | None, comic: str) -> bool:
    return not COMICS[comic][2] and (COMICS[comic][0] == "published" or manages(who, comic))


def sees_chapter(who: str | None, chapter: str) -> bool:
    comic, _, status, gone = CHAPTERS[chapter]
    return not gone and sees_comic(who, comic) and (status == "published" or manages(who, comic))


def item_seen(item: dict, muid: str | None, admin: bool) -> bool:
    """A comic list item a caller with `muid` sees, read from the item: published, or the caller made it or edits
    it (its `contributors`), or the caller is an Admin."""
    if admin or item.get("status") == "published":
        return True
    made = (item.get("created_by") or {}).get("muid") == muid
    edits = any(c.get("contributor_type") == "editor" and (c.get("user") or {}).get("muid") == muid
                for c in item.get("contributors") or [])
    return bool(muid) and (made or edits)
