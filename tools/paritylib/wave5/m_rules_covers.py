"""Wave 5b media rules for profile covers (`cv:`): `ADR-0015`, an owner decision. With the media worker set, Rust
stores a cover on R2: each answer and row change below is checked against the bytes the request sent.

- Rust: the cover's link is `{MEDIA_PUBLIC_BASE_URL}/v1/media/<media id>`; an upload adds one `user_cover` row,
  `ATTACHED` with the worker's report (WebP, the bytes' size, 120 x 40), its `user`/`cover` attachment and one
  upload the worker fake took (a grant for `user_cover`, 5 MiB, 2000 px, a `user/cover/<uuid4>.webp` key, the bytes
  and their type); a replaced or deleted cover's row moves to `DELETING` and its attachment goes; a GIF is refused
  ("Expected an image file": the worker takes JPEG, PNG and WebP). Rust's own cover rows are read from its copy.
- Django: the link is its `/muback-media/user/cover/<id>.png` URL and the file in its media folder holds the bytes.
"""

from __future__ import annotations

import collections
import hashlib
import os
import re

from ..core import sql
from .i_rules_common import body, changes, quiet, says
from .m_common import MID
from .m_covers import GIF

REMOVED = "Cover image removed successfully"
MiB = 1024 * 1024


def kinds(change: dict) -> dict:
    """The rows of a change by kind: {kind: {"added": [...], "removed": [...]}}."""
    out = collections.defaultdict(lambda: {"added": [], "removed": []})
    for side in ("added", "removed"):
        for row in change[side]:
            out[row[0]][side].append(row)
    return out


def sent_file(req: dict) -> bytes:
    """The file part of the request's multipart body."""
    raw = req["body"]
    head, _, rest = raw.partition(b"\r\n\r\n")
    return rest.rsplit(b"\r\n--", 1)[0] if b'name="cover"' in head else b""


def file_row(key: str, data: bytes) -> list[str]:
    return ["file", key, str(len(data)), hashlib.sha256(data).hexdigest()[:16]]


def asset_row(key: str, status: str, size: int) -> list[str]:
    return ["asset", key, "user_cover", status, "PUBLIC", "True", "True", "user/cover/<uuid>.webp", "image/webp",
            str(size), "120", "40", "parity-etag", "-", "1"]


def put_row(key: str, data: bytes) -> list[str]:
    return ["put", key, "200", "user_cover", str(5 * MiB), "2000", "user/cover/<uuid4>.webp", "image/png",
            str(len(data)), hashlib.sha256(data).hexdigest()[:16]]


def django_link(res: dict, user_id: str) -> bool:
    link = (body(res) or {}).get("cover_pic")
    return res["status"] == 200 and isinstance(link, str) and link.endswith(f"/muback-media/user/cover/{user_id}.png")


def rust_link(res: dict) -> str | None:
    """The media id of Rust's cover link, when the link has the public base URL's shape."""
    link = (body(res) or {}).get("cover_pic")
    base = re.escape(os.environ.get("MEDIA_PUBLIC_BASE_URL", "").rstrip("/"))
    got = re.fullmatch(f"{base}/v1/media/({MID.pattern})", link) if isinstance(link, str) else None
    return got.group(1) if res["status"] == 200 and got else None


def attached_to(db: str, user_id: str) -> list[str]:
    return [r[0] for r in sql(db, """SELECT m.id FROM media_attachment a JOIN media_asset m ON m.id = a.media_id
                                    WHERE a.target_type = 'user' AND a.target_id = %s AND a.role = 'cover'
                                    AND m.status = 'ATTACHED'""", user_id)]


def rust_stored(r: dict, key: str, data: bytes, before: int | None) -> bool:
    """Rust's change for a stored cover: the new row attached, the upload taken, the cover before it released.
    A replace leaves the attachment row's columns as they were (one ATTACHED cover before and after)."""
    k = kinds(r)
    added = [asset_row(key, "ATTACHED", len(data))] + ([asset_row(key, "DELETING", before)] if before else [])
    removed = [asset_row(key, "ATTACHED", before)] if before else []
    attached = [] if before else [["attached", key, "user_cover", "ATTACHED"]]
    return (sorted(k["asset"]["added"]) == sorted(added) and k["asset"]["removed"] == removed
            and k["attached"] == {"added": attached, "removed": []}
            and k["put"] == {"added": [put_row(key, data)], "removed": []} and set(k) <= {"asset", "attached", "put"})


def r_covers(req, dj, rs, diffs, ctx):
    name, fx = req["name"].removeprefix("cv:"), req["meta"]["fx"]
    if name not in ("upload", "replace", "get after upload", "gif", "delete"):
        return None
    uid, (d, r) = fx["c1"][0], changes(diffs, "cv")
    if name == "get after upload":
        mid = rust_link(rs)
        fine = (django_link(dj, uid) and quiet(d) and quiet(r) and mid is not None
                and attached_to(ctx["args"].rs_db, uid) == [mid])
    elif name in ("upload", "replace"):
        data, before = sent_file(req), len(fx["first"]) if name == "replace" else None
        old = [file_row("c1", fx["first"])] if before else []
        fine = (django_link(dj, uid) and d == {"added": [file_row("c1", data)], "removed": old}
                and rust_link(rs) is not None and rust_stored(r, "c1", data, before))
    elif name == "gif":
        fine = (django_link(dj, uid) and says(rs, 400, "Expected an image file") and quiet(r)
                and d == {"added": [file_row("c1", sent_file(req))], "removed": [file_row("c1", fx["second"])]})
    else:
        size = len(fx["second"])
        fine = (says(dj, 200, REMOVED) and says(rs, 200, REMOVED)
                and d == {"added": [], "removed": [file_row("c1", GIF)]}
                and kinds(r)["asset"] == {"added": [asset_row("c1", "DELETING", size)],
                                         "removed": [asset_row("c1", "ATTACHED", size)]}
                and kinds(r)["attached"] == {"added": [], "removed": [["attached", "c1", "user_cover", "ATTACHED"]]})
    return "covers are stored on R2 through the media worker (ADR 0015)" if fine else None


RULES = (("ADR-0015", r_covers),)
