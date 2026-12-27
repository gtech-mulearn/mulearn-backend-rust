"""Wave 4d leftovers (`lf:`) rules for the spreadsheets and the service routes, and the helpers `rules_leftovers`
shares (wired through its `RULES`). Codes are the bug numbers of `docs/modules/{tasks,groups,achievements}/README.md`
and `docs/modules/notify/push.md`; W2-IGA-72 and W2-TSK-34 are new (see `w4_7_bugs_t7.md`).

- `W2-TSK-1` `not_routed`: the six task pairs Django routed but failed on: Django's 500, Rust's 405 with DRF's
  text; the task types, and the task or type the path names, the same in both copies.
- `W2-TSK-33` `template_order`: the import template: the same `Sheet1`, and each `Data Definitions` column the
  same names, Rust's in the order `tasks::sheets` builds them (levels by level order, then id; the other
  lists by id; recomputed from the copy), Django's as MySQL returned them.
- `W2-IGA-72, W1-B40, W2-IGA-73` `ig_csv`: the groups CSV: the same groups, columns and cells but four: in
  `media_content_links` Django wrote each date as `datetime.date(y, m, d)` and in `impact_projects` each
  project as an `OrderedDict` (Python's repr of the serializer's objects), Rust ISO dates and plain dicts, the
  values equal; `community_partners` the same partners, Rust's in the order they were linked (W1-B40);
  `mentors` the same mentors, Rust's in the order they were linked (W2-IGA-73; the dev clone's groups have
  several).
- `W2-TSK-32` `import_rows`: `w import`: the same tasks made and the same failed rows, but Rust's failed rows keep
  every cell of the uploaded row (Django dropped the five lookup cells of a row that failed a lookup);
  `w import folded hashtag`: the hashtag of the seed's first import in capitals: Django's 500 (an exact
  compare, so its insert broke the unique key), Rust's row failed as taken; no row changed in either copy;
  `w import bad karma`: Django made neither row and answered its serializer's errors, Rust failed the bad row
  alone and made the good one (the task row it added checked); `w task csv after`: the same tasks but that one.
- `W2-TSK-34` `not_a_workbook`: a file that is not an `.xlsx`: Django's 500, Rust's 400, no row changed.
- `W2-IGA-69` `claim_dates`: a bound with a time: the same answer and job, but Django queued the text as sent and
  Rust its date part.
- `W2-NTF-10` `push_title`: a test push whose `title` is not text: Django's 500, Rust's 400 "title must be text.",
  no row changed.
"""

from __future__ import annotations

import ast
import collections
import re

from ..core import sql, xlsx_sheets
from ..wave2.rules_groups import linked_in_order
from .d_common import mark, tag
from .rules_answers import NOT_ALLOWED, body, canon, django_failed, general, says

ROOT, T = "/api/v1/", "dashboard/task/"
LOOKUPS = ("level", "channel", "type", "ig", "org")
LOOKUP_ERRORS = ("Invalid channel: ", "Invalid task type: ", "Invalid level: ", "Invalid interest group: ",
                 "Invalid organization: ", "Invalid event: ")
NOT_ROUTED = (("DELETE", r"list-task-type/"), ("PUT", r"list-task-type/"), ("GET", r"task-type/([^/]+)/"),
              ("POST", r"task-type/([^/]+)/"), ("PATCH", r"pending/"), ("GET", r"([^/]+)/review/"))
TEMPLATE = ("SELECT name FROM level ORDER BY level_order, id", "SELECT name FROM channel ORDER BY id",
            "SELECT title FROM task_type ORDER BY id", "SELECT name FROM interest_group ORDER BY id",
            "SELECT code FROM organization ORDER BY id")
IG_CELLS = ("media_content_links", "community_partners", "impact_projects", "mentors")
LINK_ORDERED = {"community_partners": "id", "mentors": "muid"}  # cards' lists in link order (W1-B40, W2-IGA-73)
NOT_XLSX = "The file is not a readable .xlsx workbook."
NO_CHANGE = {"added": [], "removed": []}


