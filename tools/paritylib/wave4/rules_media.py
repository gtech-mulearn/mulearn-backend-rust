"""Wave 4c media content (`md:`) rules. Each explains a whole request; codes are the bug numbers of
`docs/modules/media_content/README.md` (W4-MED-*) and `docs/modules/notify/README.md` (W4-NTF-1).

- W4-MED-10 `audit`: a write both servers take alike: the same change but Rust's added audit rows, one per record
  the write made or changed (its title), `MEDIA_CONTENT_<CREATE|UPDATE|DELETE|IMPORT>` by the caller; no body
  difference.
- W4-NTF-1 `active_audience`: an Office Hours announcement: Django's notices number every learner of the record's
  groups, Rust's those not suspended; neither notifies the caller (the dispatcher drops the actor on both sides,
  which matters on the dev clone, where an IG lead is often also a learner of the group); both counted from the
  copy's links and accounts; the rest as `audit`.
- W4-MED-2 `lead_other_group` (confidential notes): `w oh create by iglead other group`; Rust's answer and rows
  follow the README's announcement rule (no notice, its message adding `NOT_ANNOUNCED`); Django's notice is
  counted against the groups' learners in the copy, the caller aside; the rest as `audit`.
- W4-MED-4 `repeated_group`: a group id sent twice: Django's 500 after making the record without its group list
  or links; Rust's 200 with the group once (its message adding `NOT_ANNOUNCED`), the same record but its list of
  one, one link and the audit row.
- W4-MED-1 `poster_key` (confidential notes): `w oh create poster ftp`, `w oh edit other poster key`; Rust's 400
  "File key must be an uploaded file." and no change; Django's 200 and its record read back.
- W4-MED-5 `poster_url`: an edit to a poster URL: Django cleared the stored poster (answering null), Rust kept it
  (answering its URL); Rust's change is the audit row only.
- W4-MED-8 `import_accents`: the CSV import: Rust took the Office Hours row whose group name differs from the
  copy's only in accents (linked to that group, its notices to the group's learners not suspended), Django
  reported it failed; the poster cell as in `poster_url` (W4-MED-5: Rust leaves it to the worker); the rest
  alike, with Rust's audit rows and its `announcements_skipped` (`unannounced`).
- W4-MED-5 `import_poster`: the CSV import where both servers took the same rows (no group name that differs
  only in accents, as on the dev clone, which holds the real "Creative Design" group): the same answer and rows,
  but the poster cell (Django stored the URL, Rust leaves it to the worker) and Rust's audit rows.
- W4-MED-7 `import_text_field`: a `file` field that is not a file: Django's 500, Rust's 400 "File is required.",
  no row changed.
- W4-MED-9 `export_order`: an export: the same header and rows (each side's id and `created_at` of a record only it
  has, every `updated_at` and uploaded poster file names blanked, as each server makes its own), Rust's ordered by
  date (newest first), then `created_at` (newest first), then id.
"""

from __future__ import annotations

import datetime as dt
import re

from ..core import rust_fold, sql
from .c_common import mark
from .media_shows import LEAD
from .rules_answers import body, delta, django_failed, general, rows_of, says, without

NOT_ANNOUNCED = " It was not announced to all users: that needs the Push Notifications permission."
OH_MADE = "Office Hours session created successfully."
ACTION = {"POST": "CREATE", "PATCH": "UPDATE", "DELETE": "DELETE"}
GROUPS, POSTER = 11, 9  # fields of a `rec` row's detail: the group list's length, the poster
UPLOAD = re.compile(r"media_content/posters/[0-9a-fA-F-]{8,}\.(png|jpg|jpeg|webp|gif)")


def short(req: dict) -> str:
    return req["name"].removeprefix("md:")


def rows_only(diffs: list[dict]) -> bool:
    return all(d["path"].startswith("<rows:") for d in diffs)


def change(diffs: list[dict]):
    got = delta(diffs, "md")
    none = {"added": [], "removed": []}
    return got if got else (none, none)


def audited(req: dict, crs: dict, titles: list[str]) -> bool:
    """Rust's audit rows: one added per title, of the request's action, by the caller."""
    act = "IMPORT" if "bulk/import/" in req["path"] else ACTION.get(req["method"])
    added, removed = rows_of(crs, "sal")
    return (not removed and sorted(r[1] for r in added) == sorted(titles)
            and all(r[2] == f"MEDIA_CONTENT_{act}|{req['meta']['user']}|media_content" for r in added))


