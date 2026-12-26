"""The parity harness itself: the local database, the fake authserver and webhook, HTTP calls,
normalisation, the diff and the classification. The waves (`wave0`, `wave1`) add the requests and
the rules that explain intended differences.
"""

from __future__ import annotations

import base64
import collections
import csv
import gzip
import io
import hashlib
import itertools
import json
import re
import subprocess
import sys
import time
import unicodedata
import urllib.error
import urllib.parse
import urllib.request
import xml.etree.ElementTree as ET
import zipfile
from pathlib import Path

TOOLS = Path(__file__).resolve().parents[1]
ROOT = TOOLS.parents[1]
DEVCLONE = ROOT / "_worktrees" / ".tools" / "devclone.sh"
sys.path.insert(0, str(TOOLS))
from mint_token import mint  # noqa: E402,F401  (re-exported for the waves)

EPSILON = 1e-9


from .upstream import PROTECTION_KEY, UPSTREAM_PORT, Upstream  # noqa: E402,F401  (re-exported)


TIE_KEYS = ("completed_sessions", "total_karma", "karma")


# Every request carries a browser Origin, as the dashboard's do; these response headers must match too
# (CORS and the security headers). List-valued ones compare as sets.
ORIGIN = "https://app.mulearn.org"


CONTRACT_HEADERS = ("access-control-allow-origin", "access-control-allow-methods", "access-control-allow-headers",
                    "access-control-max-age", "x-frame-options", "x-content-type-options", "referrer-policy",
                    "cross-origin-opener-policy")


LIST_HEADERS = ("access-control-allow-methods", "access-control-allow-headers")


def django_hash(raw: str, salt: str, iterations: int = 600_000) -> str:
    """Django's PBKDF2-SHA256 password hash, for known passwords on local copies."""
    dk = hashlib.pbkdf2_hmac("sha256", raw.encode(), salt.encode(), iterations)
    return f"pbkdf2_sha256${iterations}${salt}${base64.b64encode(dk).decode()}"


def sql(db: str, query: str, *args: str) -> list[list[str]]:
    """Read-only query on a local parity copy; %s placeholders are quoted here."""
    if not db.startswith(("mu_parity", "mu_test")):
        raise SystemExit(f"refusing to query {db}: parity reads only mu_parity*/mu_test* copies")
    for a in args:
        query = query.replace("%s", "'" + a.replace("\\", "\\\\").replace("'", "''") + "'", 1)
    out = subprocess.run(
        ["bash", str(DEVCLONE), "sql", db, "--default-character-set=utf8mb4", "-N", "-e", query],
        check=True, capture_output=True, text=True,
    ).stdout
    return [line.split("\t") for line in out.splitlines() if line]


def broadcast_deletes(where: str) -> tuple[str, str]:
    """The two statements that remove the broadcasts matching `where` (a condition on
    broadcast_notification): their reads first, because broadcast_notification_read's foreign key is
    NO ACTION, so a broadcast someone has read cannot go before its reads. Placeholders in `where` appear
    once in each statement."""
    picked = f"SELECT id FROM broadcast_notification WHERE {where}"
    return (f"DELETE FROM broadcast_notification_read WHERE broadcast_id IN ({picked})",
            f"DELETE FROM broadcast_notification WHERE {where}")


def contract_headers(raw, kept=()) -> dict:
    """The contract headers of an answer, and the ones a request keeps (`keep_headers`, e.g. a file's type)."""
    out = {}
    for name in CONTRACT_HEADERS + tuple(kept):
        value = raw.get(name)
        if value is not None and name in LIST_HEADERS:
            value = ", ".join(sorted(v.strip().lower() for v in value.split(",")))
        out[name] = value
    return out


