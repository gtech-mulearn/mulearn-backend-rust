"""Wave 4c hooks that keep a seed's two copies alike after a write only one server takes, for muComics (`mc:`)
and media content (`md:`, which imports `mirror`).

- `mirror(args, keep, tables)` (an `after` hook body): once a request is classed, the rows of `tables` in the copy
  `keep` names replace that seed's rows in the other copy. `keep="rs"` when Rust refused a write Django made,
  `keep="dj"` when Rust made a write Django refused. Each later request then starts from the same rows, so it
  is not counted again against that one difference (its rule checks the difference on the request itself). One
  statement list per call, with foreign key checks off while the rows move. Audit rows are not moved: they
  name each server's own writes and are only read as one request's change.
- `mc_tables(seed)`: the seed's genres and comics and every row under them, children first.
- `MC_KEEP`: the muComics requests that take `mirror`, with the copy kept. The Admin's steps on comic Q chain
  (archive, unarchive, publish, the chapter's archive and delete, the comic's delete), so only the last one
  takes it.
- `flood(fx, req, n)`: a `before` hook sending `n` comment creates as the request's caller to the server about
  to be called, so the request itself is create `n + 1` within a few seconds on both servers (W4-MUC-4);
  `unburst` removes that account's comments and their count from both copies afterwards.
- `spaced(req)`: waits 1.1 s before the Django call, so comments made one after the other never share a
  `created_at` second (comment lists order by it; each server breaks a tie its own way).
"""

from __future__ import annotations

import time

from ..core import call, sql
from .c_common import chain, forget, mark


def mirror(args, keep: str, tables: list[tuple[str, str]]) -> None:
    src, dst = (args.rs_db, args.dj_db) if keep == "rs" else (args.dj_db, args.rs_db)
    gone = [f"DELETE t FROM {dst}.{name} t WHERE {where.format(db=dst)}" for name, where in tables]
    come = [f"INSERT INTO {dst}.{name} SELECT t.* FROM {src}.{name} t WHERE {where.format(db=src)}"
            for name, where in reversed(tables)]
    sql(dst, ";\n".join(["SET FOREIGN_KEY_CHECKS = 0", *gone, *come, "SET FOREIGN_KEY_CHECKS = 1"]))


def ours(m: str, c: str = "c") -> str:
    """The seed's comics: the title, or for a title without the mark (a Malayalam one) the description, starts
    with the mark `m`."""
    return f"({c}.title LIKE '{m}%' OR {c}.description LIKE '{m}%')"


def mc_tables(seed: int) -> list[tuple[str, str]]:
    m = f"{mark(seed)} mc"
    comics = f"SELECT c.id FROM {{db}}.comic c WHERE {ours(m)}"
    under = f"t.comic_id IN ({comics})"
    return [(name, under) for name in ("comic_reading_progress", "comic_like_link", "comic_bookmark_link",
                                       "comic_comment")] + [
        ("chapter_page", f"t.chapter_id IN (SELECT h.id FROM {{db}}.chapter h WHERE h.comic_id IN ({comics}))"),
        ("chapter", under), ("comic_genre_link", under), ("comic_contributor_link", under), ("comic", ours(m, "t")),
        ("genre", f"t.name LIKE '{m}%'")]


# request name (without `mc:`): the copy kept
MC_KEEP = {
    **dict.fromkeys(("w comic create url cover", "w comic create free key", "w comic edit url cover",
                     "w comic edit free key", "w comment on draft", "w comment on archived",
                     "w comment archived chapter", "w comment draft chapter", "w comment deleted comic chapter",
                     "w comment deleted chapter", "w chapter create url cover", "w chapter edit free key",
                     "w page create url", "w page create free key", "w page create deleted comic",
                     "w register free key", "w register url", "w page edit free key", "w page edit deleted comic",
                     "w page move chapter", "w page delete deleted comic", "w deleted comic chapter edit",
                     "w deleted comic chapter comment"), "rs"),
    **dict.fromkeys(("w moderation remove by admin", "w reorder swap", "w chapter create deleted number",
                     "w page create deleted number", "w register after deleted", "w chapter unarchive",
                     "w chapter publish by admin", "w comic delete by admin"), "dj"),
}


def even_mc(reqs: list[dict], seed: int) -> None:
    """Chains `mirror` after every `MC_KEEP` request of `reqs`."""
    tables = mc_tables(seed)
    for req in reqs:
        keep = MC_KEEP.get(req["name"].removeprefix("mc:"))
        if keep:
            req["after"] = chain(req.get("after"), lambda args, keep=keep: mirror(args, keep, tables))


def flood(fx: dict, req: dict, n: int):
    calls = {"n": 0}
    text = req["body"]["message"]

    def before() -> None:
        base = fx["servers"][calls["n"] % 2]
        calls["n"] += 1
        for i in range(n):
            call(base, {"method": "POST", "path": req["path"], "token": req.get("token"),
                        "body": {"message": f"{text} {i + 1}"}})
    return before


def unburst(args, comic: str, user: str) -> None:
    forget(args, f"""UPDATE comic k SET k.comment_count = GREATEST(CAST(k.comment_count AS SIGNED) - (SELECT COUNT(*)
                     FROM comic_comment o WHERE o.comic_id = k.id AND o.user_id = '{user}'), 0) WHERE k.id = '{comic}'""",
           f"DELETE FROM comic_comment WHERE comic_id = '{comic}' AND user_id = '{user}'")


def spaced(req: dict) -> dict:
    calls = {"n": 0}

    def before() -> None:
        if calls["n"] % 2 == 0:
            time.sleep(1.1)
        calls["n"] += 1
    req["before"] = before
    return req