def short(req: dict) -> str:
    return req["name"].removeprefix("lf:")


def under(req: dict, prefix: str) -> str | None:
    """The rest of the request's path (query included) after `/api/v1/<prefix>`, or None."""
    return req["path"][len(ROOT + prefix):] if req["path"].startswith(ROOT + prefix) else None


def one(db: str, query: str, *args: str) -> str | None:
    rows = sql(db, query, *args)
    return rows[0][0] if rows and rows[0][0] != "NULL" else None


def delta_of(diffs: list[dict]) -> tuple[dict, dict] | None:
    """(Django's, Rust's) change of the `lf` rows when they differ, else None."""
    return next(((d["dj"], d["rs"]) for d in diffs if d["path"] == "<rows:lf>"), None)


def is_500_page(res: dict) -> bool:
    """Django's own error page: a view that returned nothing."""
    raw = res["json"].get("<non-json>") if isinstance(res["json"], dict) else None
    return res["status"] == 500 and isinstance(raw, str) and "Server Error (500)" in raw


def sound(res: dict) -> bool:
    """An envelope consistent with its status: `hasError` for a refusal, `statusCode` the status (Django's 403
    without a valid token says 1000). A body that is not an envelope (a file, Django's error page) passes."""
    j = res["json"]
    if not isinstance(j, dict) or "hasError" not in j:
        return True
    codes = (res["status"], 1000) if res["status"] == 403 else (res["status"],)
    return j["hasError"] is (res["status"] >= 400) and j.get("statusCode") in codes


def guarded(rules: tuple) -> tuple:
    """Each rule, explaining a request only when both envelopes are sound."""
    def guard(rule):
        return lambda req, dj, rs, *rest: rule(req, dj, rs, *rest) if sound(dj) and sound(rs) else None
    return tuple((code, guard(rule)) for code, rule in rules)


def not_routed(req, dj, rs, diffs, ctx):
    rest, a = under(req, T), ctx["args"]
    pair = next(((m, re.fullmatch(p, rest)) for m, p in NOT_ROUTED if rest is not None and m == req["method"]
                 and re.fullmatch(p, rest)), None)
    if pair is None or not django_failed(dj) or not says(rs, 405, NOT_ALLOWED.format(req["method"])):
        return None
    table = "task_list" if rest.endswith("/review/") else "task_type"
    same = lambda q, *x: sql(a.rs_db, q, *x) == sql(a.dj_db, q, *x)  # noqa: E731
    if not same("SELECT id, title, updated_at FROM task_type ORDER BY id"):
        return None
    if pair[1].groups() and not (sql(a.rs_db, f"SELECT id FROM {table} WHERE id = %s", pair[1].group(1))
                                 and same(f"SELECT * FROM {table} WHERE id = %s", pair[1].group(1))):
        return None
    return f"{req['method']} {rest}: Django 500, Rust 405, nothing changed"


def column(rows: list[list[str]], c: int) -> list[str]:
    return [r[c] for r in rows[1:] if len(r) > c and r[c] != ""]


def template_order(req, dj, rs, diffs, ctx):
    if req["method"] != "GET" or under(req, T + "base-template/") != "":
        return None
    a, b = (r["json"].get("<xlsx>") if isinstance(r["json"], dict) else None for r in (dj, rs))
    if not a or not b or list(a) != list(b) or a.get("Sheet1") != b.get("Sheet1") or "Data Definitions" not in b:
        return None
    if not all(d["path"].startswith(".<xlsx>.Data Definitions[") for d in diffs):
        return None
    x, y = a["Data Definitions"], b["Data Definitions"]
    if not x or x[0] != y[0] or len(y[0]) != 6:
        return None
    for c, query in enumerate(TEMPLATE):
        want = [v for (v,) in sql(ctx["args"].rs_db, query) if v not in ("", "NULL")]
        if column(y, c) != want or sorted(column(x, c)) != sorted(want):
            return None
    if column(x, 5) != column(y, 5):
        return None
    return "the same template; Rust's reference columns in its fixed order (id; levels by level order)"


