"""Wave 4d `lf:` spreadsheets: the task CSV (W2-TSK-31: Rust sorts by id without `sortBy`), the task import of
small workbooks built here (W2-TSK-32: Rust checks each row's fields and fails a bad row alone, keeps a failed
row's cells and compares hashtags as MySQL does), the import template (W2-TSK-33: built in memory), the
groups CSV (W2-IGA-70: id order) and the six task method and path pairs Django routed but always failed on
(W2-TSK-1: Django 500, Rust 405).

Reads go to the seed's rows; writes are the Associate's (`assoc`, a role `setup_lf` grants) imports. Every task an
import makes has the hashtag prefix `#w4d<seed>-` and the title prefix `W4D<seed> lf`; `forget_lf` deletes them.
"""

from __future__ import annotations

from ..core import sql
from .d_common import mark, multipart, nth, tag, workbook

T, IG = "dashboard/task/", "dashboard/ig/"
XLSX = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
HEAD = ["hashtag", "title", "description", "karma", "usage_count", "variable_karma", "level", "channel", "type", "ig",
        "org", "event"]
EVENTS = ("LearningFest", "Top100")  # the two legacy events both servers accept
SAFE = "NOT ({col} LIKE '%<%' OR {col} LIKE '%&%')"  # the workbook helper writes cells as they are
# CSV columns each server fills for itself: the task id, `updated_at` and `created_at`
NEW_CELLS = (r"\.<csv>\[\d+\]\[(0|16|19)\]",)


def sheet_fixtures(db: str, seed: int) -> dict:
    pick = lambda q, off=0: nth(sql(db, q), seed, off)[0]  # noqa: E731
    return {"type_id": pick("SELECT id FROM task_type ORDER BY id"),
            "task_id": pick("SELECT id FROM task_list WHERE active = 1 AND is_deleted = 0 ORDER BY id"),
            "level": pick(f"SELECT name FROM level WHERE {SAFE.format(col='name')} ORDER BY level_order, id"),
            "channel": pick(f"SELECT name FROM channel WHERE {SAFE.format(col='name')} ORDER BY id"),
            "type": pick(f"SELECT title FROM task_type WHERE {SAFE.format(col='title')} ORDER BY id", 1),
            "ig": pick(f"SELECT name FROM interest_group WHERE {SAFE.format(col='name')} ORDER BY id"),
            "org": pick("SELECT code FROM organization WHERE org_type = 'College' AND code REGEXP '^[A-Z0-9]+$' "
                        "ORDER BY id"),
            "taken": pick(f"SELECT hashtag FROM task_list WHERE {SAFE.format(col='hashtag')} ORDER BY id", 2),
            "event": nth(EVENTS, seed)}


def sheet_reads(add, fx: dict, seed: int) -> None:
    add("r task csv admin", "GET", f"{T}csv/", "admin")
    add("r task csv search", "GET", f"{T}csv/?search=task-{seed}", "admin")
    add("r task csv sorted", "GET", f"{T}csv/?sortBy=-title", "admin")
    add("r task csv learner", "GET", f"{T}csv/", "c_pub")
    add("r task csv anon", "GET", f"{T}csv/")
    for who in ("admin", "c_pub", None):
        add(f"r task template {who or 'anon'}", "GET", f"{T}base-template/", who)
    for who in ("admin", "c_pub", None):
        add(f"r ig csv {who or 'anon'}", "GET", f"{IG}csv/", who)
    # W2-TSK-1: the view methods do not take these routes' arguments, so Django fails before any write
    for method, path, shape in (("DELETE", "list-task-type/", "list-task-type"),
                                ("PUT", "list-task-type/", "list-task-type"),
                                ("GET", f"task-type/{fx['type_id']}/", "task-type id"),
                                ("POST", f"task-type/{fx['type_id']}/", "task-type id"),
                                ("PATCH", "pending/", "pending"),
                                ("GET", f"{fx['task_id']}/review/", "id review")):
        add(f"r 405 {method} {shape}", method, f"{T}{path}", "admin", {} if method != "GET" else None)


