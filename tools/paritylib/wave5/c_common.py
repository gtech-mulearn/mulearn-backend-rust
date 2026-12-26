"""Wave 5a lane C helpers shared by the `kv` (karma vouchers) and `dn` (donate) areas: the MARK, fixed ids, the
user picker, a role link, client addresses, an xlsx with number cells and a signature no Checkout made.

Every row a lane C setup or request creates carries the seed's MARK: `W5C<seed>` at the start of titles, names and
descriptions, `#w5c<seed>-` in task hashtags, `w5c<seed>-` before the `@donate.parity.example` donor emails. Setup
ids are uuid5 values of the seed, the area and a name (namespace `mulearn-parity-w5c`), so both copies hold the same
ids. Users come from the end of the id order (offset 200 on, 8 per seed), clear of the start lane B reads from.
"""

from __future__ import annotations

import hashlib
import hmac
import io
import re
import uuid
import zipfile

from ..core import sql
from ..wave4.b_common import (ACTIVE, LEARNER_ONLY, NEW, WHEN, adder, admin, both, broken, chain,  # noqa: F401
                              forget, insert, multipart, workbook)
from ..wave4.d_common import burst, quoted  # noqa: F401  (re-exported)

PER_SEED = 8
OFFSET = 200
SYSTEM_ADMIN = "00000000-0000-4000-8000-000000000001"  # SYSTEM_ADMIN_ID both servers are given (tools/run_django.sh)
# The test secret scripts/parity_run.sh gives both servers: a signature made with it over another message is one
# no Checkout made, so each server refuses it before any Razorpay call.
TEST_SECRET = "parity-razorpay-secret"


def mark(seed: int) -> str:
    return f"W5C{seed}"


def fixed(seed: int, area: str, name: str) -> str:
    return str(uuid.uuid5(uuid.NAMESPACE_URL, f"mulearn-parity-w5c/{seed}/{area}/{name}"))


def people(db: str, area: str, seed: int, n: int) -> list[list[str]]:
    """`n` (at most 8) active learners with ASCII muids and lowercase ASCII emails, counted from the end of the id
    order: [id, muid, email, full_name]."""
    start = OFFSET + PER_SEED * (seed - 1)
    rows = sql(db, f"""SELECT u.id, u.muid, u.email, u.full_name FROM user u
                       WHERE {ACTIVE} AND {LEARNER_ONLY} AND u.muid <> 'system@mulearn'
                         AND u.muid REGEXP '^[a-z0-9@._-]+$' AND u.email REGEXP '^[a-z0-9@._+-]+$'
                         AND u.full_name REGEXP '^[A-Za-z .]+$'
                       ORDER BY u.id DESC LIMIT {n} OFFSET {start}""")
    if len(rows) < n or n > PER_SEED:
        raise SystemExit(f"wave5c {area}: only {len(rows)} users for seed {seed}")
    return rows


def role(args, seed: int, area: str, key: str, user_id: str, title: str) -> str:
    """A verified, active role link with a fixed id (`<area>/role-<key>`), in both copies."""
    rid = fixed(seed, area, f"role-{key}")
    both(args, f"""INSERT INTO user_role_link (id, user_id, role_id, verified, is_active, created_by, created_at)
                   SELECT %s, %s, r.id, 1, 1, %s, '{WHEN}' FROM role r WHERE r.title = %s""",
         rid, user_id, user_id, title)
    return rid


def client(seed: int, n: int) -> str:
    """The `n`-th client address of the seed: each request of a limited route comes from its own address."""
    return f"10.55.{seed}.{n}"


def unsigned(message: str) -> str:
    """A well-formed signature (HMAC-SHA256 hex under the test secret) of a message other than `message`."""
    other = message + "|not-this-payment"
    sig = hmac.new(TEST_SECRET.encode(), other.encode(), hashlib.sha256).hexdigest()
    assert sig != hmac.new(TEST_SECRET.encode(), message.encode(), hashlib.sha256).hexdigest()
    return sig


def sheet(rows: list[list]) -> bytes:
    """`workbook` (one sheet, inline strings) with each int cell written as a number, as Excel saves a karma
    column; None leaves the cell out."""
    raw = workbook([["" if v is None else str(v) for v in row] for row in rows])
    nums = {f"{chr(65 + c)}{r}" for r, row in enumerate(rows, start=1) for c, v in enumerate(row)
            if isinstance(v, int) and not isinstance(v, bool)}
    cell = re.compile(r'<c r="([A-Z]+[0-9]+)" t="inlineStr"><is><t>(-?[0-9]+)</t></is></c>')
    src, out = zipfile.ZipFile(io.BytesIO(raw)), io.BytesIO()
    with zipfile.ZipFile(out, "w") as z:
        for name in src.namelist():
            text = src.read(name).decode()
            if name == "xl/worksheets/sheet1.xml":
                text = cell.sub(lambda m: f'<c r="{m[1]}"><v>{m[2]}</v></c>' if m[1] in nums else m[0], text)
            z.writestr(name, text)
    return out.getvalue()


def upload(rows: list[list] | None = None, raw: bytes | None = None, field: str = "voucher_log") -> dict:
    """A request's multipart `body`/`ctype`: the workbook of `rows` (or `raw` bytes) in `field`."""
    data = sheet(rows) if rows is not None else (raw or b"")
    ctype = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
    return multipart({}, {field: ("w5c-vouchers.xlsx", ctype, data)})
