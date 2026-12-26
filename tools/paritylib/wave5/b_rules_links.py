"""INTENDED rules for wave 5a's `sl:` (short links, `b_links`). Each rule explains the WHOLE request and checks the
data behind it: the links and clicks the copy holds, or the link rows and audit rows a write changed. The code is
the bug number. A link row is [link, key or "new", title, short URL, target, creator, editor, clicks].

- `W5-URL-1` `long_url` must be an absolute `http` or `https` URL: Rust's 400 under `long_url`, Rust changed no row,
  and Django's change is one new link with the body's target, which is neither.
- `W5-URL-4` an edit writes `title` when it is sent: both changed the same link the same way except its title,
  which Rust set to the body's and Django left as it was; Rust's audit row holds the link before and after.
- `W5-URL-5` a new or changed `short_url` follows the character rule its message states: Rust's 400 with that
  message under `short_url`, Rust changed no row, and Django's change is the body's short URL, which holds a
  character outside letters, digits and `/_.-`.
- `W5-URL-6` `title` is checked against its column length: Django fails, Rust's 400 under `title`, the body's title
  is longer than the copy's column, and no row changed.
- `W5-URL-7` a delete of an unknown link is a 400: Django's 200 and Rust's 400 with the same text, no row changed,
  and the copy holds no link with that id.
- `W5-URL-8` `created_on` is the link's creation date and the series is in click order: Django's is the date of
  the click with the lowest id and its series is in id order; Rust's are the link's date and the clicks by time,
  then id. Nothing else in the answer may differ.
- `W5-URL-11` a missing value and the text "null" share one "null" key: an analytics answer whose "null" keys
  differ (and otherwise only as `W5-URL-8` allows) has, for each such dimension, Rust's count equal to the link's
  clicks with no value plus those with the text "null", and Django's count equal to one of the two (it wrote the key
  twice and a JSON reader keeps the last).
- `W5-URL-9` `short_url`, `created_by`, `updated_by` and `updated_at` are sort keys: the same links, Django's in its
  default order (newest first) and Rust's in the copy's order for that key, then id.
- `W5-URL-10` a create, an edit and a delete each write an audit row: both changed the same link rows, and Rust's
  one `SHORT_LINK_*` row names the link and holds its fields before and after.
"""

from __future__ import annotations

import re
from urllib.parse import parse_qs, urlsplit

from ..core import sql
from ..wave4.rules_answers import django_failed, ok, only, says
from .b_rules_common import audit_added, changes, only_audits, scalar, split

SHORT_RULE = ("Your shortened URL should be less than 300 characters in length,only include letters, numbers and "
              "following special characters (/_)")
TOO_LONG = "Ensure this field has no more than {} characters."
REFUSED = (".status", ".hasError", ".statusCode", ".message", ".response")
ACTION = {"POST": "SHORT_LINK_CREATE", "PUT": "SHORT_LINK_UPDATE", "DELETE": "SHORT_LINK_DELETE"}
# sort key -> the column the copy orders by (`links::list::SORT`)
SORTED = {"short_url": "s.short_url", "created_by": "cu.full_name", "updated_by": "uu.full_name",
          "updated_at": "s.updated_at"}


def link_id(req: dict) -> str:
    return urlsplit(req["path"]).path.rstrip("/").rsplit("/", 1)[-1].lower()


def no_rows(diffs: list[dict]) -> bool:
    return not any(d["path"].startswith("<rows:") for d in diffs)


def links_of(change: dict) -> dict:
    return split(change)[1]


def fields(row: list[str] | None) -> dict | None:
    return None if row is None else {"title": row[2], "short_url": row[3], "long_url": row[4]}


def one_sided(diffs: list[dict]) -> tuple[dict, bool]:
    """(Django's link change, whether Rust changed no row and the answers differ only as a refusal does)."""
    dj_rows, rs_rows = changes(diffs, "sl")
    return links_of(dj_rows), not rs_rows["added"] and not rs_rows["removed"] and only(diffs, *REFUSED)


def r_target(req, dj, rs, diffs, ctx):
    if req["name"] != "sl:w create bad target":
        return None
    target = req["body"]["long_url"]
    came, refused = one_sided(diffs)
    fine = (refused and rs["status"] == 400 and rs["json"].get("message", {}).get("long_url") == ["Enter a valid URL."]
            and dj["status"] == 200 and not re.match(r"https?://", target, re.I)
            and [r[4] for r in came["added"]] == [target] and not came["removed"])
    return "long_url must be an http or https URL" if fine else None