def row(seed: int, key: str, title: str | None = None, **cells) -> list[str]:
    """One import row: a marked hashtag and title, then the cells given by header name."""
    out = {"hashtag": f"{tag(seed)}{key}", "title": f"{mark(seed)} lf {key}" if title is None else title,
           "variable_karma": "FALSE", **cells}
    return [out.get(h, "") or "" for h in HEAD]


def upload(rows: list[list[str]], field: str = "task_list", name: str = "tasks.xlsx", head=HEAD) -> dict:
    return multipart({}, {field: (name, XLSX, workbook([list(head), *rows]))})


def sheet_writes(add, fx: dict, seed: int) -> None:
    s, m, i = seed, mark(seed), f"{T}import/"
    full = dict(description=f"{m} lf imported", karma="50", usage_count="2", level=fx["level"],
                channel=fx["channel"], type=fx["type"], ig=fx["ig"], org=fx["org"], event=fx["event"])
    rows = [row(s, "full", **full),
            row(s, "plain", karma="30", usage_count="1", type=fx["type"], variable_karma="TRUE"),
            row(s, "full", title=f"{m} lf twice", type=fx["type"]),  # repeated in the file
            [fx["taken"], f"{m} lf taken", "", "", "", "FALSE", "", "", fx["type"], "", "", ""],  # in task_list
            row(s, "untitled", title="", type=fx["type"]),
            ["", f"{m} lf no hashtag", "", "", "", "FALSE", "", "", fx["type"], "", "", ""],
            row(s, "badchannel", type=fx["type"], channel=f"{m} no channel"),
            row(s, "badtype", type=f"{m} no type"),
            row(s, "badlevel", type=fx["type"], level=f"{m} no level"),
            row(s, "badig", type=fx["type"], ig=f"{m} no group"),
            row(s, "badorg", type=fx["type"], org=f"NOPE{s}"),
            row(s, "badevent", type=fx["type"], event="Hackathon")]
    add("w import", "POST", i, "assoc", **upload(rows))
    add("w import csv", "GET", f"{T}csv/?search={m}&sortBy=hashtag", "assoc", mask=NEW_CELLS)
    add("w import file field", "POST", i, "assoc", **upload([row(s, "viafile", type=fx["type"])], field="file"))
    # W2-TSK-32: the same hashtag in capitals (Django misses it and its insert breaks the unique key)
    add("w import folded hashtag", "POST", i, "assoc",
        **upload([row(s, "FULL", title=f"{m} lf folded", type=fx["type"])]))
    # W2-TSK-32: a bad karma beside a good row (Django creates neither)
    add("w import bad karma", "POST", i, "assoc", **upload([row(s, "badkarma", type=fx["type"], karma="lots"),
                                                            row(s, "good", type=fx["type"], karma="20")]))
    add("w import minimal", "POST", i, "assoc", **upload([row(s, "minimal", type=fx["type"])]))
    add("w import no file", "POST", i, "assoc", **multipart({"note": m}, {}))
    add("w import not a workbook", "POST", i, "assoc",
        **multipart({}, {"task_list": ("tasks.xlsx", XLSX, b"hashtag,title\n#x,y\n")}))
    add("w import empty", "POST", i, "assoc", **multipart({}, {"task_list": ("tasks.xlsx", XLSX, workbook([]))}))
    add("w import missing header", "POST", i, "assoc",
        **upload([row(s, "noevent", type=fx["type"])[:-1]], head=HEAD[:-1]))
    add("w import learner", "POST", i, "plain", **upload([row(s, "bylearner", type=fx["type"])]))
    add("w import anon", "POST", i, None, **upload([row(s, "byanon", type=fx["type"])]))
    add("w task template assoc", "GET", f"{T}base-template/", "assoc")
    add("w task csv after", "GET", f"{T}csv/?search={m}&sortBy=hashtag", "assoc", mask=NEW_CELLS)
