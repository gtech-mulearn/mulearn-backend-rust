"""Wave 4c helpers shared by the `in`, `im`, `rg`, `md` and `mc` modules: the MARK, fixed ids, the user picker,
UTC and IST days, a small PNG, CSV files and the upload hook.

Every row a 4c setup or request creates carries the seed's MARK: `W4C<seed>` at the start of titles, names and
team codes, `w4c<seed>-` in slugs. Setup ids are uuid5 values of the seed, the area and a name (namespace
`mulearn-parity-w4c`), so both copies hold the same ids. Learners come from offsets above every 4b area (1200 on),
30 per seed, so no two areas or seeds pick the same people; seeds 1 and 2 pick different seed rows with `nth`.
"""

from __future__ import annotations

import datetime as dt
import re
import struct
import uuid
import zlib

from ..core import call, sql
from .b_common import (ACTIVE, LEARNER_ONLY, NEW, WHEN, adder, admin, both, broken, chain, drop_cache,  # noqa: F401
                       forget, insert, multipart, nth, workbook)
from .common import shared  # noqa: F401  (re-exported)
from .mentors_apps import quoted  # noqa: F401  (re-exported)

BASE = {"in": 1200, "im": 1350, "rg": 1500, "md": 1650, "mc": 1800}
PER_SEED = 30
UPLOAD = "<upload{}>"  # a body value the upload hook replaces with the n-th key the called server answered
UPLOADED = re.compile(r"comics/chapters/[0-9a-fA-F-]{8,}\.(png|jpg|jpeg|webp|gif|pdf)")


def mark(seed: int) -> str:
    return f"W4C{seed}"


def slug(seed: int) -> str:
    return f"w4c{seed}-"


def fixed(seed: int, area: str, name: str) -> str:
    return str(uuid.uuid5(uuid.NAMESPACE_URL, f"mulearn-parity-w4c/{seed}/{area}/{name}"))


def people(db: str, area: str, seed: int, n: int) -> list[list[str]]:
    """`n` (at most 30) active learners (Student/Mulearner only, no company, no mentor profile) with a verified
    College link: [id, muid, college]."""
    rows = sql(db, f"""SELECT u.id, u.muid, MIN(l.org_id) FROM user u
                       JOIN user_organization_link l ON l.user_id = u.id AND l.verified = 1
                       JOIN organization o ON o.id = l.org_id AND o.org_type = 'College'
                       WHERE {ACTIVE} AND {LEARNER_ONLY} AND u.muid <> 'system@mulearn'
                         AND EXISTS (SELECT 1 FROM wallet w WHERE w.user_id = u.id)
                         AND NOT EXISTS (SELECT 1 FROM company c WHERE c.company_user_id = u.id)
                         AND NOT EXISTS (SELECT 1 FROM user_mentor m WHERE m.user_id = u.id)
                       GROUP BY u.id, u.muid ORDER BY u.id LIMIT {n} OFFSET {BASE[area] + PER_SEED * (seed - 1)}""")
    if len(rows) < n or n > PER_SEED:
        raise SystemExit(f"wave4c {area}: only {len(rows)} learners for seed {seed}")
    return rows


def cast(names: tuple, crowd: list) -> dict:
    """The area's write users by name, in pick order."""
    if len(crowd) < len(names):
        raise SystemExit(f"wave4c: {len(names)} write users wanted, {len(crowd)} picked")
    return dict(zip(names, crowd))


def utc_today() -> dt.date:
    return dt.datetime.now(dt.timezone.utc).date()


def ist_today() -> dt.date:
    return (dt.datetime.now(dt.timezone.utc) + dt.timedelta(hours=5, minutes=30)).date()


def day(offset: int = 0, ist: bool = False) -> str:
    """A date `offset` days from today (UTC, or IST), as `YYYY-MM-DD`."""
    return ((ist_today() if ist else utc_today()) + dt.timedelta(days=offset)).isoformat()


def dmy(offset: int = 0) -> str:
    """The same as `day`, as Office Hours take it (`DD/MM/YYYY`)."""
    return (utc_today() + dt.timedelta(days=offset)).strftime("%d/%m/%Y")