def literal(text: str):
    """A CSV cell Django wrote with Python's `str()`: a literal, `datetime.date(y, m, d)` read as its ISO text
    and `OrderedDict([...])` as a dict; raises ValueError on anything else."""
    def ev(n):
        if isinstance(n, ast.Constant):
            return n.value
        if isinstance(n, (ast.List, ast.Tuple)):
            return [ev(x) for x in n.elts]
        if isinstance(n, ast.Dict):
            return {ev(k): ev(v) for k, v in zip(n.keys, n.values)}
        if isinstance(n, ast.Call) and not n.keywords:
            name, args = ast.unparse(n.func), [ev(x) for x in n.args]
            if name == "datetime.date" and len(args) == 3 and all(isinstance(v, int) for v in args):
                return "%04d-%02d-%02d" % tuple(args)
            if name == "OrderedDict" and len(args) <= 1:
                return {k: v for k, v in (args[0] if args else [])}
        raise ValueError(ast.dump(n)[:80])
    try:
        return ev(ast.parse(text, mode="eval").body)
    except SyntaxError as e:
        raise ValueError(str(e)) from e


def ig_csv(req, dj, rs, diffs, ctx):
    if req["method"] != "GET" or under(req, "dashboard/ig/csv/") != "":
        return None
    a, b = (r["json"].get("<csv>") if isinstance(r["json"], dict) else None for r in (dj, rs))
    if not a or not b or a[0] != b[0] or len(a) != len(b) or not set(IG_CELLS) <= set(b[0]):
        return None
    cols = {b[0].index(k) for k in IG_CELLS}
    if not all((m := re.fullmatch(r"\.<csv>\[(\d+)\]\[(\d+)\]", d["path"])) and int(m.group(2)) in cols
               for d in diffs):
        return None
    head, cards, n = b[0], [], 0
    for x, y in zip(a[1:], b[1:]):
        if x[0] != y[0]:
            return None
        for c in cols:
            if x[c] == y[c]:
                continue
            try:
                theirs, mine = literal(x[c]), literal(y[c])
            except ValueError:
                return None
            if head[c] in LINK_ORDERED:
                key = LINK_ORDERED[head[c]]
                by_key = lambda v: sorted(v, key=lambda p: str(p.get(key)))  # noqa: E731
                if not all(isinstance(v, list) and all(isinstance(p, dict) for p in v) for v in (theirs, mine)) \
                        or canon(by_key(theirs)) != canon(by_key(mine)):
                    return None
                cards.append({"id": y[0], head[c]: mine})
            elif canon(theirs) != canon(mine):
                return None
            n += 1
    if not n or not linked_in_order(ctx, cards):
        return None
    return (f"the same groups; {n} cells written as Python reprs by Django (dates, OrderedDict) or partners and "
            "mentors in link order")


def uploaded(req: dict) -> list[dict] | None:
    """The rows of the workbook the request uploaded, by header, a blank cell as None."""
    raw, bound = req.get("body"), re.search(r"boundary=(\S+)", req.get("ctype") or "")
    start = raw.find(b"PK\x03\x04") if isinstance(raw, bytes) else -1
    if start < 0 or not bound:
        return None
    rows = next(iter(xlsx_sheets(raw[start:raw.rfind(b"\r\n--" + bound.group(1).encode())]).values()))
    return [{h: (r[i] if i < len(r) and r[i] != "" else None) for i, h in enumerate(rows[0])} for r in rows[1:]]


def kept(rows: list[dict], failed: list) -> bool:
    """Rust's failed rows are uploaded rows, every cell kept, with an error."""
    return all(isinstance(f, dict) and isinstance(f.get("error"), str)
               and {k: v for k, v in f.items() if k != "error"} in rows for f in failed)


def dropped(row: dict) -> dict:
    """The row as Django reported it: without its lookup cells once it reached the lookups."""
    return {k: v for k, v in row.items() if k not in LOOKUPS} if row["error"].startswith(LOOKUP_ERRORS) else row


