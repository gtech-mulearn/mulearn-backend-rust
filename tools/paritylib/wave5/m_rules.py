"""Wave 5b media rules for the upload grants (`mu:`), the worker's calls (`mw:`) and the file route (`mf:`), each
checked against the fixtures, the copies, the disk and the grants as the worker reads them. Rules read Django's copy;
a row only Rust writes is read from the change it made.

- `W5-MDA-1` the file route serves only regular files inside the media root (no `..` part, absolute path or NUL,
  links resolved): anything else is the API's JSON 404 "Not found", checked on Django's media folder.
- `W5-MDA-2` a `media/` body that is not a JSON object reads as an empty one: `uploads/` answers "Unknown purpose"
  and `complete/` "Upload details do not match", nothing written; Django's 500.
- `W5-MDA-3` `complete/` refuses an expired `PENDING` upload (409, the row kept); the fixture's row expired in 2020.
- `W5-MDA-4` `complete/` refuses a `size_bytes` beyond the column (an unsigned 32-bit int) like any bad size (409).
- `W5-MDA-5` `uploads/` counts unexpired `PENDING` and `READY` uploads toward the 20: read from Django's copy, the
  caller's open uploads before the request reach 20 with Rust's count and not with `PENDING` alone.
- `ADR-0015` (an owner decision) `user_cover` is an upload purpose: the caller's own cover (no target or its own id,
  5 MiB, 2000 px); Django had no such purpose. The cover routes are in `m_rules_covers`.
"""

from __future__ import annotations

import os
from datetime import datetime, timezone
from pathlib import Path
from urllib.parse import unquote

from ..core import sql
from .i_rules_common import body, changes, django_failed, general, quiet, says
from .m_common import roots

NOT_FOUND = "Not found"
NO_UPLOAD = "You do not have permission to upload this image"
TOO_MANY = "Too many unfinished uploads. Please wait a few minutes and try again"
BAD_SIZE = "'size_bytes' must be a positive whole number"
MiB = 1024 * 1024


def json_404(rs: dict) -> bool:
    j = rs["json"] if isinstance(rs["json"], dict) else {}
    return rs["status"] == 404 and j.get("hasError") is True and general(rs) == [NOT_FOUND]


def served_file(root: Path, path: str) -> bool:
    """Whether `path` (as requested, percent-encoded) names a regular file inside `root` once links are resolved,
    with no `..` part, absolute path, NUL or backslash."""
    text = unquote(path)
    if text.startswith("/") or "\x00" in text or "\\" in text or ".." in text.split("/"):
        return False
    full = Path(os.path.realpath(root / text))
    return full.is_file() and full.is_relative_to(Path(os.path.realpath(root)))


def r_file_route(req, dj, rs, diffs, ctx):
    if not req["name"].startswith("mf:") or req.get("keep_headers") or not json_404(rs):
        return None
    path = req["path"].removeprefix("/muback-media/")
    fine = not served_file(roots()["dj"], path) and dj["status"] != 304
    return "only regular files inside the media root are served; anything else is the JSON 404" if fine else None


def r_not_object(req, dj, rs, diffs, ctx):
    if req["name"] not in ("mu:array body", "mw:complete array body") or not django_failed(dj):
        return None
    check = req["name"][:2]
    d, r = changes(diffs, check)
    want = says(rs, 400, "Unknown purpose") if check == "mu" else says(rs, 409, "Upload details do not match")
    fine = want and quiet(d) and quiet(r) and isinstance(req["body"], list)
    return "a body that is not an object reads as an empty one" if fine else None


def stored_row(change: dict, size: int) -> bool:
    """One `mw` row moved from PENDING to READY with the reported size, 24 hours to attach."""
    return (len(change["removed"]) == 1 and len(change["added"]) == 1 and change["removed"][0][3] == "PENDING"
            and change["added"][0][3] == "READY" and change["added"][0][9] == str(size)
            and change["added"][0][13] == "1440")


