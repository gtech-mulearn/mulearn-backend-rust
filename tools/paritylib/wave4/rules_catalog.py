"""Wave 4a rules: the catalogue routes (`ct:`), written from the 2026-12-25 run (bde206e, seeds 1 and 2).

Read phase, checked against the Rust copy:
- `W4-CAT-9` the skill list as the README's "Skills" section defines it (an unknown `sortBy` sorts by name, ties by
  id; `perPage` 1 to 1000, a bad number the default; `pageIndex` at least 1), recomputed: ids, names and paging;
- `W4-CAT-1` the 8 category and channel method/path pairs Django routes and cannot serve: Django's 500, Rust's 405.
Write phase (the setup's rows are gone from the copies at replay time, so these read the row changes in the diffs
and the setup from the fixtures):
- `W4-CAT-4`, `W4-CAT-5`, `W4-CAT-2` a skill, category or channel the setup links to a task, project or event is not
  deleted: 400 with the use count the setup made, nothing written;
- `W4-CAT-3` a `discord_id` that is not 17 to 20 digits is 400 (on create in `message.general`, on edit under the
  field), nothing written; the later rename and delete of that channel differ only in the `discord_id` Django saved,
  and the channel list is Django's without the channel Rust refused and with the one Rust did not delete;
- `W4-CAT-7` an `invite_type` other than `Karma` or `Mucoin` is 400, nothing written;
- `W4-CAT-10` a registered address gets the same answer as any other, nothing written; the sender's sixth send
  within the hour (`referral send throttled`, counted from the requests) is 429, nothing written.
"""

from __future__ import annotations

import math

from ..core import sql
from ..wave3.rules_regions import path_query
from .catalog import catalog_write_requests, cmark
from .rules_answers import NOT_ALLOWED, delta, django_failed, envelope_only, general, ok, says, unchanged, unmasked

SORT = ("name", "code", "created_at", "updated_at", "is_active")
TEXT = "This {} is in use ({}: 1) and cannot be deleted."
IN_USE = {"skill delete used by task": ("s_task", "W4-CAT-4", TEXT.format("skill", "tasks") + " Deactivate it instead."),
          "skill delete used by project": ("s_proj", "W4-CAT-4",
                                           TEXT.format("skill", "projects") + " Deactivate it instead."),
          "category delete used": ("cat_used", "W4-CAT-5", TEXT.format("category", "events")),
          "channels delete used": ("ch_used", "W4-CAT-2", TEXT.format("channel", "tasks"))}
SNOWFLAKE = "Must be a Discord channel id: 17 to 20 digits."


def short(req: dict) -> str:
    return req["name"].removeprefix("ct:w ")


def py_int(text: str | None) -> int | None:
    try:
        return int(text) if text is not None else None
    except ValueError:
        return None


def skill_page(db: str, q: dict[str, str]) -> tuple[list[list[str]], dict]:
    """skills::read::list without `search`: the [id, name] rows of the page and the pagination object."""
    asked = q.get("sortBy") or "name"
    key = asked.removeprefix("-")
    descending = q.get("isAsc", "true").lower() != "true" or asked.startswith("-")
    column = f"s.{key if key in SORT else 'name'}"
    where = "s.is_active = 1" if q.get("activeOnly", "").lower() == "true" else "TRUE"
    per, page = py_int(q.get("perPage")), py_int(q.get("pageIndex"))
    per = 10 if per is None else min(max(per, 1), 1000)
    current = 1 if page is None else max(page, 1)
    rows = sql(db, f"""SELECT s.id, s.name FROM skill s WHERE {where}
                       ORDER BY {column} {'DESC' if descending else 'ASC'}, s.id ASC""")
    pagination = {"totalRecords": len(rows), "currentPage": current, "perPage": per,
                  "totalPages": math.ceil(len(rows) / per)}
    return rows[(current - 1) * per: current * per], pagination


def odd_paging(q: dict[str, str]) -> bool:
    """A parameter the port reads by its own rule: an unlisted sort key or a page number that is not positive."""
    sort = (q.get("sortBy") or "name").removeprefix("-")
    return sort not in SORT or any(k in q and (py_int(q[k]) or 0) < 1 for k in ("perPage", "pageIndex"))


def r_skill_list(req, dj, rs, diffs, ctx):
    if req["method"] != "GET" or not req["name"].startswith("ct:skill list") or ok(rs) is None:
        return None
    q = path_query(req)[1]
    if "search" in q or not odd_paging(q) or not (django_failed(dj) or ok(dj) is not None):
        return None
    rows, pagination = skill_page(ctx["args"].rs_db, q)
    got = ok(rs)
    fine = [[s["id"], s["name"]] for s in got["skills"]] == rows and got["pagination"] == pagination
    return "W4-CAT-9: the page as the port sorts and pages it" if fine else None