def call(base: str, req: dict) -> dict:
    headers = {} if req.get("no_origin") else {"Origin": ORIGIN}
    if req.get("preflight"):
        headers["Access-Control-Request-Method"], headers["Access-Control-Request-Headers"] = req["preflight"]
    if req.get("token"):
        headers["Authorization"] = f"Bearer {req['token']}"
    if req.get("client"):
        # As nginx would append it: both servers' per-client limits key on it.
        headers["X-Forwarded-For"] = req["client"]
    # Any other header the request names (e.g. a service key, If-Modified-Since).
    headers.update(req.get("headers") or {})
    data = None
    if "body" in req:
        if req.get("form"):
            data = urllib.parse.urlencode(req["body"], doseq=True).encode()
            headers["Content-Type"] = "application/x-www-form-urlencoded"
        elif isinstance(req["body"], bytes):
            data = req["body"]
            headers["Content-Type"] = req.get("ctype", "application/json")
        else:
            data = json.dumps(req["body"]).encode()
            headers["Content-Type"] = "application/json"
    # A path may carry seed text such as a name with accents: percent-encode what is not ASCII, as a
    # browser would, and leave the reserved characters the case wrote.
    path = urllib.parse.quote(req["path"], safe="/?&=%:@+,;~*'()!$[]#")
    r = urllib.request.Request(base + path, data=data, method=req["method"], headers=headers)
    try:
        with urllib.request.urlopen(r, timeout=180) as res:
            status, raw, got = res.status, res.read(), contract_headers(res.headers, req.get("keep_headers", ()))
    except urllib.error.HTTPError as e:
        status, raw, got = e.code, e.read(), contract_headers(e.headers, req.get("keep_headers", ()))
    try:
        body = json.loads(raw)
    except ValueError:
        body = csv_body(raw)
    return {"status": status, "json": body, "headers": got}


def csv_body(raw: bytes) -> dict:
    """A gzip CSV download (Django's `generate_csv`, Rust's `csv_export::download`) as its rows, and an xlsx
    workbook as its sheets' rows ([`xlsx_sheets`]), so two exports compare cell by cell; anything else (an
    empty body included) keeps its first 200 bytes."""
    if raw[:2] == b"\x1f\x8b":
        try:
            raw = gzip.decompress(raw)
        except OSError:
            return {"<non-json>": "<bad gzip>"}
        return {"<csv>": list(csv.reader(io.StringIO(raw.decode("utf-8-sig", errors="replace"))))}
    if raw[:4] == b"PK\x03\x04":
        try:
            return {"<xlsx>": xlsx_sheets(raw)}
        except (zipfile.BadZipFile, KeyError, ET.ParseError):
            pass
    return {"<non-json>": raw[:200].decode(errors="replace")}


_XL = "{http://schemas.openxmlformats.org/spreadsheetml/2006/main}"
_REL = "{http://schemas.openxmlformats.org/officeDocument/2006/relationships}id"


def xlsx_sheets(raw: bytes) -> dict[str, list[list[str]]]:
    """Every sheet of an xlsx workbook by name, in workbook order: its rows as lists of cell texts (shared and
    inline strings resolved, numbers as written, gaps between cells filled with "", empty cells at a row's end
    and empty rows at a sheet's end dropped: a reader sees no difference). Styles and formats are not compared."""
    z = zipfile.ZipFile(io.BytesIO(raw))
    shared = []
    if "xl/sharedStrings.xml" in z.namelist():
        for si in ET.fromstring(z.read("xl/sharedStrings.xml")).iter(f"{_XL}si"):
            shared.append("".join(t.text or "" for t in si.iter(f"{_XL}t")))
    rels = {r.get("Id"): r.get("Target") for r in ET.fromstring(z.read("xl/_rels/workbook.xml.rels"))}
    out = {}
    for sheet in ET.fromstring(z.read("xl/workbook.xml")).iter(f"{_XL}sheet"):
        target = rels[sheet.get(_REL)].lstrip("/")
        path = target if target.startswith("xl/") else f"xl/{target}"
        rows = []
        for row in ET.fromstring(z.read(path)).iter(f"{_XL}row"):
            cells: list[str] = []
            for c in row.iter(f"{_XL}c"):
                col = 0
                for ch in re.match(r"[A-Z]+", c.get("r", "A")).group():
                    col = col * 26 + ord(ch) - 64
                cells += [""] * (col - 1 - len(cells))
                v = c.find(f"{_XL}v")
                if c.get("t") == "s" and v is not None:
                    cells.append(shared[int(v.text)])
                elif c.get("t") == "inlineStr":
                    cells.append("".join(t.text or "" for t in c.iter(f"{_XL}t")))
                else:
                    cells.append((v.text or "") if v is not None else "")
            while cells and cells[-1] == "":
                cells.pop()
            rows.append(cells)
        while rows and not rows[-1]:
            rows.pop()
        out[sheet.get("name")] = rows
    return out


def norm(v, key: str | None = None):
    if isinstance(v, dict):
        return {k: norm(x, k) for k, x in v.items()}
    if isinstance(v, list):
        items = [norm(x) for x in v]
        if key == "roles" and all(isinstance(i, str) for i in items):
            return sorted(items)
        return items
    return v