def r_expired(req, dj, rs, diffs, ctx):
    if req["name"] != "mw:complete expired":
        return None
    row = req["meta"]["fx"]["rows"]["old"]
    now = datetime.now(timezone.utc).replace(tzinfo=None)
    expired = datetime.strptime(row["expires_at"], "%Y-%m-%d %H:%M:%S") < now
    d, r = changes(diffs, "mw")
    fine = (expired and says(rs, 409, "Upload can no longer be completed (PENDING)") and quiet(r)
            and dj["status"] == 200 and body(dj) == {"media_id": row["id"], "status": "READY"}
            and stored_row(d, req["body"]["size_bytes"]))
    return "an expired PENDING upload can no longer be completed" if fine else None


def r_column(req, dj, rs, diffs, ctx):
    if req["name"] != "mw:complete size beyond column":
        return None
    d, r = changes(diffs, "mw")
    fine = (req["body"]["size_bytes"] > 2 ** 32 - 1 and says(rs, 409, BAD_SIZE) and quiet(r) and quiet(d)
            and django_failed(dj))
    return "a size beyond the column is refused like any bad size" if fine else None


def open_uploads(db: str, user_id: str) -> tuple[int, int]:
    """(PENDING, PENDING or READY) unexpired uploads of the user."""
    got = sql(db, """SELECT SUM(status = 'PENDING'), COUNT(*) FROM media_asset WHERE owner_id = %s
                     AND status IN ('PENDING', 'READY') AND expires_at > UTC_TIMESTAMP(6)""", user_id)[0]
    return int(got[0] or 0), int(got[1] or 0)


def r_quota(req, dj, rs, diffs, ctx):
    if req["name"] != "mu:quota ready 2" or not says(rs, 400, TOO_MANY) or dj["status"] != 200:
        return None
    d, r = changes(diffs, "mu")
    pending, both_kinds = open_uploads(ctx["args"].dj_db, req["meta"]["user"])
    # Django's copy holds this request's own upload: the counts before it are one less.
    fine = (quiet(r) and len(d["added"]) == 1 and not d["removed"] and d["added"][0][3] == "PENDING"
            and pending - 1 + 1 <= 20 < both_kinds - 1 + 1)
    return "unexpired PENDING and READY uploads count toward the 20" if fine else None


def cover_grant(upload: dict, owner: str) -> bool:
    token = upload.get("upload_token") or {}
    claims = token.get("claims") or {}
    return (claims == {"iss": "mulearn-api", "aud": "media-worker", "sub": owner, "purpose": "user_cover",
                       "max_bytes": 5 * MiB, "max_dim": 2000}
            and token.get("ttl") == 300 and token.get("ids") == [True, True]
            and token.get("storage_key") == "user/cover/<uuid4>.webp" and upload.get("max_bytes") == 5 * MiB
            and upload.get("media_id") == "<media id>"
            and upload.get("upload_url") == "<worker>/v1/uploads/<upload id>")


def r_user_cover(req, dj, rs, diffs, ctx):
    name = req["name"].removeprefix("mu:")
    if not name.startswith("user_cover") or not says(dj, 400, "Unknown purpose"):
        return None
    d, r = changes(diffs, "mu")
    owner, sent = req["meta"]["user"], req["body"]
    if not quiet(d):
        return None
    if name in ("user_cover own", "user_cover own target"):
        got = body(rs) or {}
        uploads = got.get("uploads") or [{}]
        row = ["asset", "own", "user_cover", "PENDING", "PUBLIC", "True", "True", "user/cover/<uuid>.webp", "-", "-",
               "-", "-", "-", "15", "1"]
        fine = (rs["status"] == 200 and len(uploads) == 1 and cover_grant(uploads[0], owner)
                and sent.get("target_id") in (None, owner) and r == {"added": [row], "removed": []})
    elif name == "user_cover other target":
        fine = sent["target_id"] != owner and says(rs, 403, NO_UPLOAD) and quiet(r)
    else:
        fine = sent["size_bytes"] > 5 * MiB and says(rs, 400, "File 1: larger than 5.0 MB") and quiet(r)
    return "user_cover is the caller's own cover (ADR 0015)" if fine else None


RULES = (("W5-MDA-1", r_file_route), ("W5-MDA-2", r_not_object), ("W5-MDA-3", r_expired), ("W5-MDA-4", r_column),
         ("W5-MDA-5", r_quota), ("ADR-0015", r_user_cover))
