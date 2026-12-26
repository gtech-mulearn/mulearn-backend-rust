"""Wave 5a karma voucher (`kv:`) rules. Each explains a whole request; codes are the ids of
`docs/modules/vouchers/README.md` (W5-KV-*), sensitive ones named by number and the rule Rust enforces.

- W5-KV-16 `not_allowed`: one of Django's eight method and path pairs: its 500, Rust's 405.
- W5-KV-3 `template_role`: the template for a learner, under `voucher.manage` only: Rust's 403; no row changed.
- W5-KV-3 `template_tasks`: the template for an Admin, under live tasks only: the same Sheet1, months and weeks;
  Rust's hashtags are the copy's tasks not deleted, sorted; Django's the same plus the deleted ones.
- W5-KV-12 `export`: the same header and rows (as multisets), Rust's in `created_at, id` order; with no voucher,
  Rust's file is the header alone.
- W5-KV-1 `karma_range`: a create with karma past INT, under karma 1 to 2,147,483,647: Rust's "Enter a valid
  karma"; no row changed.
- W5-KV-1 `self_issue`: a create naming the caller, under no self-issue: Rust's 400 and no row (the other copy's
  row is removed after the request).
- W5-KV-11 `deleted_task`: a create naming a deleted task: Rust's "Enter a valid task" and no row; Django's voucher
  for that task (removed after the request).
- W5-KV-1 `import_karma`: an imported row with karma -4, under karma 1 to 2,147,483,647: Rust's failed row and no
  voucher (the other copy's row is removed after the request).
- W5-KV-5 `repeated_row`: a row twice in one file: Rust took the first and failed the second "Duplicate row in the
  file."; Django took both (its second removed after the request); the first alike, with Rust's audit row.
- W5-KV-8 `failed_rows`: failed rows beside a valid one: the same rows, errors and Success; Rust's cells as text
  or null; the same vouchers, with Rust's audit row.
- W5-KV-14 `flat_general`: an import refusal: Django's message in a nested list, Rust's flat; no row changed.
- W5-KV-7 `not_workbook`: a file that is no workbook: Django's 500, Rust's 400 "Invalid file."; no row changed.
- W5-KV-2 `code_numbering`: the create after today's first code was deleted, under codes never reused: Django's
  voucher takes that code again, Rust's the serial after the highest issued today (its live codes and the codes
  its audit rows name); otherwise the same voucher, with Rust's audit row.
- W5-KV-1 `audit`, under an audit row per write: a write both servers take alike, Rust adding one audit row per
  voucher it made, changed or deleted (the voucher's code, `VOUCHER_<CREATE|UPDATE|DELETE|IMPORT>` by the caller).
"""

from __future__ import annotations

import re

from ..core import sql
from ..wave4.rules_answers import NOT_ALLOWED, body, delta, django_failed, general, rows_of, says, without

KARMA = "Enter a valid karma"
ACTION = {"POST": "CREATE", "PATCH": "UPDATE", "DELETE": "DELETE"}
SEVEN = ("muid", "karma", "hashtag", "month", "week", "description", "event")


def none() -> tuple[dict, dict]:
    return {"added": [], "removed": []}, {"added": [], "removed": []}


def change(diffs: list[dict]) -> tuple[dict, dict]:
    return delta(diffs, "kv") or none()


def body_only(diffs: list[dict], *prefixes: str) -> bool:
    """Every diff that is no row check starts with one of `prefixes`."""
    return all(d["path"].startswith(prefixes) for d in diffs if not d["path"].startswith("<rows:"))


def still(c: dict) -> bool:
    return not c["added"] and not c["removed"]


def codes(c: dict) -> list[str]:
    """The codes of the vouchers a change made, changed or deleted."""
    return sorted({r[1] for r in c["added"] + c["removed"] if r[0] == "v"})


def audited(req: dict, crs: dict, made: list[str]) -> bool:
    """Rust's audit rows in `crs`: one added per code of `made`, the request's action, by the caller."""
    act = "IMPORT" if req["path"].endswith("import/") else ACTION.get(req["method"])
    added, removed = rows_of(crs, "sal")
    return not removed and sorted(r[1] for r in added) == sorted(made) \
        and all(r[2] == f"VOUCHER_{act}|{req['meta']['user']}" for r in added)


def same_but_audit(req: dict, cdj: dict, crs: dict) -> bool:
    return rows_of(cdj, "sal") == ([], []) and without(crs, "sal") == cdj and audited(req, crs, codes(cdj))


def sheets(res: dict) -> dict:
    j = res["json"]
    return j.get("<xlsx>", {}) if isinstance(j, dict) else {}


