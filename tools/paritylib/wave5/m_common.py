"""Wave 5b helpers shared by the media areas: `mu` (upload grants), `mw` (the worker's two calls), `mf` (the media
file route) and `cv` (profile covers with the media worker on).

Every row a media setup writes has a fixed id: media ids `med_` and upload ids `upl_` followed by 22 hex digits of
the SHA-256 of the seed, the area and a name; storage keys hold a uuid5 of the same (namespace `mulearn-parity-w5m`),
so both copies hold the same rows. Users come from `people`: active learners (Student/Mulearner roles only, ASCII
muids ending in `@mulearn`) from offset 440 of the end of the id order, 12 per seed, with no media row of their own
and no cover file in either media folder.

`scripts/parity_run.sh` gives a wave 5 run's servers the same media settings: a P-256 grant key made for the run,
key id, service secret, public base URL, and the media-worker fake on 8199 (`upstream.UpstreamHandler.media_put`).
An upload grant holds random ids and times, so `grant_view` replaces each grant of an answer with what the worker
reads from it (`upstream.verify_grants`): the header, the claims without ids and times, their key order, the
lifetime, whether its ids are the answer's, and the storage key's shape. Both servers' grants then compare as data.

The two servers have their own media folders: Django's baseline serves `<DJANGO_DIR>/media` (`MEDIA_ROOT`), Rust
`mulearnbackend/media` (`MULEARN_RS_MEDIA_ROOT`, scripts/serve_rust.sh); `roots` names both.
"""

from __future__ import annotations

import hashlib
import os
import re
import struct
import uuid
import zlib
from pathlib import Path

from ..core import ROOT, sql
from ..wave4.b_common import both, forget, insert, nth  # noqa: F401  (re-exported)
from ..wave4.common import ACTIVE, LEARNER_ONLY, WHEN, adder, admin  # noqa: F401  (re-exported)

OFFSET = 440
PER_SEED = 12
MID = re.compile(r"med_[A-Za-z0-9]{22}")
UID = re.compile(r"upl_[A-Za-z0-9]{22}")
UUID4 = r"[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}"
TIMES = ("jti", "media_id", "storage_key_enc", "iat", "exp")


def mark(seed: int) -> str:
    return f"W5M{seed}"


def fixed(seed: int, area: str, name: str) -> str:
    return str(uuid.uuid5(uuid.NAMESPACE_URL, f"mulearn-parity-w5m/{seed}/{area}/{name}"))


def media_id(seed: int, area: str, name: str, prefix: str = "med_") -> str:
    return prefix + hashlib.sha256(f"w5m/{seed}/{area}/{name}".encode()).hexdigest()[:22]


def roots() -> dict[str, Path]:
    """Each server's media folder, by side."""
    django = Path(os.environ.get("DJANGO_DIR") or ROOT / "mulearnbackend")
    return {"dj": django / "media", "rs": ROOT / "mulearnbackend" / "media"}


def side(args, db: str) -> str:
    return "dj" if db == args.dj_db else "rs"


def people(db: str, seed: int, start: int, n: int) -> list[list[str]]:
    """Users `start` to `start + n` of the seed: [id, muid]. None has a media row or a cover file."""
    rows = sql(db, f"""SELECT u.id, u.muid FROM user u
                       WHERE {ACTIVE} AND {LEARNER_ONLY} AND u.muid REGEXP '^[a-z0-9._-]+@mulearn$'
                         AND NOT EXISTS (SELECT 1 FROM media_asset m WHERE m.owner_id = u.id OR m.created_by = u.id)
                       ORDER BY u.id DESC LIMIT {PER_SEED * 4} OFFSET {OFFSET + PER_SEED * (seed - 1)}""")
    free = [r for r in rows if not any((p / "user" / "cover" / f"{r[0]}.png").exists() for p in roots().values())]
    if len(free) < start + n or start + n > PER_SEED:
        raise SystemExit(f"wave5m: only {len(free)} users for seed {seed}")
    return free[start:start + n]


def asset(seed: int, area: str, name: str, owner: str, status: str, expires: str | None, **extra) -> dict:
    """A `media_asset` row with fixed ids (purpose `ig_cover`, PUBLIC, created at WHEN)."""
    row = {"id": media_id(seed, area, name), "upload_id": media_id(seed, area, name, "upl_"), "owner_id": owner,
           "purpose": "ig_cover", "storage_key": f"interest_group/cover/{fixed(seed, area, name)}.webp",
           "status": status, "visibility": "PUBLIC", "expires_at": expires, "created_by": owner, "updated_by": owner,
           "created_at": WHEN, "updated_at": WHEN}
    row.update(extra)
    return row


