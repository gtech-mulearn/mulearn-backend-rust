"""INTENDED rules for wave 5a's `el:` (the error log, `b_error_log`). Each rule explains the WHOLE request and checks
the data behind it: the file content the request's `before` hook wrote (`b_logs`), the file after the request, or
the audit row. The code is the bug number.

- `W5-ERR-1` secret values are masked: `w list secrets` is `b_logs.grouped` of its entries on Django and the same
  with every value under a secret key masked on Rust; `w view secrets`, `w view root` and `w download root` are the
  file on Django and the file with each secret value masked on Rust (a download compares its first 200 bytes).
- `W5-ERR-2` an entry ends at the next record line, a record marker counts only at a line's start, and a patch id
  is 64 hex characters: `w list forged` is the fixture's one entry on Rust (Django splits it at the marker); the
  lists after a patch are the fixture's entries without the patched ids on Rust, and on Django the same except
  that the newest entry's traceback runs on over the patch lines after it; `r list live` (the entries Django wrote
  for the run's own failures) is Django's list with each traceback cut at the record line that follows it;
  `w patch bad id` is Rust's 400 and Django's 200, and the file holds Django's patch line alone.
- `W5-ERR-3` clearing is for Admins only and writes an audit row: the Admin's clear empties the file on both and
  adds one `ERROR_LOG_CLEAR` row on Rust with the size the file had; Fellow's and Tech Team's are Rust's 403 and
  Django's clear, and the file is left as Rust's `before` wrote it.
- `W5-ERR-4` only `error`, `request` and `root` are served: `sql` is "sql Not Found" on Rust and Django's file (or
  its clear, after which the file is left as Rust's `before` wrote it).
- `W5-ERR-6` an AUTH that is not JSON is listed as text: Django fails; Rust lists the fixture's entry.
- `W5-ERR-7` the graph: Rust's heatmap counts the logged paths and Django's the routes they resolve to (the same
  counts); Rust's `last_incident` is the newest entry and Django's the file's first line; each `time_since_then`
  is its server's clock minus that time (within 10 s). An empty log is Django's failure and Rust's nulls.
- `W5-ERR-8` `PATCH patch/<id>` without the slash: Rust's 200, Django's redirect or failure, and the file holds one
  patch line for that id (Rust's).
"""

from __future__ import annotations

import collections
import datetime as dt
import re

from ..wave4.rules_answers import django_failed, ok, says
from . import b_logs as logs
from .b_rules_common import NO_ROLE, changes, only_audits

RECORD = re.compile(r"\n\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2},\d{3} (DEBUG|INFO|WARNING|ERROR|CRITICAL) ")


def short(req: dict) -> str:
    return req["name"].removeprefix("el:")


def spec(req: dict, kind: str) -> list[dict]:
    return req["meta"]["fx"]["logs"][kind]


def masked_rows(rows: list[dict]) -> list[dict]:
    return [{k: [logs.masked(x) for x in v] if k in ("auth", "body") else v for k, v in r.items()} for r in rows]


def r_secrets(req, dj, rs, diffs, ctx):
    name = short(req)
    if name == "w list secrets":
        want = logs.grouped(spec(req, "secrets"))
        fine = ok(dj) == want and ok(rs) == masked_rows(want) != want
        return "secret values are masked in the list" if fine else None
    if name in ("w view secrets", "w view root", "w download root"):
        text = logs.text(spec(req, "secrets")) if name == "w view secrets" else logs.ROOT_LOG
        secrets = ("rt-parity-secret", "pw-parity-secret", "991100", "k-parity") if name == "w view secrets" \
            else logs.ROOT_SECRETS
        hidden = text
        for s in secrets:
            hidden = hidden.replace(f'"{s}"', f'"{logs.MASK}"')
        if name.startswith("w download"):
            got, base = (rs["json"] or {}).get("<non-json>"), (dj["json"] or {}).get("<non-json>")
            fine = got == hidden[:200] and base == text[:200] and got != base
        else:
            fine = ok(dj) == text and ok(rs) == hidden != text
        return "secret values are masked in the file" if fine else None
    return None


def file_lines(name: str, ending: str) -> int:
    return sum(1 for line in logs.read(name).splitlines() if line.endswith(ending))


def unpatched(req: dict, hidden: tuple[str, ...]) -> list[dict]:
    return logs.grouped([e for e in spec(req, "base") if e["id"] not in hidden])


def runs_on(theirs: list, want: list) -> bool:
    """Django's list is `want` except that tracebacks may run on over record lines after them."""
    if len(theirs) != len(want):
        return False
    for t, w in zip(theirs, want):
        if {k: v for k, v in t.items() if k != "traceback"} != {k: v for k, v in w.items() if k != "traceback"}:
            return False
        if len(t["traceback"]) != len(w["traceback"]):
            return False
        for a, b in zip(t["traceback"], w["traceback"]):
            extra = a[len(b):] if a.startswith(b) else None
            if extra is None or any(line and not RECORD.match("\n" + line) for line in extra.split("\n")):
                return False
    return True


def cut(rows: list[dict]) -> list[dict]:
    """Django's list with each traceback cut at the record line after it (distinct values kept in order)."""
    out = []
    for r in rows:
        tb = []
        for t in r["traceback"]:
            m = RECORD.search(t)
            v = t[:m.start() + 1] if m else t
            if v not in tb:
                tb.append(v)
        out.append({**r, "traceback": tb})
    return out