def column(rows: list[list[str]], n: int) -> list[str]:
    return [r[n] for r in rows[1:] if len(r) > n and r[n] != ""]


def not_allowed(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("kv:405 ") or not django_failed(dj):
        return None
    if rs["status"] != 405 or general(rs) != [NOT_ALLOWED.format(req["method"])]:
        return None
    return f"{req['method']} here always failed in Django: Rust's 405"


def template_role(req, dj, rs, diffs, ctx):
    if req["name"] != "kv:r template learner" or dj["status"] != 200 or "Data Definitions" not in sheets(dj):
        return None
    return "voucher.manage only: Rust's 403" if rs["status"] == 403 and body_only(diffs, ".") else None


def template_tasks(req, dj, rs, diffs, ctx):
    a, b = sheets(dj), sheets(rs)
    if req["name"] != "kv:w template" or dj["status"] != 200 or rs["status"] != 200 or set(a) != set(b):
        return None
    if a.get("Sheet1") != b.get("Sheet1") or "Data Definitions" not in a:
        return None
    da, db = a["Data Definitions"], b["Data Definitions"]
    if da[:1] != db[:1] or column(da, 1) != column(db, 1) or column(da, 2) != column(db, 2):
        return None
    gone = {r[0] for r in sql(ctx["args"].rs_db, "SELECT hashtag FROM task_list WHERE is_deleted = 1")}
    live = sorted(sql(ctx["args"].rs_db, "SELECT hashtag FROM task_list WHERE is_deleted = 0"), key=lambda r: r[0])
    if column(db, 0) != [r[0] for r in live] or sorted(column(da, 0)) != sorted(column(db, 0) + list(gone)):
        return None
    return f"live tasks only, sorted: Rust leaves out {len(gone)} deleted task(s)"


def export(req, dj, rs, diffs, ctx):
    if req["name"] not in ("kv:r export empty", "kv:w export") or dj["status"] != 200 or rs["status"] != 200:
        return None
    a, b = (r["json"].get("<csv>") if isinstance(r["json"], dict) else None for r in (dj, rs))
    if a is None or b is None or not body_only(diffs, ".<csv>"):
        return None
    if not a:
        return "no voucher: Rust's file is the header alone" if len(b) == 1 and "code" in b[0] else None
    if a[0] != b[0] or sorted(a[1:]) != sorted(b[1:]):
        return None
    at, key = a[0].index("created_at"), a[0].index("id")
    return "the same rows, Rust's in created_at, id order" if b[1:] == sorted(b[1:], key=lambda r: (r[at], r[key])) \
        else None


def karma_range(req, dj, rs, diffs, ctx):
    if req["name"] != "kv:w create karma past int" or req["body"]["karma"] <= 2_147_483_647:
        return None
    cdj, crs = change(diffs)
    if not django_failed(dj) or rs["status"] != 400 or KARMA not in str(rs["json"].get("message")):
        return None
    return "karma 1 to 2,147,483,647: Rust's 400" if still(cdj) and still(crs) else None


def made_by_django_only(diffs: list[dict], test) -> bool:
    """Django made one voucher passing `test` (its row) and Rust changed nothing."""
    cdj, crs = change(diffs)
    return still(crs) and not cdj["removed"] and len(cdj["added"]) == 1 and test(cdj["added"][0])


def self_issue(req, dj, rs, diffs, ctx):
    caller = req["meta"]["user"]
    if req["name"] != "kv:w create self" or dj["status"] != 200 or rs["status"] != 400:
        return None
    return "no self-issue: Rust's 400" if made_by_django_only(diffs, lambda r: r[2] == caller == r[10]) else None


def deleted_task(req, dj, rs, diffs, ctx):
    task = req["meta"]["fx"]["task_gone"]
    if req["name"] != "kv:w create deleted task" or dj["status"] != 200 or rs["status"] != 400:
        return None
    if (rs["json"].get("message") or {}).get("task") != ["Enter a valid task"]:
        return None
    return "a deleted task: Rust's \"Enter a valid task\"" if made_by_django_only(diffs, lambda r: r[3] == task) else None


def imported(res: dict) -> tuple[list, list]:
    r = body(res) if isinstance(body(res), dict) else {}
    return r.get("Success") or [], r.get("Failed") or []


def import_karma(req, dj, rs, diffs, ctx):
    if req["name"] != "kv:w import negative karma" or dj["status"] != 200 or rs["status"] != 200:
        return None
    (sdj, fdj), (srs, frs) = imported(dj), imported(rs)
    if fdj or srs or len(sdj) != 1 or sdj[0].get("karma") != -4 or len(frs) != 1 or frs[0].get("karma") != "-4":
        return None
    return "karma 1 to 2,147,483,647 on every path: Rust failed the row" \
        if made_by_django_only(diffs, lambda r: r[4] == "-4") else None


def repeated_row(req, dj, rs, diffs, ctx):
    if req["name"] != "kv:w import repeated row" or dj["status"] != 200 or rs["status"] != 200:
        return None
    (sdj, fdj), (srs, frs) = imported(dj), imported(rs)
    if fdj or len(sdj) != 2 or srs != sdj[:1] or len(frs) != 1 or frs[0].get("error") != "Duplicate row in the file.":
        return None
    cdj, crs = change(diffs)
    first = sorted(cdj["added"])[:1]
    if cdj["removed"] or len(cdj["added"]) != 2 or without(crs, "sal") != {"added": first, "removed": []}:
        return None
    return "a repeated row: Rust took it once" if audited(req, crs, [r[1] for r in first]) else None


def failed_rows(req, dj, rs, diffs, ctx):
    if req["name"] != "kv:w import failed rows" or dj["status"] != 200 or rs["status"] != 200:
        return None
    (sdj, fdj), (srs, frs) = imported(dj), imported(rs)
    if sdj != srs or len(fdj) != len(frs) or not body_only(diffs, ".response.Failed"):
        return None
    text = lambda v: None if v is None else str(v)  # noqa: E731
    for a, b in zip(fdj, frs):
        if a.get("error") != b.get("error") or any(text(a.get(k)) != b.get(k) for k in SEVEN):
            return None
    cdj, crs = change(diffs)
    return f"{len(frs)} failed rows: Rust's cells as text" if same_but_audit(req, cdj, crs) else None


def flat_general(req, dj, rs, diffs, ctx):
    a, b = general(dj), general(rs)
    if not req["name"].startswith("kv:w import") or dj["status"] != rs["status"] or not a or not b:
        return None
    cdj, crs = change(diffs)
    if a != [b] or not still(cdj) or not still(crs) or not body_only(diffs, ".message.general"):
        return None
    return f"Rust's general message is a flat list ({b[0]!r})"


def not_workbook(req, dj, rs, diffs, ctx):
    cdj, crs = change(diffs)
    if req["name"] != "kv:w import not a workbook" or not still(cdj) or not still(crs):
        return None
    return "no workbook: Rust's 400" if django_failed(dj) and says(rs, 400, "Invalid file.") else None


def code_numbering(req, dj, rs, diffs, ctx):
    fx = req["meta"]["fx"]
    if req["name"] != "kv:w create after delete" or not body_only(diffs, ".response.code"):
        return None
    a, b = (body(dj) or {}).get("code"), (body(rs) or {}).get("code")
    cdj, crs = change(diffs)
    if a != fx["coded"] or not isinstance(b, str) or not re.fullmatch(re.escape(a[:7]) + r"[0-9]{4,}", b):
        return None
    issued = sql(ctx["args"].rs_db, f"""SELECT MAX(CAST(SUBSTRING(c, 8) AS UNSIGNED)) FROM (
        SELECT code AS c FROM voucher_log WHERE code LIKE '{a[:7]}%' AND code <> '{b}'
        UNION ALL SELECT entity_id FROM system_action_log WHERE entity_name = 'voucher_log'
          AND entity_id LIKE '{a[:7]}%' AND entity_id <> '{b}') AS t""")[0][0]
    if int(b[7:]) != int(issued) + 1 or len(cdj["added"]) != 1 or cdj["removed"]:
        return None
    mine = [r[:1] + [b] + r[2:] for r in cdj["added"]]
    if without(crs, "sal") != {"added": mine, "removed": []} or not audited(req, crs, [b]):
        return None
    return f"codes never reused: Django's {a} again, Rust's {b} after today's highest"


def audit(req, dj, rs, diffs, ctx):
    got = delta(diffs, "kv")
    if not got or any(not d["path"].startswith("<rows:") for d in diffs) or not same_but_audit(req, *got):
        return None
    return f"the same change; Rust adds {len(codes(got[0]))} audit row(s)"


RULES = [
    ("W5-KV-16", not_allowed),
    ("W5-KV-3", template_role),
    ("W5-KV-3", template_tasks),
    ("W5-KV-12", export),
    ("W5-KV-1", karma_range),
    ("W5-KV-1", self_issue),
    ("W5-KV-11", deleted_task),
    ("W5-KV-1", import_karma),
    ("W5-KV-5", repeated_row),
    ("W5-KV-8", failed_rows),
    ("W5-KV-14", flat_general),
    ("W5-KV-7", not_workbook),
    ("W5-KV-2", code_numbering),
    ("W5-KV-1", audit),
]
