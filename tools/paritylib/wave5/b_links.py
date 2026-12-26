"""Wave 5a `sl:`: short links (Django `api/url_shortener/`, Rust `links`) under `/api/v1/url-shortener/`: the
list, create, edit and delete, and a link's click analytics.

The parity seed holds no link, so the read phase sends the empty list (a 400 on both), an unknown link's
analytics, the access refusals and the 8 method/path pairs Django routes but always fails on. `setup_sl` grants
Fellow and Associate to two of the seed's people and adds four links with fixed ids (`W5B<seed> sl ...` titles,
`w5b<seed>-...` short URLs; one with a short URL outside today's rule) and clicks on one of them, whose ids are in
another order than their times. The write phase lists them (every sort key, a search, pages), reads analytics,
creates links on both create paths, edits and deletes on both id paths, and sends each refusal; its row check reads
the seed's links (a new link's id and times are each server's own), their clicks and the link audit rows. The last
request removes the seed's links and the grants. The writes Rust refuses or makes differently as intended are undone in
Django's copy after they are classed (`keep_rust`).
"""

from __future__ import annotations

from ..core import sql
from .b_common import (WHEN, adder, admin, audits, broken, fixed, forget, insert, keep_rust, mark, people, quoted,
                       role_link, slug, staff_roles)

SL = "/api/v1/url-shortener/"
ACTIONS = ("SHORT_LINK_CREATE", "SHORT_LINK_UPDATE", "SHORT_LINK_DELETE")
# key -> (short URL suffix, target, created at)
LINKS = {"alpha": ("alpha", "https://mulearn.org/alpha", "2026-12-10 10:00:00"),
         "beta": ("beta", "https://mulearn.org/beta", "2026-12-11 09:00:00"),
         "gone": ("gone", "https://mulearn.org/gone", "2026-12-09 08:00:00"),
         "legacy": (None, "http://legacy.parity.example/page", "2026-12-08 07:00:00")}
# click key -> (browser, os, device, referrer, ip, city, region, country, created at); the uuid5 ids sort in
# another order than the times.
CLICKS = {"c1": ("Chrome", "Linux", "Desktop", None, "10.0.0.1", "Kochi", "Kerala", "IN", "2026-12-10 11:00:00"),
          "c2": ("Firefox", None, "Mobile", "null", "10.0.0.2", "Kochi", "Kerala", "IN", "2026-12-10 12:00:00"),
          "c3": ("Chrome", "Windows", "Desktop", "twitter", "10.0.0.1", None, None, "US", "2026-12-11 08:00:00"),
          "c4": ("chrome", "Linux", None, None, "10.0.0.3", "Thrissur", "Kerala", "IN", "2026-12-12 09:30:00")}


def short(seed: int, key: str) -> str:
    return f"{mark(seed)} legacy link" if key == "legacy" else f"{slug(seed)}{LINKS[key][0]}"


def sl_read_fixtures(db: str, seed: int) -> dict:
    return {"admin": admin(db), "learner": people(db, "sl", seed, 1)[0]}


def sl_read_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "sl:", SL, fx, seed)
    nope = fixed(seed, "sl", "no-link")
    add("r list", "GET", "list/", "admin")
    add("r list search", "GET", "create/?search=zzz", "admin")
    add("r list learner", "GET", "list/", "learner")
    add("r list anon", "GET", "list/")
    add("r analytics unknown", "GET", f"get-analytics/{nope}/", "admin")
    add("r analytics learner", "GET", f"get-analytics/{nope}/", "learner")
    add("r create learner", "POST", "create/", "learner", {"short_url": f"{slug(seed)}learner"})
    pairs = [(m, p, s) for p, s in (("create/", "create"), ("list/", "list")) for m in ("PUT", "DELETE")]
    pairs += [(m, f"{p}/{nope}/", p) for p in ("edit", "delete") for m in ("GET", "POST")]
    broken(add, pairs, "admin")  # W5-URL-3
    return reqs


def sl_write_fixtures(db: str, seed: int) -> dict:
    p = people(db, "sl", seed, 3)
    return {"admin": admin(db), "learner": p[0], "fellow": p[1], "assoc": p[2],
            "ids": {k: fixed(seed, "sl", f"link-{k}") for k in LINKS},
            "clicks": {k: fixed(seed, "sl", f"click-{k}") for k in CLICKS}}


def setup_sl(args, fx: dict, seed: int) -> None:
    by, fellow = fx["admin"][0], fx["fellow"][0]
    staff_roles(args, by)
    role_link(args, seed, "sl", "fellow", fellow, "Fellow")
    role_link(args, seed, "sl", "assoc", fx["assoc"][0], "Associate")
    for key, (_, target, at) in LINKS.items():
        insert(args, "url_shortener", {"id": fx["ids"][key], "title": f"{mark(seed)} sl {key}",
                                       "short_url": short(seed, key), "long_url": target, "count": 0,
                                       "updated_by": fellow if key == "beta" else by, "updated_at": at,
                                       "created_by": by, "created_at": at})
    for key, (browser, os_, device, ref, ip, city, region, country, at) in CLICKS.items():
        insert(args, "url_shortener_tracker", {"id": fx["clicks"][key], "url_shortener_id": fx["ids"]["alpha"],
                                               "ip_address": ip, "browser": browser, "operating_system": os_,
                                               "version": "1", "device_type": device, "city": city, "region": region,
                                               "country": country, "location": None, "referrer": ref,
                                               "created_at": at})
    insert(args, "url_shortener_tracker", {"id": fixed(seed, "sl", "click-gone"), "url_shortener_id": fx["ids"]["gone"],
                                           "ip_address": "10.9.9.9", "browser": "Safari", "created_at": WHEN})