def asset_rows(db: str, owners: dict[str, str]) -> list[list[str]]:
    """The media rows of `owners` ({user id: key}): kind `asset` with the owner's key, purpose, status, visibility,
    whether the ids and storage key have their shapes, the worker's values, the time left in minutes from the last
    write, and whether `created_by`/`updated_by` are the owner."""
    if not owners:
        return []
    ids = ", ".join("'" + i + "'" for i in owners)
    rows = sql(db, f"""SELECT owner_id, purpose, CAST(status AS CHAR), CAST(visibility AS CHAR), id, upload_id,
                              storage_key, IFNULL(mime_type, '-'), IFNULL(size_bytes, '-'), IFNULL(width, '-'),
                              IFNULL(height, '-'), IFNULL(etag, '-'),
                              IFNULL(ROUND(TIMESTAMPDIFF(SECOND, updated_at, expires_at) / 60), '-'),
                              created_by = owner_id AND updated_by = owner_id
                       FROM media_asset WHERE owner_id IN ({ids})""")
    out = []
    for owner, purpose, status, vis, mid, uid, key, *rest in rows:
        shape = re.sub(UUID4, "<uuid>", key)
        out.append(["asset", owners[owner], purpose, status, vis, str(bool(MID.fullmatch(mid))),
                    str(bool(UID.fullmatch(uid))), shape, *rest])
    return out


def drop_assets(args, owners: list[str]) -> None:
    """Every media row of `owners` and its attachments, from both copies."""
    if owners:
        ids = ", ".join("'" + i + "'" for i in owners)
        forget(args, f"DELETE FROM media_attachment WHERE media_id IN (SELECT id FROM media_asset WHERE owner_id IN "
                     f"({ids}))", f"DELETE FROM media_asset WHERE owner_id IN ({ids})")


def grant_shape(upload: dict, got: dict) -> dict:
    """One upload of an answer as it compares: ids by their shapes, the URL by its pattern, the grant by its reading."""
    if "error" in got:
        return {**upload, "upload_token": {"error": got["error"]}}
    claims, worker = got["claims"], os.environ.get("MEDIA_WORKER_URL", "").rstrip("/")
    mid, uid = upload.get("media_id"), upload.get("upload_id")
    return {**upload,
            "media_id": "<media id>" if isinstance(mid, str) and MID.fullmatch(mid) else mid,
            "upload_id": "<upload id>" if isinstance(uid, str) and UID.fullmatch(uid) else uid,
            "upload_url": "<worker>/v1/uploads/<upload id>" if upload.get("upload_url") == f"{worker}/v1/uploads/{uid}"
            else upload.get("upload_url"),
            "upload_token": {"header": got["header"], "claims": {k: v for k, v in claims.items() if k not in TIMES},
                             "order": got["order"], "ttl": claims.get("exp", 0) - claims.get("iat", 0),
                             "ids": [claims.get("jti") == uid, claims.get("media_id") == mid],
                             "storage_key": re.sub(UUID4, "<uuid4>", got["storage_key"])}}


def grant_view(res: dict) -> dict:
    """An answer of `media/uploads/` with each grant replaced by `grant_shape` (the top-level copy as well)."""
    from ..upstream import verify_grants
    body = res["json"].get("response") if isinstance(res["json"], dict) else None
    uploads = body.get("uploads") if isinstance(body, dict) else None
    if not isinstance(uploads, list) or not uploads:
        return res
    shaped = [grant_shape(u, g) if isinstance(u, dict) else u
              for u, g in zip(uploads, verify_grants([u.get("upload_token") if isinstance(u, dict) else "" for u in
                                                       uploads]))]
    top = {k: v for k, v in body.items() if k != "uploads"}
    if top and isinstance(uploads[0], dict) and top == uploads[0]:
        top = shaped[0]
    return {**res, "json": {**res["json"], "response": {**top, "uploads": shaped}}}


def png(width: int = 3, height: int = 2, pad: int = 0) -> bytes:
    """A real PNG of `width` x `height` grey pixels (and `pad` zero bytes in a text chunk)."""
    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    rows = b"".join(b"\x00" + b"\x80" * width for _ in range(height))
    extra = chunk(b"tEXt", b"pad\x00" + b"0" * pad) if pad else b""
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 0, 0, 0, 0)) + extra
            + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))


def multipart(parts: list[tuple[str, str | None, str | None, bytes]]) -> tuple[bytes, str]:
    """A multipart body of (field, file name or None, content type or None, bytes) parts, and its content type."""
    boundary = "w5m-parity-boundary"
    out = b""
    for field, filename, ctype, data in parts:
        disposition = f'form-data; name="{field}"' + (f'; filename="{filename}"' if filename else "")
        out += f"--{boundary}\r\nContent-Disposition: {disposition}\r\n".encode()
        out += (f"Content-Type: {ctype}\r\n" if ctype else "").encode() + b"\r\n" + data + b"\r\n"
    return out + f"--{boundary}--\r\n".encode(), f"multipart/form-data; boundary={boundary}"


def service_key() -> dict:
    """The worker's header with the run's service secret (a test value, scripts/parity_run.sh)."""
    return {"X-Media-Service-Key": os.environ.get("MEDIA_SERVICE_SECRET", "")}