def answered(task: list[str]) -> dict:
    """The import's success item for a `task` row of `lf_rows` (hashtag ... event)."""
    cells = [None if v == "NULL" else v for v in task[1:13]]
    out = dict(zip(("hashtag", "title", "description", "karma", "usage_count", "variable_karma", *LOOKUPS, "event"),
                   cells))
    return out | {"karma": number(out["karma"]), "usage_count": number(out["usage_count"]),
                  "variable_karma": {"0": False, "1": True}.get(out["variable_karma"], out["variable_karma"])}


def number(cell: str | None) -> int | str | None:
    """A whole-number cell as an int; anything else as it is."""
    return int(cell) if isinstance(cell, str) and re.fullmatch(r"-?\d+", cell) else cell


def created(row: dict) -> dict:
    """The success item an uploaded row makes: its cells, `karma` and `usage_count` as numbers (1 by default),
    `variable_karma` as a boolean."""
    return row | {"karma": number(row["karma"]), "usage_count": number(row["usage_count"] or "1"),
                  "variable_karma": row["variable_karma"] == "TRUE"}


def made(change: dict, seed: int, key: str) -> list[list[str]]:
    return [r for r in change["added"] if r[0] == "task" and r[1] == f"{tag(seed)}{key}"]


def import_rows(req, dj, rs, diffs, ctx):
    n, s, a = short(req), req["meta"]["seed"], ctx["args"]
    if n == "w task csv after":
        return csv_after(req, dj, rs, diffs, ctx)
    if not n.startswith("w import") or under(req, T + "import/") != "":
        return None
    rows, mine, got = uploaded(req), body(rs) if rs["status"] == 200 else None, delta_of(diffs)
    if rows is None or not isinstance(mine, dict) or not kept(rows, mine.get("Failed") or []):
        return None
    if n == "w import folded hashtag":
        h = (mine["Failed"][0] if len(mine["Failed"]) == 1 else {}).get("hashtag")
        # the copy holds the first import's task (a live run) or, after forget_lf, no task of the seed (a replay)
        held = one(a.rs_db, "SELECT COUNT(*) FROM task_list WHERE hashtag = %s", h) != "0" or one(
            a.rs_db, "SELECT COUNT(*) FROM task_list WHERE hashtag LIKE %s", f"{tag(s)}%") == "0"
        fine = (django_failed(dj) and mine["Success"] == [] and isinstance(h, str) and h != h.lower()
                and h.lower() == f"{tag(s)}full" and mine["Failed"][0]["error"] == f"Duplicate hashtag in database: {h}"
                and held and got is None)
        return "the first import's hashtag in capitals: Django 500, Rust failed it as taken" if fine else None
    theirs = body(dj) if dj["status"] == 200 else None
    if not isinstance(theirs, dict):
        return None
    if n == "w import bad karma":
        errors = theirs.get("Failed")
        bad = [f for f in mine["Failed"] if f["error"] == "karma: A valid integer is required."]
        good = made(got[1], s, "good") if got else []
        fine = (theirs.get("Success") == [] and len(errors or []) == 1 and isinstance(errors[0], list)
                and {"karma": ["A valid integer is required."]} in errors[0] and len(bad) == len(mine["Failed"]) == 1
                and got[0] == NO_CHANGE and len(good) == 1 and got[1] == {"added": good, "removed": []}
                and mine["Success"] == [answered(good[0])]
                and answered(good[0]) == next(created(r) for r in rows if r["hashtag"] == f"{tag(s)}good")
                and good[0][13:19] == ["1", "0", "draft", "approved", *[one(
                    a.rs_db, "SELECT muid FROM user WHERE id = %s", req["meta"]["user"])] * 2])
        return "a bad karma beside a good row: Django made neither, Rust the good one" if fine else None
    pairs = sorted(map(canon, theirs.get("Failed") or [])) == sorted(canon(dropped(f)) for f in mine["Failed"])
    if theirs.get("Success") == mine.get("Success") and pairs and got is None and mine["Failed"]:
        return f"the same tasks; Rust's {len(mine['Failed'])} failed rows keep every cell"
    return None