def made(c: dict) -> list[str]:
    """The titles of the records a change made or changed."""
    return [r[1] for r in c["added"] if r[0] == "rec"]


def same_but_audit(req: dict, cdj: dict, crs: dict) -> bool:
    titles = made(cdj)
    return bool(titles) and rows_of(cdj, "sal") == ([], []) and without(crs, "sal") == cdj and audited(req, crs, titles)


def audit(req, dj, rs, diffs, ctx):
    got = delta(diffs, "md")
    if not got or not rows_only(diffs) or not same_but_audit(req, *got):
        return None
    return f"the same change; Rust adds {len(made(got[0]))} audit row(s)"


def learners(ctx: dict, codes: list[str], actor: str, active: bool = False) -> int:
    """Learners with an active link to the groups `codes` but `actor` (neither server notifies the actor); with
    `active`, only accounts not suspended (Rust's audience, W4-NTF-1)."""
    keep = "AND COALESCE(u.suspended_at, u.suspended_by) IS NULL" if active else ""
    names = ", ".join(["%s"] * len(codes))
    return int(sql(ctx["args"].rs_db, f"""SELECT COUNT(DISTINCT u.id) FROM user_ig_link l
                   JOIN interest_group g ON g.id = l.ig_id JOIN `user` u ON u.id = l.user_id
                   WHERE g.code IN ({names}) AND l.assignment_type = 'LEARNER' AND l.is_active = 1
                     AND u.id <> %s {keep}""", *codes, actor)[0][0])


def groups(c: dict, title: str) -> list[str]:
    return sorted(r[2] for r in c["added"] if r[0] == "link" and r[1] == title)


def notes(c: dict, title: str | None = None) -> list[list[str]]:
    return [r for r in c["added"] if r[0] == "note" and title in (None, r[1])]


def unannounced(c: dict, title: str) -> bool:
    """A record `c` made that the announce rule left out: an Office Hours with groups but no notices, or a show
    without its broadcast."""
    kind = next(r[2].split("|")[0] for r in c["added"] if r[0] == "rec" and r[1] == title)
    if kind == "office_hours":
        return bool(groups(c, title)) and not notes(c, title)
    return not any(r[0] == "broadcast" and r[1] == title for r in c["added"])


def active_audience(req, dj, rs, diffs, ctx):
    got = delta(diffs, "md")
    if not got or not rows_only(diffs):
        return None
    cdj, crs = got
    a, b = notes(cdj), notes(crs)
    if len(a) != 1 or len(b) != 1 or a[0][1] != b[0][1]:
        return None
    (kind, n_dj, text), (kind_rs, n_rs, text_rs) = a[0][2].split("|"), b[0][2].split("|")
    codes = groups(cdj, a[0][1])
    me = req["meta"]["user"]
    every, active = learners(ctx, codes, me), learners(ctx, codes, me, active=True)
    if (kind, text) != (kind_rs, text_rs) or (int(n_dj), int(n_rs)) != (every, active) or every == active:
        return None
    swapped = {"added": sorted(a[0] if r == b[0] else r for r in crs["added"]), "removed": crs["removed"]}
    if not same_but_audit(req, cdj, swapped):
        return None
    return f"{', '.join(codes)} learners: Django notifies {every}, Rust the {active} not suspended; the rest alike"


def lead_other_group(req, dj, rs, diffs, ctx):
    fx = req["meta"]["fx"]
    if "iglead" not in fx or req["meta"]["user"] != fx["iglead"][0] or req["method"] != "POST":
        return None
    if general(dj) != [OH_MADE] or general(rs) != [OH_MADE + NOT_ANNOUNCED]:
        return None
    if not all(d["path"] in (".message.general[0]", "<rows:md>") for d in diffs):
        return None
    cdj, crs = change(diffs)
    a, title = notes(cdj), (made(cdj) or [""])[0]
    codes = groups(cdj, title)
    if len(a) != 1 or notes(crs) or set(codes) <= {LEAD} or int(a[0][2].split("|")[1]) != learners(ctx, codes, fx["iglead"][0]):
        return None
    if not same_but_audit(req, without(cdj, "note"), crs):
        return None
    return f"tagged {', '.join(codes)} by the {LEAD} lead (confidential notes): Rust's answer per the README"