def last_month() -> tuple[int, int]:
    first = utc_today().replace(day=1) - dt.timedelta(days=1)
    return first.year, first.month


def role(args, seed: int, area: str, key: str, user_id: str, title: str, verified: int = 1) -> str:
    """A role link with a fixed id (`<area>/role-<key>`)."""
    rid = fixed(seed, area, f"role-{key}")
    both(args, f"""INSERT INTO user_role_link (id, user_id, role_id, verified, is_active, created_by, created_at)
                   SELECT %s, %s, r.id, {verified}, 1, %s, '{WHEN}' FROM role r WHERE r.title = %s""",
         rid, user_id, user_id, title)
    return rid


def shared_role(args, rid: str, title: str, by: str) -> None:
    """A role the parity copy lacks, added once for every seed (INSERT IGNORE); `drop_role` takes it away."""
    both(args, f"""INSERT IGNORE INTO role (id, title, description, updated_by, updated_at, created_by, created_at)
                   VALUES (%s, %s, 'parity: the role mu_parity lacks', %s, '{WHEN}', %s, '{WHEN}')""",
         rid, title, by, by)


def drop_role(rid: str) -> str:
    return f"""DELETE FROM role WHERE id = '{rid}'
               AND NOT EXISTS (SELECT 1 FROM user_role_link WHERE role_id = '{rid}')"""


def drop_links(users: list[str]) -> str:
    """Every role link of the write users but their seed learner roles."""
    return f"""DELETE l FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE l.user_id IN ({quoted(users)})
               AND r.title NOT IN ('Student', 'Mulearner')"""


def png(n: int = 0) -> bytes:
    """A valid 1x1 PNG; `n` changes its colour, so two uploads are different files."""
    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)
    raw = b"\x00" + bytes([n % 256, 128, 64])
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 1, 1, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))


def csv_bytes(rows: list[list[str]]) -> bytes:
    """A UTF-8 CSV of `rows` (the first is the header); cells hold no comma or quote unless quoted here."""
    def cell(v: str) -> str:
        return '"' + v.replace('"', '""') + '"' if any(c in v for c in ',"\n') else v
    return ("\r\n".join(",".join(cell(v) for v in row) for row in rows) + "\r\n").encode()


def fill(value, keys: list[str]):
    """`value` with every UPLOAD placeholder replaced by the matching key."""
    if isinstance(value, str):
        for n, key in enumerate(keys):
            value = value.replace(UPLOAD.format(n), key)
        return value
    if isinstance(value, list):
        return [fill(v, keys) for v in value]
    if isinstance(value, dict):
        return {k: fill(v, keys) for k, v in value.items()}
    return value


def uploaded(fx: dict, req: dict, path: str, fields: dict, n: int = 1):
    """A `before` hook for `req`: `n` PNG uploads through `path` (a multipart `file` plus `fields`) as the request's
    caller, to the server `core.send` is about to call (Django first, then Rust; the base URLs are the ones
    the area's setup stored in `fx["servers"]`), then the body with the keys that server answered.

    Each server only takes keys of files the caller uploaded to it, so the key cannot be shared or made up."""
    template, calls = req.get("body"), {"n": 0}

    def before() -> None:
        base = fx["servers"][calls["n"] % 2]
        calls["n"] += 1
        keys = []
        for i in range(n):
            form = multipart(fields, {"file": (f"w4c-page{i}.png", "image/png", png(i + calls["n"]))})
            res = call(base, {"method": "POST", "path": path, "token": req.get("token"), **form})
            got = res["json"] if isinstance(res["json"], dict) else {}
            keys.append(str((got.get("response") or {}).get("image_key") or "upload-refused"))
        req["body"] = fill(template, keys)
    return before


def servers(args, fx: dict) -> None:
    """Keep the two base URLs where the upload hooks find them."""
    fx["servers"] = (args.django, args.rust)


def scrub(rows: list[list[str]]) -> list[list[str]]:
    """Rows with uploaded file keys (each server names its own files) read as `<upload>`."""
    return [[UPLOADED.sub("<upload>", c) for c in r] for r in rows]