def r_not_allowed(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("ct:405 "):
        return None
    fine = django_failed(dj) and says(rs, 405, NOT_ALLOWED.format(req["method"])) and envelope_only(diffs)
    return "W4-CAT-1: a pair Django cannot serve answers 405" if fine else None


def r_in_use(req, dj, rs, diffs, ctx):
    name = short(req)
    if not req["name"].startswith("ct:w ") or name not in IN_USE:
        return None
    key, code, text = IN_USE[name]
    aimed = path_query(req)[0].rstrip("/").endswith(req["meta"]["fx"]["ids"][key])
    fine = (aimed and req["method"] == "DELETE" and says(rs, 400, text) and unchanged(diffs, "ct")
            and envelope_only(diffs) and (ok(dj) is not None or dj["status"] == 400))
    return f"{code}: in use, not deleted" if fine else None


def channel_cells(change: dict) -> dict:
    """The channel rows of a change without their `discord_id` (the first cell)."""
    return {k: sorted([r[1], r[2].split("|", 1)[1]] for r in change[k] if r[0] == "channel") for k in ("added", "removed")}


def r_channels(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("ct:w channels"):
        return None
    name, fx, seed = short(req), req["meta"]["fx"], req["meta"]["seed"]
    if name == "channels create not a snowflake":
        fine = (not req["body"]["discord_id"].isdigit() and ok(dj) is not None and rs["status"] == 400
                and general(rs) == [{"discord_id": [SNOWFLAKE]}] and unchanged(diffs, "ct") and envelope_only(diffs))
        return "W4-CAT-3: not a Discord id, nothing written" if fine else None
    if name == "channels edit with row id":
        fine = (req["body"]["discord_id"] == fx["ids"]["ch_free"] and ok(dj) is not None and rs["status"] == 400
                and general(rs) == [] and (rs["json"].get("message") or {}).get("discord_id") == [SNOWFLAKE]
                and unchanged(diffs, "ct") and envelope_only(diffs))
        return "W4-CAT-3: not a Discord id, nothing written" if fine else None
    if name in ("channels rename", "channels delete"):
        got = delta(diffs, "ct")
        if got is None or ok(dj) is None or ok(rs) is None or any(not d["path"].startswith("<rows:") for d in diffs):
            return None
        ids = {side: {r[2].split("|")[0] for k in ("added", "removed") for r in c[k]} for side, c in zip(("dj", "rs"), got)}
        fine = (channel_cells(got[0]) == channel_cells(got[1]) and ids["dj"] == {fx["ids"]["ch_free"]}
                and ids["rs"] == {f"13{seed}0000000000000001"})
        return "W4-CAT-3: only the discord_id Django saved differs" if fine else None
    if name == "channels list" and ok(dj) is not None and ok(rs) is not None:
        t = cmark(seed)
        mine = {r["name"]: unmasked(r) for r in ok(rs)["data"]}
        theirs = {r["name"]: unmasked(r) for r in ok(dj)["data"]}
        kept = mine.pop(f"{t} ch_used", None)
        refused = theirs.pop(f"{t} words", None)
        fine = (kept is not None and kept["discord_id"] == f"13{seed}0000000000000002" and refused is not None
                and not refused["discord_id"].isdigit() and mine == theirs
                and ok(rs)["pagination"]["count"] == ok(dj)["pagination"]["count"])
        return "W4-CAT-3/W4-CAT-2: without the refused channel, with the kept one" if fine else None
    return None


def sends_before(req: dict) -> int:
    """How many referral sends the caller made in this seed up to and including `req`."""
    count = 0
    for other in catalog_write_requests(req["meta"]["fx"], req["meta"]["seed"]):
        if other["path"].endswith("send-referral/") and other["meta"]["user"] == req["meta"]["user"]:
            count += 1
        if other["name"] == req["name"]:
            return count
    return 0


def r_referral(req, dj, rs, diffs, ctx):
    name = short(req)
    if not req["name"].startswith("ct:w referral send") or not unchanged(diffs, "ct") or not envelope_only(diffs):
        return None
    if name == "referral send registered":
        known = sql(ctx["args"].rs_db, "SELECT 1 FROM user WHERE email = %s", req["body"]["email"])
        fine = known and dj["status"] == 400 and says(rs, 200, "Invited successfully")
        return "W4-CAT-10: the same answer, nothing written" if fine else None
    if name == "referral send unknown type":
        fine = (req["body"]["invite_type"] not in ("Karma", "Mucoin") and ok(dj) is not None
                and says(rs, 400, "invite_type must be Karma or Mucoin."))
        return "W4-CAT-7: an unknown invite_type is 400" if fine else None
    if name != "referral send throttled":
        return None
    text = general(rs) or []
    fine = (ok(dj) is not None and rs["status"] == 429 and sends_before(req) == 6 and len(text) == 1
            and str(text[0]).startswith("Request was throttled."))
    return "W4-CAT-10: past 5 sends an hour, nothing written" if fine else None


RULES = (("W4-CAT-9", r_skill_list), ("W4-CAT-1", r_not_allowed), ("W4-CAT-2/4/5", r_in_use),
         ("W4-CAT-3", r_channels), ("W4-CAT-7/10", r_referral))