def repeated_group(req, dj, rs, diffs, ctx):
    if short(req) != "w oh create repeated group" or not django_failed(dj):
        return None
    hw = sql(ctx["args"].rs_db, "SELECT name FROM interest_group WHERE code = 'HW'")[0][0]
    if not says(rs, 200, OH_MADE + NOT_ANNOUNCED) or (body(rs) or {}).get("interest_groups") != [hw]:
        return None
    cdj, crs = change(diffs)
    rec_dj, rec_rs = rows_of(cdj, "rec")[0], rows_of(crs, "rec")[0]
    if cdj["removed"] or crs["removed"] or len(cdj["added"]) != 1 or len(rec_dj) != 1 or len(rec_rs) != 1:
        return None
    a, b = rec_dj[0][2].split("|"), rec_rs[0][2].split("|")
    title = rec_dj[0][1]
    if (a[GROUPS], b[GROUPS]) != ("-", "1") or a[:GROUPS] + a[GROUPS + 1:] != b[:GROUPS] + b[GROUPS + 1:]:
        return None
    if without(crs, "sal") != {"added": sorted([rec_rs[0], ["link", title, "HW"]]), "removed": []}:
        return None
    return "Django's 500 left the record without groups or links; Rust keeps the group once" \
        if audited(req, crs, [title]) else None


def poster_key(req, dj, rs, diffs, ctx):
    if short(req) not in ("w oh create poster ftp", "w oh edit other poster key"):
        return None
    cdj, crs = change(diffs)
    if not says(rs, 400, "File key must be an uploaded file.") or body(rs) != {} or crs["added"] or crs["removed"]:
        return None
    new = rows_of(cdj, "rec")[0]
    if dj["status"] != 200 or len(new) != 1 or new[0][2].split("|")[POSTER] != "stored":
        return None
    return "Rust refuses the poster key (confidential notes); Django's record read back"


def poster_url(req, dj, rs, diffs, ctx):
    if short(req) != "w oh edit poster url":
        return None
    if not all(d["path"] in (".response.poster_thumbnail", "<rows:md>") for d in diffs):
        return None
    own = f"media_content/posters/w4c{req['meta']['seed']}-oh.png"
    if (body(dj) or {}).get("poster_thumbnail") is not None \
            or not str((body(rs) or {}).get("poster_thumbnail")).endswith(own):
        return None
    cdj, crs = change(diffs)
    added, removed = rows_of(cdj, "rec")
    if len(added) != 1 or len(removed) != 1 or len(cdj["added"]) != 1 or len(cdj["removed"]) != 1:
        return None
    new, old = added[0], removed[0]
    a, b = old[2].split("|"), new[2].split("|")
    if (a[POSTER], b[POSTER]) != ("stored", "-") or a[:POSTER] + a[POSTER + 1:] != b[:POSTER] + b[POSTER + 1:]:
        return None
    if crs != {"added": rows_of(crs, "sal")[0], "removed": []} or not audited(req, crs, [new[1]]):
        return None
    return "Django cleared the stored poster; Rust keeps it until the worker replaces it"


def import_accents(req, dj, rs, diffs, ctx):
    if short(req) != "w import" or dj["status"] != 200 or rs["status"] != 200:
        return None
    m = f"{mark(req['meta']['seed'])} md csv"
    accent, poster = f"{m} oh accent", f"{m} oh poster"
    bd, br = body(dj) or {}, body(rs) or {}
    if general(dj) != general(rs) or set(br) != set(bd) | {"announcements_skipped"}:
        return None
    left = [f for f in bd.get("failed_rows", []) if f.get("title") != accent]
    if br.get("failed_rows") != left or len(left) != len(bd.get("failed_rows", [])) - 1:
        return None
    if (br.get("success_count"), br.get("failed_count")) != (bd.get("success_count", 0) + 1, len(left)):
        return None
    cdj, crs = change(diffs)
    if groups(crs, accent) != ["CRE"] or len(notes(crs, accent)) != 1:
        return None
    name = sql(ctx["args"].rs_db, "SELECT name FROM interest_group WHERE code = 'CRE'")[0][0]
    if name == "Creative Design" or rust_fold(name) != rust_fold("Creative Design"):
        return None
    if int(notes(crs, accent)[0][2].split("|")[1]) != learners(ctx, ["CRE"], req["meta"]["user"], active=True):
        return None
    titles = made(crs)
    if br["announcements_skipped"] != sum(unannounced(crs, t) for t in titles):
        return None
    rest = {k: [r for r in crs[k] if r[1] != accent or r[0] == "sal"] for k in ("added", "removed")}
    if not posters_aside(req, cdj, rest, poster, titles):
        return None
    return f"Rust matches {name!r} for 'Creative Design' and leaves the poster cell to the worker; the rest alike"


