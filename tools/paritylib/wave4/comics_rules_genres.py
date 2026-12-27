"""Wave 4c muComics (`mc:`) rule for the order of a comic's embedded `genres` (wired through `rules_comics.RULES`).

- W4-MUC-20 `embedded_genre_order`: a comic list, detail or edit whose only differences are the order of comics'
  `genres`: the same comics with the same fields, each comic's genres the same objects, Rust's in genre link id
  order (`comic::render`: active genres, `ORDER BY gl.id`), Django's in the order its unordered prefetch read
  them. While the copy still holds the comic's links (a live run) Rust's order is checked against them; once the
  cleanup has removed them (a replay), the comic must be one of the seed's setup comics, whose links the cleanup
  removes. A link the write phase made has a new id each run, so whether the two orders differ is a coin toss.
"""

from __future__ import annotations

import re

from ..core import sql
from .comics_facts import bare, comics_of, fx, key_of, pages
from .rules_answers import canon

IN_GENRES = re.compile(r"\.response(\.data\[\d+\])?\.genres\[\d+\]\.")


def linked(db: str, comic: str) -> list[str]:
    """The ids of comic `comic`'s active genres in link id order, as Rust reads them; empty once removed."""
    return [r[0] for r in sql(db, """SELECT gl.genre_id FROM comic_genre_link gl JOIN genre g ON g.id = gl.genre_id
                                     WHERE g.is_active = 1 AND gl.comic_id = %s ORDER BY gl.id""", comic)]


def in_link_order(ctx: dict, req: dict, comic: str, shown: list[dict]) -> bool:
    """Rust's `shown` genres follow the copy's link order, or the links are gone and `comic` is a setup comic."""
    order = linked(ctx["args"].rs_db, comic)
    if not order:
        return key_of(fx(req), "comic", comic) is not None
    return [g.get("id") for g in shown] == order


def embedded_genre_order(req, dj, rs, diffs, ctx):
    a, b = comics_of(req, dj), comics_of(req, rs)
    if not a or b is None or len(a) != len(b) or pages(dj) != pages(rs) or not diffs:
        return None
    if not all(IN_GENRES.match(d["path"]) for d in diffs):
        return None
    rest = lambda c: bare({k: v for k, v in c.items() if k != "genres"})  # noqa: E731
    moved = 0
    for x, y in zip(a, b):
        gx, gy = x.get("genres"), y.get("genres")
        if x.get("id") != y.get("id") or rest(x) != rest(y) or not isinstance(gx, list) or not isinstance(gy, list):
            return None
        if gx == gy:
            continue
        if sorted(map(canon, gx)) != sorted(map(canon, gy)) or not in_link_order(ctx, req, y["id"], gy):
            return None
        moved += 1
    return f"the same genres; {moved} comic(s) list theirs in link id order" if moved else None


RULES = [("W4-MUC-20", embedded_genre_order)]