def csv_after(req, dj, rs, diffs, ctx):
    a, b = (r["json"].get("<csv>") if isinstance(r["json"], dict) else None for r in (dj, rs))
    if not a or not b or a[0] != b[0] or not {"id", "hashtag", "updated_at", "created_at"} <= set(b[0]):
        return None
    head, s = b[0], req["meta"]["seed"]
    blank = {head.index(k) for k in ("id", "updated_at", "created_at")}
    norm = lambda rows: collections.Counter(tuple("" if i in blank else v for i, v in enumerate(r)) for r in rows)  # noqa: E731
    extra, missing = norm(b[1:]) - norm(a[1:]), norm(a[1:]) - norm(b[1:])
    rows = list(extra.elements())
    who = one(ctx["args"].rs_db, "SELECT full_name FROM user WHERE id = %s", req["meta"]["user"])
    twin = [dict(zip(head, r)) for r in norm(a[1:]) if dict(zip(head, r)).get("hashtag") == f"{tag(s)}minimal"]
    # the bad-karma import's good row: the minimal import's row (both Django's and Rust's) but for three cells
    want = twin[0] | {"hashtag": f"{tag(s)}good", "title": f"{mark(s)} lf good", "karma": "20"} if twin else None
    fine = (not missing and len(rows) == 1 and want is not None and dict(zip(head, rows[0])) == want
            and want.get("created_by") == who and want.get("type") == req["meta"]["fx"]["type"])
    return "the same tasks, and the good row only Rust's bad-karma import made" if fine else None


def not_a_workbook(req, dj, rs, diffs, ctx):
    raw = req.get("body") if isinstance(req.get("body"), bytes) else b""
    if under(req, T + "import/") != "" or b"PK\x03\x04" in raw or b'filename="' not in raw:
        return None
    if django_failed(dj) and says(rs, 400, NOT_XLSX) and delta_of(diffs) is None:
        return "a file that is not a workbook: Django 500, Rust 400, no change"
    return None


def claim_dates(req, dj, rs, diffs, ctx):
    sent, got = req.get("body"), delta_of(diffs)
    if under(req, "dashboard/achievement/bulk-claim/") != "" or not isinstance(sent, dict) or got is None:
        return None
    if any(d["path"] != "<rows:lf>" for d in diffs):
        return None
    jobs = [[r for r in c["added"] if r[0] == "queued"] for c in got]
    rest = [{k: [r for r in c[k] if r[0] != "queued"] for k in c} for c in got]
    lo, hi = str(sent.get("date_from")), str(sent.get("date_to"))
    if rest[0] != rest[1] or [len(j) for j in jobs] != [1, 1] or "T" not in lo + hi:
        return None
    theirs, mine = jobs[0][0], jobs[1][0]
    if theirs[2:4] == [lo, hi] and mine[2:4] == [lo[:10], hi[:10]] and theirs[:2] + theirs[4:] == mine[:2] + mine[4:]:
        return f"a bound with a time: Django queued {lo!r}, Rust {lo[:10]!r}"
    return None


def push_title(req, dj, rs, diffs, ctx):
    title = (req.get("body") or {}).get("title") if isinstance(req.get("body"), dict) else None
    if under(req, "push/admin/test/") != "" or title is None or isinstance(title, str):
        return None
    if django_failed(dj) and says(rs, 400, "title must be text.") and delta_of(diffs) is None and general(rs):
        return f"title {title!r}: Django 500, Rust 400, no change"
    return None


RULES = (("W2-TSK-1", not_routed), ("W2-TSK-33", template_order), ("W2-IGA-72-W1-B40", ig_csv),
         ("W2-TSK-32", import_rows), ("W2-TSK-34", not_a_workbook), ("W2-IGA-69", claim_dates),
         ("W2-NTF-10", push_title))