def r_short_rule(req, dj, rs, diffs, ctx):
    if req["name"] not in ("sl:w create spaced", "sl:w edit legacy changed"):
        return None
    sent = req["body"]["short_url"]
    came, refused = one_sided(diffs)
    fine = (refused and rs["status"] == 400 and rs["json"].get("message", {}).get("short_url") == [SHORT_RULE]
            and dj["status"] == 200 and re.search(r"[^A-Za-z0-9/_.\-]", sent)
            and [r[3] for r in came["added"]] == [sent]
            and len(came["removed"]) == (1 if req["method"] == "PUT" else 0))
    return "a new or changed short URL follows the character rule" if fine else None


def r_long_title(req, dj, rs, diffs, ctx):
    if req["name"] != "sl:w create long title":
        return None
    width = sql(ctx["args"].rs_db, """SELECT CHARACTER_MAXIMUM_LENGTH FROM information_schema.COLUMNS
                                     WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = 'url_shortener'
                                     AND COLUMN_NAME = 'title'""")[0][0]
    fine = (django_failed(dj) and rs["status"] == 400 and len(req["body"]["title"]) > int(width)
            and rs["json"].get("message", {}).get("title") == [TOO_LONG.format(width)]
            and only(diffs, *REFUSED) and no_rows(diffs))
    return "the title is checked against its column" if fine else None


def r_gone(req, dj, rs, diffs, ctx):
    if req["name"] != "sl:w delete again":
        return None
    held = sql(ctx["args"].rs_db, "SELECT COUNT(*) FROM url_shortener WHERE id = %s", link_id(req))[0][0]
    fine = (says(dj, 200, "invalid URL id") and says(rs, 400, "invalid URL id") and no_rows(diffs)
            and only(diffs, ".status", ".hasError", ".statusCode") and held == "0")
    return "a delete of an unknown link is a 400" if fine else None


def r_audited(req, dj, rs, diffs, ctx):
    if not req["name"].startswith(("sl:w create", "sl:w edit", "sl:w delete")) or req["name"] == "sl:w edit":
        return None
    if not all(d["path"].startswith("<rows:") for d in diffs):
        return None
    audits = only_audits(diffs, "sl")
    change = links_of(changes(diffs, "sl")[1])
    if audits is None or len(audits) != 1:
        return None
    a, gone, came = audits[0], change["removed"], change["added"]
    fine = (a["action"] == ACTION[req["method"]] and a["entity"] == "url_shortener"
            and len(gone) == (0 if req["method"] == "POST" else 1) and len(came) == (0 if req["method"] == "DELETE" else 1)
            and a["old"] == fields(gone[0] if gone else None) and a["new"] == fields(came[0] if came else None)
            and (req["method"] == "POST" or a["entity_id"] == link_id(req)))
    return "each link write leaves an audit row" if fine else None


def r_title(req, dj, rs, diffs, ctx):
    if req["name"] != "sl:w edit" or not all(d["path"].startswith("<rows:") for d in diffs):
        return None
    dj_rows, rs_rows = changes(diffs, "sl")
    theirs, mine = links_of(dj_rows), links_of(rs_rows)
    audits = audit_added(rs_rows)
    if len(theirs["added"]) != 1 or len(mine["added"]) != 1 or theirs["removed"] != mine["removed"] \
            or len(mine["removed"]) != 1 or len(audits) != 1:
        return None
    old, d, r = mine["removed"][0], theirs["added"][0], mine["added"][0]
    sent = req["body"]
    fine = (r[2] == sent["title"] != old[2] and d[2] == old[2] and d[:2] + d[3:] == r[:2] + r[3:]
            and r[4] == sent["long_url"] and audits[0]["new"] == fields(r) and audits[0]["old"] == fields(old)
            and audits[0]["entity_id"] == link_id(req) and not split(dj_rows)[0]["added"])
    return "an edit writes the title it is sent" if fine else None


SERIES = re.compile(r"\.response\.time_based_data\.all_time\[\d+\]\[0\]")
NULL_KEY = re.compile(r"\.response\.(\w+)\.null")
# analytics dimension -> the click column it counts
DIMS = {"browsers": "browser", "platforms": "operating_system", "devices": "device_type", "sources": "referrer",
        "ip_address": "ip_address", "city": "city", "region": "region", "countries": "country"}


def dated(d: dict) -> bool:
    """A difference W5-URL-8 explains: `created_on` or a time in the series."""
    return d["path"] == ".response.created_on" or bool(SERIES.fullmatch(d["path"]))