def sl_write_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "sl:", SL, fx, seed, check=("sl",))
    ids, m, s = fx["ids"], mark(seed), slug(seed)
    add("w list", "GET", "list/", "admin")
    for q in ("sortBy=title", "sortBy=-created_at", "sortBy=short_url", "sortBy=-created_by", "sortBy=updated_by",
              "sortBy=-updated_at", f"search={m} sl b", "search=LEGACY.PARITY", "perPage=2&pageIndex=2"):
        add(f"w list {q.split('=')[0]} {q.split('=')[1]}", "GET", f"create/?{q}", "fellow")  # W5-URL-9
    add("w analytics", "GET", f"get-analytics/{ids['alpha']}/", "admin")  # W5-URL-8
    add("w analytics upper", "GET", f"get-analytics/{ids['alpha'].upper()}/", "assoc")
    add("w analytics no clicks", "GET", f"get-analytics/{ids['beta']}/", "fellow")
    new = {"title": f"{m} sl made", "long_url": "https://mulearn.org/made", "short_url": f"{s}made"}
    add("w create", "POST", "create/", "admin", new)  # W5-URL-10
    add("w create list path", "POST", "list/", "fellow", {"short_url": f"{s}bare"})
    add("w create associate", "POST", "create/", "assoc", {"title": f"{m} sl assoc", "short_url": f"{s}assoc/x_y.z",
                                                           "long_url": "http://mulearn.org/a?b=c"})
    add("w create taken", "POST", "create/", "admin", {**new, "short_url": f"{s}ALPHA"})
    add("w create blank", "POST", "create/", "admin", {"title": "", "long_url": "", "short_url": ""})
    add("w create no short", "POST", "create/", "admin", {"title": f"{m} sl none"})
    add("w create long title", "POST", "create/", "admin", {**new, "title": "t" * 101, "short_url": f"{s}long"})
    add("w create bad target", "POST", "create/", "admin", {**new, "long_url": "javascript:alert(1)",
                                                            "short_url": f"{s}js"})  # W5-URL-1
    add("w create spaced", "POST", "create/", "admin", {**new, "short_url": f"{s}a b"})  # W5-URL-5
    add("w create symbol", "POST", "create/", "admin", {**new, "short_url": f"{s}a+b"})
    add("w edit", "PUT", f"edit/{ids['beta']}/", "fellow", {"title": f"{m} sl beta renamed",
                                                            "short_url": f"{s}beta", "long_url": "https://mulearn.org/b2"})
    add("w edit delete path", "PUT", f"delete/{ids['alpha'].upper()}/", "admin", {"short_url": f"{s}alpha2"})  # W5-URL-4
    add("w edit legacy kept", "PUT", f"edit/{ids['legacy']}/", "admin", {"short_url": short(seed, "legacy"),
                                                                         "long_url": "https://mulearn.org/legacy"})
    add("w edit legacy changed", "PUT", f"edit/{ids['legacy']}/", "admin", {"short_url": f"{m} legacy 2"})
    add("w edit no short", "PUT", f"edit/{ids['beta']}/", "admin", {"title": "x"})
    add("w edit taken", "PUT", f"edit/{ids['beta']}/", "assoc", {"short_url": f"{s}made"})
    add("w edit unknown", "PUT", f"edit/{fixed(seed, 'sl', 'no-link')}/", "admin", {"short_url": f"{s}zz"})
    add("w delete", "DELETE", f"delete/{ids['gone']}/", "fellow")
    add("w delete again", "DELETE", f"edit/{ids['gone']}/", "admin")  # W5-URL-7
    add("w list after", "GET", "list/?perPage=20", "assoc")
    ours = f"t.short_url LIKE '{s}%' OR t.title LIKE '{m} %' OR t.id IN ({quoted(ids.values())})"
    for name in ("w create bad target", "w create spaced", "w edit", "w edit legacy changed"):
        keep_rust(reqs, name, "url_shortener", ours)  # W5-URL-1, W5-URL-5, W5-URL-4
    reqs[-1]["after"] = lambda args: forget_sl(args, fx, seed)
    return reqs


def sl_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    """The seed's links as [key or "new", title, short URL, target, creator, editor], their click counts and the link
    audit rows of the seed's staff."""
    fx, seed = meta["fx"], meta["seed"]
    keys = {v: k for k, v in fx["ids"].items()}
    links = sql(db, f"""SELECT s.id, s.title, s.short_url, s.long_url, s.created_by, s.updated_by,
                        (SELECT COUNT(*) FROM url_shortener_tracker t WHERE t.url_shortener_id = s.id)
                        FROM url_shortener s WHERE s.short_url LIKE '{slug(seed)}%' OR s.title LIKE '{mark(seed)} %'
                        OR s.id IN ({quoted(fx['ids'].values())})""")
    rows = [["link", keys.get(r[0], "new")] + r[1:] for r in links]
    return rows + audits(db, [fx[k][0] for k in ("admin", "fellow", "assoc")], ACTIONS)


def forget_sl(args, fx: dict, seed: int) -> None:
    where = f"short_url LIKE '{slug(seed)}%' OR title LIKE '{mark(seed)} %' OR id IN ({quoted(fx['ids'].values())})"
    forget(args, f"DELETE FROM url_shortener_tracker WHERE url_shortener_id IN (SELECT id FROM url_shortener WHERE {where})",
           f"DELETE FROM url_shortener WHERE {where}",
           f"DELETE FROM user_role_link WHERE id IN ({quoted(fixed(seed, 'sl', k) for k in ('role-fellow', 'role-assoc'))})")