def posters_aside(req: dict, cdj: dict, crs: dict, poster: str, titles: list[str]) -> bool:
    """Rust's import change, its audit rows for `titles` aside and its record `poster` read with Django's poster
    cell (Django stored the URL, Rust leaves it to the worker: an empty cell), is Django's."""
    fixed = []
    for r in crs["added"]:
        if r[0] == "rec" and r[1] == poster:
            mine = next((x for x in cdj["added"] if x[0] == "rec" and x[1] == poster), None)
            if mine is None:
                return False
            a, b = mine[2].split("|"), r[2].split("|")
            same = a[:POSTER] + a[POSTER + 1:] == b[:POSTER] + b[POSTER + 1:]
            if b[POSTER] != "-" or not a[POSTER].startswith("http") or not same:
                return False
            r = mine
        fixed.append(r)
    return without({"added": sorted(fixed), "removed": crs["removed"]}, "sal") == cdj and audited(req, crs, titles)


def import_poster(req, dj, rs, diffs, ctx):
    if short(req) != "w import" or dj["status"] != 200 or rs["status"] != 200 or body(dj) != body(rs):
        return None
    if not rows_only(diffs):
        return None
    cdj, crs = change(diffs)
    poster = f"{mark(req['meta']['seed'])} md csv oh poster"
    titles = made(crs)
    if made(cdj) != titles or not posters_aside(req, cdj, crs, poster, titles):
        return None
    return f"the same {len(titles)} records; Rust leaves the poster cell to the worker and adds its audit rows"


def import_text_field(req, dj, rs, diffs, ctx):
    cdj, crs = change(diffs)
    if short(req) != "w import file as text" or not django_failed(dj) or not says(rs, 400, "File is required."):
        return None
    return "Django's 500; Rust's 400" if not (cdj["added"] or cdj["removed"] or crs["added"] or crs["removed"]) \
        else None


def when(text: str) -> dt.datetime:
    return dt.datetime.fromisoformat(text.replace("Z", "+00:00"))


def own(head: list[str], a: list[list[str]], b: list[list[str]]) -> tuple[list, list]:
    """Both sides' rows without what each server makes for itself: the id and `created_at` of a record only one
    side has (each made its own), every `updated_at` (masked in answers too) and an uploaded poster's file name."""
    i, c, u = head.index("id"), head.index("created_at"), head.index("updated_at")
    both = {r[i] for r in a} & {r[i] for r in b}

    def norm(rows):
        return sorted([("<made>" if j == u or (j in (i, c) and r[i] not in both) else UPLOAD.sub("<upload>", v))
                       for j, v in enumerate(r)] for r in rows)
    return norm(a), norm(b)


def export_order(req, dj, rs, diffs, ctx):
    if req["method"] != "GET" or "bulk/export/" not in req["path"] or not dj["status"] == rs["status"] == 200:
        return None
    if not all(d["path"].startswith(".<csv>") for d in diffs):
        return None
    a, b = (r["json"].get("<csv>") if isinstance(r["json"], dict) else None for r in (dj, rs))
    if not a or not b or a[0] != b[0]:
        return None
    head = b[0]
    if not {"id", "date", "created_at", "updated_at"} <= set(head):
        return None
    mine, theirs = own(head, a[1:], b[1:])
    if mine != theirs:
        return None
    i, d, c = head.index("id"), head.index("date"), head.index("created_at")
    rows = b[1:]
    want = sorted(rows, key=lambda r: r[i])
    want.sort(key=lambda r: when(r[c]), reverse=True)
    want.sort(key=lambda r: r[d], reverse=True)
    if rows != want:
        return None
    return f"the same {len(rows)} rows; Rust's by date, then made, newest first, then id"


RULES = [
    ("W4-NTF-1", active_audience),
    ("W4-MED-2", lead_other_group),
    ("W4-MED-4", repeated_group),
    ("W4-MED-1", poster_key),
    ("W4-MED-5", poster_url),
    ("W4-MED-8", import_accents),
    ("W4-MED-5", import_poster),
    ("W4-MED-7", import_text_field),
    ("W4-MED-9", export_order),
    ("W4-MED-10", audit),
]
