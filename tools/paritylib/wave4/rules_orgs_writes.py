"""INTENDED rules for wave 4b's `og:` merges, transfers and imports (write phase). The setup's rows are gone from
the copies at replay time, so Rust's row changes are recomputed from the setup (`orgs_left.ORGS`, `LINKS`) and the
request bodies; only the seed's own rows (other organisations, affiliations, districts) are read from the Rust copy.

- `W4-ORG-8` a merge or transfer of two organisations of different types, and (`W3-ORG-7`) a transfer of an
  organisation into itself, are refused with the documented text, nothing written;
- `W3-ORG-4`, `W3-ORG-5`, `W3-ORG-6`, `W3-ORG-7` (and `W3-ORG-26`) a merge or transfer that both servers answer alike
  leaves exactly the rows the port's merge defines: every membership on the destination, one per user and verified
  if either was, the destination's own `college` row, the event by scope and by organiser, the source deleted, its
  affiliation's count one lower, and one `ORG_MERGE` / `ORG_TRANSFER` row by the caller; `W3-ORG-19` a removed
  community is told to Discord;
- `W3-ORG-9`, `W3-ORG-10`, `W3-ORG-11`, `W4-ORG-1`, `W4-ORG-3` an import's `Success` and `Failed` are the port's
  two-step check of the first sheet (recomputed here: folded duplicates in the file and in the copy, canonical types,
  a College needs an affiliation, other types store none), with one created row each (a College's `college` row),
  one `ORG_IMPORT` row each and a Discord message per created community;
- `W4-ORG-4` a file that is not a workbook is 400 with its own text (Django 500), nothing written.
"""

from __future__ import annotations

from ..core import rust_fold, sql
from .b_common import mark
from .orgs_left import LINKS, ORGS
from .orgs_left_writes import import_sheets
from .rules_answers import canon, delta, django_failed, envelope_only, general, ok, says, unchanged
from .rules_orgs_merge import OTHER, SELF

TYPES = ("College", "Company", "Community", "School")
MERGED = {"merge": ("ogsrc", "ogdst", "ORG_MERGE"), "transfer folded": ("ogtsrc", "ogtdst", "ORG_TRANSFER"),
          "transfer capability": ("ogcsrc", "ogcdst", "ORG_TRANSFER")}
REFUSED = {"merge other type": ("ogco1", "ogdst"), "transfer other type": ("ogco2", "ogtdst"),
           "transfer self": ("ogtself", "ogtself")}
GONE = ("ogsrc", "ogtsrc", "ogcsrc")  # the sources Rust merged before the imports


def short(req: dict) -> str:
    return req["name"].removeprefix("og:")


def org_row(fx: dict, seed: int, key: str, members: dict[str, int]) -> list[str]:
    kind = ORGS[key]
    aff = f"{mark(seed)} og {'affused' if key == 'ogaffo' else 'affa'}" if kind == "College" else "-"
    return ["org", fx["codes"][key], f"{mark(seed)} og {key}", kind, aff, fx["district"][1],
            "1" if kind == "College" else "0", str(len(members)), str(sum(members.values()))]


def members(fx: dict, key: str) -> dict[str, int]:
    return {fx["m"][n][1]: v for n, k, v in LINKS.values() if k == key}


def merged_change(fx: dict, seed: int, src: str, dst: str, action: str, got: dict) -> dict | None:
    """The `og` rows a merge of setup organisation `src` into `dst` changes in the port; the counters' starting
    values are read from `got` (Rust's change)."""
    s, d = members(fx, src), members(fx, dst)
    after = {**s, **d, **{m: max(s[m], d[m]) for m in s.keys() & d.keys()}}
    added, removed = [org_row(fx, seed, dst, after)], [org_row(fx, seed, src, s), org_row(fx, seed, dst, d)]
    removed += [["link", m, fx["codes"][src], str(v)] for m, v in s.items()]
    for m, v in after.items():
        if d.get(m) != v:
            added.append(["link", m, fx["codes"][dst], str(v)])
            if m in d:
                removed.append(["link", m, fx["codes"][dst], str(d[m])])
    if src == "ogsrc":
        event = f"{mark(seed)} og event"
        removed.append(["event", event, fx["codes"][src], fx["codes"][src]])
        added.append(["event", event, fx["codes"][dst], fx["codes"][dst]])
    steps = [("audit", "organization", 1, action)]
    if ORGS[src] == "College":
        steps.append(("affiliation", f"{mark(seed)} og affa", -1, None))
    for kind, name, step, act in steps:
        rows = [r for r in got["removed"] if r[0] == kind and (act is None or r[1] == act) and r[-2] == name]
        before = int(rows[0][-1]) if rows else 0
        head = rows[0][:-1] if rows else [kind, act, name]
        removed += rows
        if before + step:
            added.append([*head, str(before + step)])
    return {"added": added, "removed": removed}


