"""Wave 4c, media content (`md:`, `/api/v1/dashboard/media-content/`): the four shows (Office Hours, Salt Mango Tree,
Inspiration Station, Grab Your Superpowers). Fixtures, the read phase, the setup, the rows a write checks and the
cleanup; the write requests are in `media_shows_writes`.

The read phase reads the parity copy's own records (16, four per show, one soft-deleted): lists with pages 1 and
2, search, sort, `?status=` (single, repeated as a comma list, unknown) and `?zone=`, details (anonymous, with a
bad token, which reads like none, a deleted record, a record of another show), and the export per show (Admin;
refused for a learner and anonymous callers). `setup_md` gives an Associate (`assoc`), an IG Lead who is also
the `<IG> IGLead` of one group (`iglead`) and a plain learner (`plain`) their roles, and adds one marked record
per show plus a deleted Office Hours one (`W4C<seed> md ...`), with interest group links. Writes check `md`: the
seed's marked records (whatever server made them), their links, the notices and broadcasts announcing them, their
audit rows and the write users' role links. The last request removes it all.
"""

from __future__ import annotations

import json

from ..core import sql
from .c_common import WHEN, adder, admin, cast, day, drop_links, fixed, forget, insert, mark, nth, people, quoted, role

D = "/api/v1/dashboard/media-content/"
SHOWS = {"office-hours": "office_hours", "salt-mango-tree": "salt_mango_tree",
         "inspiration-station": "inspiration_station", "grab-your-superpowers": "grab_your_superpowers"}
NAMES = ("assoc", "iglead", "plain")
KEYS = ("oh", "smt", "is", "gys", "del")
LEAD = "AI"  # the group whose `<IG> IGLead` role `iglead` holds


def md_read_fixtures(db: str, seed: int) -> dict:
    live = {kind: nth(sql(db, "SELECT id FROM media_content WHERE content_type = %s AND deleted_at IS NULL "
                              "ORDER BY id", kind), seed)[0] for kind in SHOWS.values()}
    gone = sql(db, "SELECT id, content_type FROM media_content WHERE deleted_at IS NOT NULL ORDER BY id")
    return {"learner": people(db, "md", seed, 1)[0], "admin": admin(db), "live": live, "gone": gone[0] if gone else None,
            "nope": fixed(seed, "md", "nope")}


def md_read_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "md:", D, fx, seed)
    size = nth((2, 3), seed)
    for show, kind in SHOWS.items():
        rid = fx["live"][kind]
        qs = ["", f"?perPage={size}&pageIndex=2", "?search=W1", f"?search={nth(('Design', 'Café'), seed)}",
              "?sortBy=date", "?sortBy=-date", "?sortBy=title", "?status=upcoming", "?status=completed,upcoming",
              "?status=completed&status=ongoing", "?status=later"]
        if kind in ("salt_mango_tree", "inspiration_station"):
            qs += [f"?zone={nth(('SOUTH', 'CENTRAL'), seed)}", "?zone=EAST"]
        for q in qs:
            add(f"anon {show}{q}", "GET", f"{show}/{q}")
        add(f"learner {show}", "GET", f"{show}/", "learner")
        add(f"bad token {show}", "GET", f"{show}/", None, token="not-a-token")
        add(f"anon {show} detail", "GET", f"{show}/{rid}/")
        add(f"bad token {show} detail", "GET", f"{show}/{rid}/", None, token="not-a-token")
        add(f"admin {show} detail", "GET", f"{show}/{rid}/", "admin")
        add(f"anon {show} unknown", "GET", f"{show}/{fx['nope']}/")
        add(f"admin export {kind}", "GET", f"bulk/export/{kind}/", "admin")
    other = fx["live"]["office_hours"]
    add("anon wrong show detail", "GET", f"salt-mango-tree/{other}/")
    if fx["gone"]:
        gid, kind = fx["gone"]
        show = next(s for s, k in SHOWS.items() if k == kind)
        add("anon deleted detail", "GET", f"{show}/{gid}/")
    add("admin export unknown", "GET", "bulk/export/radio/", "admin")
    add("learner export", "GET", "bulk/export/office_hours/", "learner")
    add("anon export", "GET", "bulk/export/office_hours/")
    return reqs


def md_write_fixtures(db: str, seed: int) -> dict:
    crowd = people(db, "md", seed, len(NAMES) + 1)[1:]
    igs = {c: i for i, c in sql(db, "SELECT id, code FROM interest_group WHERE code IN ('HW', 'AI', 'CRE', 'CYB')")}
    return {**cast(NAMES, crowd), "users": [c[0] for c in crowd], "admin": admin(db), "ig": igs,
            "rec": {k: fixed(seed, "md", f"rec-{k}") for k in KEYS}, "nope": fixed(seed, "md", "nope")}