def r_records(req, dj, rs, diffs, ctx):
    name = short(req)
    if name == "w list forged":
        want = logs.grouped(spec(req, "forged"))
        fine = ok(rs) == want and dj["json"] != rs["json"]
        return "a record marker counts only at a line's start" if fine else None
    if name in ("w list after patch", "w list after patches"):
        hidden = (logs.IDS["user"],) + ((logs.IDS["ig"],) if name.endswith("patches") else ())
        want = unpatched(req, hidden)
        fine = ok(rs) == want and ok(dj) is not None and runs_on(ok(dj), want)
        return "an entry ends at the next record line (the patch lines)" if fine else None
    if name == "r list live":
        mine, theirs = ok(rs), ok(dj)
        fine = bool(mine) and theirs is not None and masked_rows(cut(theirs)) == mine
        return "an entry ends at the next record line (Django's own records)" if fine else None
    if name == "w patch bad id":
        fine = (says(rs, 400, "Invalid error id") and ok(dj) == "Updated patch list"
                and file_lines("error", "PATCHED : not-hex") == 1)
        return "a patch id is 64 hex characters; Django's line alone is in the file" if fine else None
    return None


def audit_of(diffs: list[dict], file: str, size: int) -> bool:
    rows = only_audits(diffs, "el")
    return rows is not None and len(rows) == 1 and rows[0]["action"] == "ERROR_LOG_CLEAR" \
        and rows[0]["entity_id"] == f"{file}.log" and rows[0]["old"] == {"size": size} and rows[0]["new"] == {"size": 0}


def r_clear(req, dj, rs, diffs, ctx):
    name = short(req)
    m = re.fullmatch(r"w clear (error|root)( fellow| tech)?", name)
    if not m:
        return None
    file, who = m.group(1), m.group(2)
    content = logs.text(spec(req, "base")) if file == "error" else logs.ROOT_LOG
    done = f"{file} log cleared successfully"
    if who:
        dj_rows, rs_rows = changes(diffs, "el")
        fine = (says(dj, 200, done) and says(rs, 403, NO_ROLE) and logs.read(file) == content
                and not rs_rows["added"] and not dj_rows["added"])
        return f"clearing is for Admins only ({who.strip()} may not)" if fine else None
    fine = says(dj, 200, done) and says(rs, 200, done) and logs.read(file) == "" \
        and audit_of(diffs, file, len(content.encode()))
    return "the clear writes an audit row" if fine else None


def r_unserved(req, dj, rs, diffs, ctx):
    name = short(req)
    if name not in ("w view sql", "w download sql", "w clear sql"):
        return None
    if not says(rs, 400, "sql Not Found"):
        return None
    if name == "w view sql":
        fine = ok(dj) == logs.SQL_LOG
    elif name == "w download sql":
        fine = (dj["json"] or {}).get("<non-json>") == logs.SQL_LOG[:200]
    else:
        dj_rows, rs_rows = changes(diffs, "el")
        fine = says(dj, 200, "sql log cleared successfully") and logs.read("sql") == logs.SQL_LOG \
            and not rs_rows["added"] and not dj_rows["added"]
    return "only error, request and root are served" if fine else None


def r_not_json(req, dj, rs, diffs, ctx):
    if short(req) != "w list not_json":
        return None
    fine = django_failed(dj) and ok(rs) == logs.grouped(spec(req, "not_json"), text_auth=True)
    return "an AUTH that is not JSON is listed as text" if fine else None


def utc_now() -> dt.datetime:
    return dt.datetime.now(dt.timezone.utc).replace(tzinfo=None)


def since_ok(value, ts: str) -> bool:
    when = dt.datetime.fromisoformat(logs.iso(ts))
    return isinstance(value, (int, float)) and abs((utc_now() - when).total_seconds() - value) < 10


def r_graph(req, dj, rs, diffs, ctx):
    name = short(req)
    if name == "w graph empty":
        fine = django_failed(dj) and ok(rs) == {"heatmap": {}, "incident_info": {"last_incident": None,
                                                                                 "time_since_then": None},
                                                "affected_users": 0.0}
        return "an empty log has no incident" if fine else None
    if name != "w graph":
        return None
    mine, theirs, base = ok(rs), ok(dj), spec(req, "base")
    if not mine or not theirs or not all(d["path"].startswith((".response.heatmap", ".response.incident_info"))
                                         for d in diffs):
        return None
    paths = collections.Counter(e["path"] for e in base)
    newest, first = base[-1]["ts"], base[0]["ts"]
    fine = (mine["heatmap"] == dict(paths) and sorted(theirs["heatmap"].values()) == sorted(paths.values())
            and all(not k.startswith("/") for k in theirs["heatmap"])
            and mine["incident_info"]["last_incident"] == logs.iso(newest) + "Z"
            and theirs["incident_info"]["last_incident"] == logs.iso(first) + "Z"
            and since_ok(mine["incident_info"]["time_since_then"], newest)
            and since_ok(theirs["incident_info"]["time_since_then"], first))
    return "heatmap by logged path, last incident the newest entry, each server's clock" if fine else None


def r_no_slash(req, dj, rs, diffs, ctx):
    if short(req) != "w patch no slash":
        return None
    fine = (ok(rs) == "Updated patch list" and dj["status"] != 200
            and file_lines("error", f"PATCHED : {logs.IDS['slash']}") == 1)
    return "the patch route answers without its slash" if fine else None


RULES = (("W5-ERR-1", r_secrets), ("W5-ERR-2", r_records), ("W5-ERR-3", r_clear), ("W5-ERR-4", r_unserved),
         ("W5-ERR-6", r_not_json), ("W5-ERR-7", r_graph), ("W5-ERR-8", r_no_slash))