def tie_of(row) -> tuple | None:
    if not isinstance(row, dict):
        return None
    t = tuple(row[k] for k in TIE_KEYS if k in row)
    return t or None


def canon(v) -> str:
    return json.dumps(v, sort_keys=True, ensure_ascii=False)


def diff(a, b, path: str = "") -> list[dict]:
    """Differences between two normalised values; rows tied on TIE_KEYS compare as sets."""
    if isinstance(a, float) or isinstance(b, float):
        if isinstance(a, (int, float)) and isinstance(b, (int, float)) and not isinstance(a, bool) \
                and not isinstance(b, bool) and abs(a - b) <= EPSILON:
            return []
    if isinstance(a, dict) and isinstance(b, dict):
        out = []
        for k in list(a) + [k for k in b if k not in a]:
            if k not in a:
                out.append({"path": f"{path}.{k}", "dj": "<missing>", "rs": b[k]})
            elif k not in b:
                out.append({"path": f"{path}.{k}", "dj": a[k], "rs": "<missing>"})
            else:
                out += diff(a[k], b[k], f"{path}.{k}")
        return out
    if isinstance(a, list) and isinstance(b, list):
        ties_a, ties_b = [tie_of(r) for r in a], [tie_of(r) for r in b]
        if a and b and all(ties_a) and all(ties_b):
            return diff_ranked(a, b, ties_a, ties_b, path)
        if len(a) != len(b):
            return [{"path": f"{path}[len]", "dj": len(a), "rs": len(b)}]
        out = []
        for i, (x, y) in enumerate(zip(a, b)):
            out += diff(x, y, f"{path}[{i}]")
        return out
    if a != b:
        return [{"path": path, "dj": a, "rs": b}]
    return []


def diff_ranked(a: list, b: list, ties_a: list, ties_b: list, path: str) -> list[dict]:
    """Ranked rows: same tie sequence; inside a tie group rows (and ranks) compare as multisets.
    A tie group cut by the page edge may hold different members: tagged tie-boundary."""
    if ties_a != ties_b:
        return [{"path": f"{path}[ties]", "dj": ties_a, "rs": ties_b}]
    out = []
    groups = [list(g) for _, g in itertools.groupby(range(len(a)), key=lambda i: ties_a[i])]
    for n, idx in enumerate(groups):
        strip = lambda r: canon({k: v for k, v in r.items() if k != "rank"})  # noqa: E731
        ra = collections.Counter(strip(a[i]) for i in idx)
        rb = collections.Counter(strip(b[i]) for i in idx)
        ranks_a = sorted(a[i].get("rank") for i in idx if a[i].get("rank") is not None)
        ranks_b = sorted(b[i].get("rank") for i in idx if b[i].get("rank") is not None)
        if len(idx) == 1:
            out += diff(a[idx[0]], b[idx[0]], f"{path}[{idx[0]}]")
            continue
        if ra != rb or ranks_a != ranks_b:
            edge = n in (0, len(groups) - 1)
            out.append({"path": f"{path}[{idx[0]}..{idx[-1]}]", "tag": "tie-boundary" if edge else "tie-group",
                        "dj": sorted((ra - rb).elements()), "rs": sorted((rb - ra).elements()),
                        "ranks": [ranks_a, ranks_b]})
    return out


def general(res: dict) -> list:
    j = res["json"]
    return (j.get("message") or {}).get("general", []) if isinstance(j, dict) else []


def header_diffs(dj: dict, rs: dict) -> list[dict]:
    return [{"path": f"<header:{k}>", "dj": v, "rs": rs["headers"][k]} for k, v in dj["headers"].items()
            if rs["headers"][k] != v]


def classify(req: dict, dj: dict, rs: dict, diffs: list[dict], ctx: dict, rules) -> tuple[str, list[str]]:
    """INTENDED only if one rule explains the whole request; returns the rule codes. No rule explains a
    header difference: browsers would see it."""
    if not diffs:
        return "MATCH", []
    if any(d["path"].startswith("<header:") for d in diffs):
        return "REGRESSION", ["response headers differ"]
    for code, rule in rules:
        why = rule(req, dj, rs, diffs, ctx)
        if why:
            return "INTENDED", [f"{code}: {why}"]
    return "REGRESSION", []