def same(a: dict, b: dict) -> bool:
    return all(sorted(map(canon, a[k])) == sorted(map(canon, b[k])) for k in ("added", "removed"))


def bodies_alike(diffs: list[dict]) -> bool:
    return all(d["path"].startswith(("<rows:", "<discord>")) for d in diffs)


def discord(diffs: list[dict]) -> tuple[list, list]:
    for d in diffs:
        if d["path"] == "<discord>":
            return d["dj"], d["rs"]
    return [], []


def r_merges(req, dj, rs, diffs, ctx):
    name, fx, seed = short(req), req["meta"]["fx"], req["meta"]["seed"]
    if name in REFUSED:
        src, dst = REFUSED[name]
        text = SELF if src == dst else OTHER
        types = (src == dst) or ORGS[src] != ORGS[dst]
        answer = (general(rs) == [{"source_org": [text]}] if name.startswith("merge")
                  else (rs["json"] or {}).get("response") == [text])
        fine = (types and rs["status"] == 400 and answer and ok(dj) is not None and unchanged(diffs, "og")
                and envelope_only(diffs))
        code = "W3-ORG-7" if src == dst else "W4-ORG-8"
        return f"{code}: refused, nothing written" if fine else None
    if name not in MERGED or not bodies_alike(diffs) or ok(rs) is None:
        return None
    src, dst, action = MERGED[name]
    got = delta(diffs, "og")
    want = merged_change(fx, seed, src, dst, action, got[1]) if got else None
    told = ([f"community<|=|>delete<|=|>{mark(seed)} og {src}"] if ORGS[src] == "Community" else [])
    sent = discord(diffs)
    fine = want is not None and same(got[1], want) and (not any(d["path"] == "<discord>" for d in diffs)
                                                        or (sent[1] == told and sent[0] == []))
    return "W3-ORG-4/5/6/7, W3-ORG-26: the port's merge; W3-ORG-19" if fine else None


def known(db: str, fx: dict, seed: int, earlier: list[dict]) -> dict:
    """The stored titles, codes, affiliations and districts an import of the seed checks against (folded): the
    seed's rows, the setup's organisations Rust has not merged away and the `earlier` imports' rows."""
    own = f"(code LIKE '{mark(seed)}OG%' OR title LIKE '{mark(seed)} og %')"
    orgs = sql(db, f"SELECT title, code FROM organization WHERE NOT {own}")
    titles = {rust_fold(t) for t, _ in orgs} | {rust_fold(f"{mark(seed)} og {k}") for k in ORGS if k not in GONE}
    codes = {rust_fold(c) for _, c in orgs} | {rust_fold(c) for k, c in fx["codes"].items() if k not in GONE}
    for done in earlier:
        titles |= {rust_fold(r["title"]) for r in done["Success"]}
        codes |= {rust_fold(r["code"]) for r in done["Success"]}
    affs = [t for (t,) in sql(db, f"SELECT title FROM org_affiliation WHERE title NOT LIKE '{mark(seed)} og %'")]
    affs += [f"{mark(seed)} og {k}" for k in ("affa", "affused", "afffree", "affren")]
    places = [n for (n,) in sql(db, "SELECT name FROM district")]
    group = lambda names: {f: [n for n in names if rust_fold(n) == f] for f in map(rust_fold, names)}  # noqa: E731
    return {"titles": titles, "codes": codes, "affs": group(affs), "districts": group(places)}


def one(found: dict, value: str | None, label: str) -> tuple[str | None, str | None]:
    rows = found.get(rust_fold(value), []) if value else []
    if len(rows) == 1:
        return rows[0], None
    return None, f"{'Invalid' if not rows else 'Ambiguous'} {label}: {value or ''}"