def click_order(req, dj, rs, ctx) -> bool:
    """W5-URL-8 holds: Django's `created_on` and series follow the clicks by id, Rust's the link's date and the clicks
    by time, then id."""
    lid, args = link_id(req), ctx["args"]
    made = scalar(args.rs_db, "SELECT DATE(created_at) FROM url_shortener WHERE id = %s", lid)
    first = scalar(args.dj_db, "SELECT DATE(created_at) FROM url_shortener_tracker WHERE url_shortener_id = %s "
                               "ORDER BY id LIMIT 1", lid)
    by_id = [r[0] for r in sql(args.dj_db, "SELECT DATE_FORMAT(created_at, '%Y-%m-%dT%H:%i:%S.000Z') FROM "
                                           "url_shortener_tracker WHERE url_shortener_id = %s ORDER BY id", lid)]
    by_time = [r[0] for r in sql(args.rs_db, "SELECT DATE_FORMAT(created_at, '%Y-%m-%dT%H:%i:%S.000Z') FROM "
                                             "url_shortener_tracker WHERE url_shortener_id = %s ORDER BY created_at, id",
                                 lid)]
    a, b = ok(dj) or {}, ok(rs) or {}
    series = [[t for t, _ in (x.get("time_based_data") or {}).get("all_time", [])] for x in (a, b)]
    return first is not None and a.get("created_on") == first and b.get("created_on") == made \
        and series == [by_id, by_time]


def r_analytics(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("sl:w analytics") or not no_rows(diffs) or not all(dated(d) for d in diffs):
        return None
    return "created_on is the link's date and the series is in click order" if click_order(req, dj, rs, ctx) else None


def null_counts(db: str, col: str, lid: str) -> tuple[int, int]:
    """(clicks with no value, clicks with the text "null", case kept) in column `col` of one link's clicks."""
    got = sql(db, f"""SELECT COUNT(CASE WHEN {col} IS NULL THEN 1 END), COUNT(CASE WHEN CAST({col} AS BINARY) = 'null'
                      THEN 1 END) FROM url_shortener_tracker WHERE url_shortener_id = %s""", lid)
    return int(got[0][0]), int(got[0][1])


def r_null_key(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("sl:w analytics") or not no_rows(diffs):
        return None
    nulls = [d for d in diffs if NULL_KEY.fullmatch(d["path"])]
    rest = [d for d in diffs if d not in nulls]
    if not nulls or not all(dated(d) for d in rest):
        return None
    lid, args = link_id(req), ctx["args"]
    for d in nulls:
        col = DIMS.get(NULL_KEY.fullmatch(d["path"]).group(1))
        if not col:
            return None
        none_rs, text_rs = null_counts(args.rs_db, col, lid)
        none_dj, text_dj = null_counts(args.dj_db, col, lid)
        if not (none_rs and text_rs) or d["rs"] != none_rs + text_rs or d["dj"] not in (none_dj, text_dj):
            return None
    if rest and not click_order(req, dj, rs, ctx):
        return None
    return "a missing value and the text null share one key" + (" (dates and series: W5-URL-8)" if rest else "")


def r_sorted(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("sl:w list sortBy") or not no_rows(diffs):
        return None
    key = parse_qs(urlsplit(req["path"]).query).get("sortBy", [""])[-1]
    col = SORTED.get(key.lstrip("-"))
    a, b = (ok(dj) or {}).get("data"), (ok(rs) or {}).get("data")
    if not col or not isinstance(a, list) or not isinstance(b, list) or not only(diffs, ".response.data["):
        return None
    way = "DESC" if key.startswith("-") else "ASC"
    order = [r[0] for r in sql(ctx["args"].rs_db, f"""SELECT s.id FROM url_shortener s JOIN user cu ON cu.id = s.created_by
                                                      JOIN user uu ON uu.id = s.updated_by ORDER BY {col} {way}, s.id
                                                      LIMIT {len(b)}""")]
    newest = sorted(a, key=lambda r: r["created_at"], reverse=True)
    fine = (sorted(r["id"] for r in a) == sorted(r["id"] for r in b) and [r["id"] for r in b] == order
            and [r["created_at"] for r in a] == [r["created_at"] for r in newest])
    return f"{key.lstrip('-')} is a sort key" if fine else None


RULES = (("W5-URL-1", r_target), ("W5-URL-5", r_short_rule), ("W5-URL-6", r_long_title), ("W5-URL-7", r_gone),
         ("W5-URL-10", r_audited), ("W5-URL-4", r_title), ("W5-URL-8", r_analytics), ("W5-URL-11", r_null_key),
         ("W5-URL-9", r_sorted))