def rust_fold(text: str) -> str:
    """platform::search::fold: NFKD, combining marks dropped, ß -> ss, lowercase."""
    out = []
    for c in unicodedata.normalize("NFKD", text):
        if unicodedata.combining(c):
            continue
        out.append("ss" if c in "ßẞ" else c.lower())
    return "".join(out)


def rows_of(res: dict) -> list:
    r = res["json"].get("response") if isinstance(res["json"], dict) else None
    return r.get("data", []) if isinstance(r, dict) else (r or [])


def only_paths(diffs: list[dict], *prefixes: str) -> bool:
    return all(d["path"].startswith(prefixes) for d in diffs)


def placeholders(n: int) -> str:
    return ", ".join(["%s"] * n)


# ---------------------------------------------------------------- run

def compare(dj: dict, rs: dict, mask=()) -> list[dict]:
    """Status, normalised body and contract headers. A path matching a `mask` pattern holds a value
    each server makes for itself (a new row's id, the time of a write): it is ignored when both
    servers sent one."""
    diffs = [{"path": ".status", "dj": dj["status"], "rs": rs["status"]}] if dj["status"] != rs["status"] else []
    diffs += diff(norm(dj["json"]), norm(rs["json"]), "")
    masks = [re.compile(m) for m in mask]
    diffs = [d for d in diffs if not (any(m.fullmatch(d["path"]) for m in masks)
                                      and isinstance(d["dj"], str) and isinstance(d["rs"], str))]
    return diffs + header_diffs(dj, rs)


def change(before: list, after: list) -> dict:
    """The rows a request added and removed, as multisets."""
    a = collections.Counter(tuple(r) for r in before)
    b = collections.Counter(tuple(r) for r in after)
    return {"added": sorted(map(list, (b - a).elements())), "removed": sorted(map(list, (a - b).elements()))}


def send(base: str, req: dict) -> dict:
    """`call`, after the request's `before` hook (e.g. dropping a cache key both servers share). A request's
    `view(answer)` gives what of each answer compares (e.g. an upload grant's verified claims, not its random ids)."""
    if req.get("before"):
        req["before"]()
    res = call(base, req)
    return req["view"](res) if req.get("view") else res


def run(args, wave, phase: str, reqs: list[dict], ctx: dict, upstream: Upstream | None = None) -> list[dict]:
    """Sends each request to both servers and classes it. A write also compares the rows it names
    (`check`, read by `wave.rows_for` in each copy) and the Discord messages each server sent. A wave
    with `ROWS = "delta"` compares what each request changed in those rows, so an intended difference
    left by an earlier write is not counted again. A request's `after(args)` runs once it is classed
    (e.g. removing rows it left in one copy only)."""
    results = []
    delta = getattr(wave, "ROWS", "state") == "delta"
    if upstream:
        upstream.take_hooks()
    for req in reqs:
        checks = req.get("check", ())
        before = {c: (wave.rows_for(args.dj_db, c, req), wave.rows_for(args.rs_db, c, req)) for c in checks} \
            if delta else {}
        dj = send(args.django, req)
        started = time.perf_counter()
        rs = send(args.rust, req)
        rs_ms = round((time.perf_counter() - started) * 1000, 2)
        diffs = compare(dj, rs, req.get("mask", ()))
        for check in checks:
            a, b = wave.rows_for(args.dj_db, check, req), wave.rows_for(args.rs_db, check, req)
            if delta:
                a, b = change(before[check][0], a), change(before[check][1], b)
            if a != b:
                diffs.append({"path": f"<rows:{check}>", "dj": a, "rs": b})
        if upstream:
            time.sleep(0.3)
            hooks = upstream.take_hooks()
            hj, hr = wave.hook_view(args.dj_db, hooks["dj"], req), wave.hook_view(args.rs_db, hooks["rs"], req)
            if hj != hr:
                diffs.append({"path": "<discord>", "dj": hj, "rs": hr})
        verdict, why = classify(req, dj, rs, diffs, ctx, wave.RULES)
        if req.get("after"):
            req["after"](args)
        result = {"wave": wave.NAME, "phase": phase, "name": req["name"], "method": req["method"],
                  "path": req["path"], "verdict": verdict, "why": why, "diffs": diffs[:20],
                  "status": [dj["status"], rs["status"]], "rs_ms": rs_ms}
        if verdict == "REGRESSION" and args.bodies:
            result["bodies"] = {"dj": dj["json"], "rs": rs["json"]}
        results.append(result)
    return results