def setup_md(args, fx: dict, seed: int) -> None:
    m, by, ig = mark(seed), fx["admin"][0], fx["ig"]
    role(args, seed, "md", "assoc", fx["assoc"][0], "Associate")
    role(args, seed, "md", "iglead", fx["iglead"][0], "IG Lead")
    role(args, seed, "md", "iglead-ai", fx["iglead"][0], f"{LEAD} IGLead")
    rows = {"oh": ("office_hours", 5, [ig["HW"]], None), "smt": ("salt_mango_tree", 6, [], "NORTH"),
            "is": ("inspiration_station", 7, [], "SOUTH"), "gys": ("grab_your_superpowers", 8, [], None),
            "del": ("office_hours", 9, [ig["HW"]], None)}
    for key, (kind, days, groups, zone) in rows.items():
        rid = fx["rec"][key]
        insert(args, "media_content", {
            "id": rid, "content_type": kind, "title": f"{m} md {key}", "date": day(days), "time": "18:00:00",
            "description": f"{m} a parity {kind}", "link": f"https://meet.parity.example/{key}",
            "performer": f"{m} host" if kind in ("office_hours", "grab_your_superpowers") else None,
            "designation": "Engineer" if kind in ("office_hours", "grab_your_superpowers") else None,
            "interest_groups": json.dumps(groups) if groups else None, "poster_thumbnail":
            f"media_content/posters/w4c{seed}-{key}.png" if key == "oh" else None,
            "campus": None if kind == "office_hours" else f"{m} College", "zone": zone, "created_by": by,
            "updated_by": by, "created_at": WHEN, "updated_at": WHEN,
            "deleted_at": WHEN if key == "del" else None})
        for n, g in enumerate(groups):
            insert(args, "ig_media_content_link", {"id": fixed(seed, "md", f"link-{key}-{n}"), "media_content_id": rid,
                                                   "ig_id": g, "created_at": WHEN})


def _records(seed: int) -> str:
    return f"SELECT id FROM media_content WHERE title LIKE '{mark(seed)} md%'"


def md_tables(seed: int) -> list[tuple[str, str]]:
    """The seed's records and the rows naming them, children first (`comics_even.mirror`)."""
    m = f"{mark(seed)} md"
    recs = f"t.{{col}} IN (SELECT c.id FROM {{{{db}}}}.media_content c WHERE c.title LIKE '{m}%')"
    return [("notification", recs.format(col="entity_id")), ("broadcast_notification", recs.format(col="entity_id")),
            ("ig_media_content_link", recs.format(col="media_content_id")), ("media_content", f"t.title LIKE '{m}%'")]


ROWS = """SELECT 'rec', c.title, CONCAT_WS('|', c.content_type, c.date, IFNULL(c.time, '-'), IFNULL(c.performer, '-'),
                 IFNULL(c.designation, '-'), IFNULL(LEFT(c.description, 60), '-'), IFNULL(c.link, '-'),
                 IFNULL(c.campus, '-'), IFNULL(c.zone, '-'), CASE WHEN c.poster_thumbnail IS NULL THEN '-'
                 WHEN c.poster_thumbnail LIKE 'http%' THEN c.poster_thumbnail ELSE 'stored' END,
                 IF(c.deleted_at IS NULL, '-', 'deleted'), IFNULL(JSON_LENGTH(c.interest_groups), '-'), c.created_by,
                 c.updated_by) FROM media_content c WHERE c.title LIKE '{m}%'
          UNION ALL SELECT 'link', c.title, g.code FROM ig_media_content_link l
          JOIN media_content c ON c.id = l.media_content_id JOIN interest_group g ON g.id = l.ig_id
          WHERE c.title LIKE '{m}%'
          UNION ALL SELECT 'note', c.title, CONCAT_WS('|', n.type, COUNT(*), MIN(n.title)) FROM notification n
          JOIN media_content c ON c.id = n.entity_id WHERE c.title LIKE '{m}%' GROUP BY c.title, n.type
          UNION ALL SELECT 'broadcast', c.title, CONCAT_WS('|', b.notif_type, b.target_type, IFNULL(b.target_id, '-'),
                 b.title) FROM broadcast_notification b JOIN media_content c ON c.id = b.entity_id
          WHERE c.title LIKE '{m}%'
          UNION ALL SELECT 'sal', c.title, CONCAT_WS('|', x.action_type, x.actor_user_id, x.entity_name)
          FROM system_action_log x JOIN media_content c ON c.id = x.entity_id WHERE c.title LIKE '{m}%'
          UNION ALL SELECT 'role', l.user_id, CONCAT_WS('|', r.title, l.verified, l.is_active) FROM user_role_link l
          JOIN role r ON r.id = l.role_id WHERE l.user_id IN ({u})"""


def md_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    return sql(db, (ROWS + " ORDER BY 1, 2, 3").format(m=f"{mark(meta['seed'])} md", u=quoted(meta["fx"]["users"])))


def forget_md(args, fx: dict, seed: int) -> None:
    ids = [r[0] for r in sql(args.dj_db, _records(seed))] + [r[0] for r in sql(args.rs_db, _records(seed))]
    r = quoted(ids)
    forget(args, f"DELETE FROM notification WHERE entity_id IN ({r})",
           f"DELETE FROM broadcast_notification WHERE entity_id IN ({r})",
           f"DELETE FROM system_action_log WHERE entity_id IN ({r})",
           f"DELETE FROM ig_media_content_link WHERE media_content_id IN ({r})",
           f"DELETE FROM media_content WHERE id IN ({r})", drop_links(fx["users"]))