def checked(rows: list[list[str]], k: dict) -> dict:
    """`import::check` over a sheet: step 1 (title, then code) and step 2 (places and type)."""
    head, firsts, named, seen = rows[0], [], [], {"title": set(), "code": set()}
    for cells in rows[1:]:
        row = {h: (cells[i] if i < len(cells) and cells[i] != "" else None) for i, h in enumerate(head)}
        err = None
        for key, stored in (("title", k["titles"]), ("code", k["codes"])):
            value = (row.get(key) or "").strip()
            if not value:
                err = f"Missing {key}."
            elif rust_fold(value) in seen[key]:
                err = f"Duplicate {key} in excel: {row[key]}"
            elif rust_fold(value) in stored:
                err = f"Duplicate {key} in database: {row[key]}"
            if err:
                break
            seen[key].add(rust_fold(value))
        if err:
            firsts.append({**row, "error": err})
        else:
            named.append(row)
    out = {"Success": [], "Failed": firsts}
    for row in named:
        aff, err = one(k["affs"], row.get("affiliation"), "affiliation") if row.get("affiliation") else (None, None)
        district, err = (None, err) if err else one(k["districts"], row.get("district"), "district")
        kind = next((t for t in TYPES if rust_fold(t) == rust_fold(row.get("org_type") or "")), None)
        if not err and kind is None:
            err = f"Invalid org_type: {row.get('org_type') or ''}"
        if not err and kind == "College" and aff is None:
            err = "Invalid organization affiliation"
        if err:
            out["Failed"].append({**{h: v for h, v in row.items() if h not in ("affiliation", "district")},
                                  "error": err})
        else:
            out["Success"].append({"title": row["title"], "code": row["code"], "org_type": kind,
                                   "affiliation": aff if kind == "College" else None, "district": district})
    return out


def created(success: list[dict], got: dict) -> dict:
    """The `og` rows a successful import adds: the organisations, their affiliations' counts and the audit rows."""
    added = [["org", r["code"], r["title"], r["org_type"], r["affiliation"] or "-", r["district"],
              "1" if r["org_type"] == "College" else "0", "0", "0"] for r in success]
    removed: list = []
    steps = {("audit", "ORG_IMPORT", "organization"): len(success)}
    for r in success:
        if r["affiliation"]:
            key = ("affiliation", r["affiliation"])
            steps[key] = steps.get(key, 0) + 1
    for head, step in steps.items():
        rows = [r for r in got["removed"] if tuple(r[:-1]) == head]
        before = int(rows[0][-1]) if rows else 0
        removed += rows
        if step:
            added.append([*head, str(before + step)])
    return {"added": added, "removed": removed}


def r_imports(req, dj, rs, diffs, ctx):
    name, fx, seed, db = short(req), req["meta"]["fx"], req["meta"]["seed"], ctx["args"].rs_db
    if name == "import not a workbook":
        fine = (django_failed(dj) and says(rs, 400, "The file is not a readable .xlsx workbook.")
                and unchanged(diffs, "og") and envelope_only(diffs))
        return "W4-ORG-4: not a workbook, nothing written" if fine else None
    if name not in ("import", "import folded code", "import active sheet") or ok(rs) is None or ok(dj) is None:
        return None
    sheets = import_sheets(fx, seed)
    done: list[dict] = []
    for other in ("import", "import folded code", "import active sheet"):
        want = checked(sheets[other][0], known(db, fx, seed, done))
        if other == name:
            break
        done.append(want)
    got = delta(diffs, "og")
    rows = got[1] if got else None
    communities = sorted(f"community<|=|>create<|=|>{r['title']}" for r in want["Success"]
                         if r["org_type"] == "Community")
    sent = discord(diffs)
    fine = (ok(rs) == want and general(rs) == [] and rows is not None and same(rows, created(want["Success"], rows))
            and (not any(d["path"] == "<discord>" for d in diffs) or (sent == ([], communities))))
    return "W3-ORG-9/10/11, W4-ORG-1/3: the port's check of the first sheet; W3-ORG-19" if fine else None


RULES = (("W3-ORG-7/W4-ORG-8", r_merges), ("W3-ORG-10/11, W4-ORG-1/3/4", r_imports))
