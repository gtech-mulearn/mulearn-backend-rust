"""Wave 2 reads: the notification feed and the unread badge, then the user pages (users.py) and the
signup lists (accounts.py).

The seeded parity copy has no notifications of its own users, so the read phase only covers
tokens and an empty feed. The filter matrix (`reader_requests`) runs at the start of the writes
phase, on the rows `writes.setup_writes` inserts for each seed's reader.
"""

from __future__ import annotations

import subprocess
import urllib.parse

from ..core import mint, sql

N = "/api/v1/notification"
ACTIVE = "u.suspended_at IS NULL AND u.suspended_by IS NULL"


def forget_badge(user_id: str) -> None:
    """Both servers share Django's cache: drop the cached badge so each server counts for itself."""
    subprocess.run(["podman", "exec", "mulearn-bench-redis", "redis-cli", "-n", "1", "DEL",
                    f":1:notif:unread:{user_id}"], check=True, capture_output=True)


def fixtures(db: str, seed: int) -> dict:
    from .writes import write_fixtures
    empty = sql(db, f"""SELECT u.id, u.muid FROM user u WHERE {ACTIVE}
                        AND NOT EXISTS (SELECT 1 FROM notification n WHERE n.user_id = u.id)
                        ORDER BY u.id LIMIT 1 OFFSET {seed}""")[0]
    stranger = sql(db, "SELECT id FROM notification ORDER BY id LIMIT 1")[0][0]
    from .accounts import account_fixtures
    from .users import user_fixtures
    return {"empty": empty, "stranger": stranger, "writes": write_fixtures(db, seed), "users": user_fixtures(db, seed),
            "accounts": account_fixtures(db, seed)}


def feed(query: str = "") -> str:
    return f"{N}/" + (f"?{query}" if query else "")


def read_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    euid, emuid = fx["empty"]

    def add(name, path, token, **kw):
        reqs.append({"name": name, "method": "GET", "path": path, "token": token,
                     "meta": {"seed": seed, "user": euid}, **kw})

    add("feed:empty-user", feed(), mint(euid, emuid))
    add("badge:empty-user", f"{N}/unread-count/", mint(euid, emuid), before=lambda: forget_badge(euid))
    add("feed:no-token", feed(), None)
    add("badge:no-token", f"{N}/unread-count/", None)
    add("feed:bad-token", feed(), mint(euid, emuid, bad_signature=True))
    add("feed:expired-token", feed(), mint(euid, emuid, expired=True))
    from .accounts import account_reads
    from .users import user_reads
    return reqs + user_reads(fx["users"], seed) + account_reads(fx["accounts"], seed)


def reader_requests(user: list[str], day: str, seed: int) -> list[dict]:
    """Every filter, sort and paging form on the reader's rows (writes phase, nothing changes)."""
    uid, tok = user[0], mint(user[0], user[1])
    reqs: list[dict] = []
    for name, query in [
        ("feed", ""), ("read", "isRead=true"), ("unread", "isRead=false"), ("read-case", "is_read=TRUE"),
        ("read-other-word", "isRead=yes"), ("read-both", "isRead=true&is_read=false"),
        ("types", "type=EVENT_PUBLISHED&type=LC_INVITE&type=PARITY_KIND"), ("type-empty", "type="),
        ("category", "category=MEDIA_CONTENT"), ("category-empty", "category="),
        ("oldest", "sortBy=created_at"), ("snake-sort", "sort_by=created_at"), ("odd-sort", "sortBy=title"),
        ("page2", "page=2&page_size=5"), ("page3-oldest", "page=3&page_size=4&sortBy=created_at"),
        ("big-size", "page_size=500"), ("page0", "page=0&page_size=0"), ("page-word", "page=x&page_size=3"),
        ("far-page", "page=99999"), ("spaced-page", "page=%202%20&page_size=+3"),
        ("from-day", f"fromDate={day}"), ("from-snake", f"from_date={day}"),
        ("to-day", f"toDate={day}"), ("to-snake", f"to_date={day}"),
        ("to-end", f"toDate={day}T23:59:59.999999"), ("from-utc", f"fromDate={day}T05:00:00Z"),
        ("from-offset", "fromDate=" + urllib.parse.quote(f"{day} 10:30:00+05:30")),
        ("to-short-date", f"toDate={day[:8]}{int(day[8:])}"), ("to-impossible", "toDate=2026-02-30"),
        ("from-junk", "fromDate=yesterday"), ("to-empty", "toDate=&to_date=" + day),
        ("range", f"fromDate={day}&toDate={day}&isRead=false&sortBy=created_at"),
    ]:
        reqs.append({"name": f"r:{name}", "method": "GET", "path": feed(query), "token": tok,
                     "meta": {"seed": seed, "user": uid}})
    reqs.append({"name": "r:badge", "method": "GET", "path": f"{N}/unread-count/", "token": tok,
                 "meta": {"seed": seed, "user": uid}, "before": lambda: forget_badge(uid)})
    return reqs
