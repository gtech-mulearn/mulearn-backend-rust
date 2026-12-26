"""Wave 5b helpers shared by the `kk` (KKEM) and `qs` (QSeverse) areas: the MARK, fixed ids, the user pickers, the
DWMS row's test values, KKEM's link data and the partner calls each area compares.

Every row a 5b integrations setup or request creates is marked: `W5I<seed>` at the start of achievement names and
link `dwms_id`s, `w5i<seed>-` at the start of credential template ids. Setup ids are uuid5 values of the seed, the
area and a name (namespace `mulearn-parity-w5i`), so both copies hold the same ids. Users who sign in come from
`people`: active learners (Student/Mulearner roles only, ASCII muids ending in `@mulearn`, which the fake
authserver gives tokens to), from offset 400 of the end of the id order, 12 per seed.

KKEM's secrets are the DWMS `integration` row. The setup writes test values into it, identically in both copies
(`TOKEN`, `PASSPHRASE`, and `BASE_URL`, the KKEM fake on 8199); the row's existing values are never read. Link
data is made with pycryptodome in the Django baseline's venv (`DJANGO_VENV`, as tools/run_django.sh), with the
scheme of `kkem_helper.decrypt_kkem_data` run backwards: a 16-byte salt, PBKDF2-HMAC-SHA256 (10,000 rounds,
32 bytes) of the passphrase, AES-256-ECB over the PKCS#7-padded query string, URL-safe base64.

The partner fakes (`upstream.kkem_answer`, `upstream.qseverse_answer`) record every call with the side that made
it; `calls` reads one side's calls as rows, so a request's row change is the calls it made.
"""

from __future__ import annotations

import hashlib
import json
import os
import subprocess
import uuid
from urllib.parse import urlencode
from pathlib import Path

from ..core import sql
from ..upstream import KKEM_KEY, PARTNER_CALLS, PARTNER_LOCK, QSEVERSE_KEY
from ..wave4.b_common import both, chain, forget, insert, nth  # noqa: F401  (re-exported)
from ..wave4.common import ACTIVE, LEARNER_ONLY, WHEN, adder, admin  # noqa: F401  (re-exported)
from ..wave4.d_common import burst, headed, hooks, quoted  # noqa: F401  (re-exported)

OFFSET = 400
PER_SEED = 12
NAME = "DWMS"  # IntegrationType.KKEM
TOKEN = KKEM_KEY
PASSPHRASE = "parity-kkem-passphrase"
BASE_URL = "http://127.0.0.1:8199/kkem"
ROUNDS = 10_000
VENV = Path(os.environ.get("DJANGO_VENV", Path.home() / ".cache" / "mulearn-rs" / "django-dev-venv"))
SEAL = r"""
import json, sys
from base64 import urlsafe_b64encode
from Crypto.Cipher import AES
from Crypto.Hash import SHA256
from Crypto.Protocol.KDF import PBKDF2
from Crypto.Util.Padding import pad
out = []
for s in json.load(sys.stdin):
    salt, plain = bytes.fromhex(s["salt"]), bytes.fromhex(s["plain"])
    key = PBKDF2(s["passphrase"], salt, dkLen=32, count=%d, hmac_hash_module=SHA256)
    data = plain if s["raw"] else pad(plain, AES.block_size)
    text = urlsafe_b64encode(salt + AES.new(key, AES.MODE_ECB).encrypt(data)).decode()
    out.append(text if s["padded"] else text.rstrip("="))
json.dump(out, sys.stdout)
""" % ROUNDS


def mark(seed: int) -> str:
    return f"W5I{seed}"


def slug(seed: int) -> str:
    return f"w5i{seed}-"


def fixed(seed: int, area: str, name: str) -> str:
    return str(uuid.uuid5(uuid.NAMESPACE_URL, f"mulearn-parity-w5i/{seed}/{area}/{name}"))


def client(seed: int, n: int) -> str:
    """The `n`-th client address of the seed: each request to a limited route comes from its own address."""
    return f"10.56.{seed}.{n}"


def members(db: str, seed: int) -> list[list[str]]:
    """Three users for KKEM's verified links (`kk` makes them members): active, ASCII muids ending in `@mulearn`,
    with approved and unapproved karma on tasks of IGs they are linked to: [id, muid]."""
    rows = sql(db, f"""SELECT u.id, u.muid FROM user u WHERE {ACTIVE} AND u.muid REGEXP '^[a-z0-9._-]+@mulearn$'
                         AND u.id IN (SELECT k.user_id FROM karma_activity_log k JOIN task_list t ON t.id = k.task_id
                                      WHERE t.ig_id IS NOT NULL AND EXISTS (SELECT 1 FROM user_ig_link l
                                            WHERE l.user_id = k.user_id AND l.ig_id = t.ig_id)
                                      GROUP BY k.user_id
                                      HAVING SUM(k.appraiser_approved = 0) > 0 AND SUM(k.appraiser_approved = 1) > 0)
                       ORDER BY u.id""")
    return [nth(rows, seed, 0), nth(rows, seed, 2), nth(rows, seed, 4)]


def people(db: str, seed: int, start: int, n: int) -> list[list[str]]:
    """Users `start` to `start + n` (at most 12) of the seed: active learners with ASCII muids ending in
    `@mulearn`, lowercase ASCII emails and ASCII names, none of `members`: [id, muid, email, full_name]."""
    skip = [m[0] for m in members(db, seed)]
    rows = sql(db, f"""SELECT u.id, u.muid, u.email, u.full_name FROM user u
                       WHERE {ACTIVE} AND {LEARNER_ONLY} AND u.muid REGEXP '^[a-z0-9._-]+@mulearn$'
                         AND u.email REGEXP '^[a-z0-9._+-]+@[a-z0-9.-]+$' AND u.full_name REGEXP '^[A-Za-z .]+$'
                         AND u.id NOT IN ({quoted(skip)})
                       ORDER BY u.id DESC LIMIT {n} OFFSET {OFFSET + PER_SEED * (seed - 1) + start}""")
    if len(rows) < n or start + n > PER_SEED:
        raise SystemExit(f"wave5i: only {len(rows)} users for seed {seed}")
    return rows


def dwms_id(db: str, seed: int) -> str:
    """The id of the copy's DWMS row (only its id is read), or the fixed id the setup inserts it with."""
    got = sql(db, "SELECT id FROM integration WHERE name = %s ORDER BY id", NAME)
    if len(got) > 1:
        raise SystemExit("wave5i: the parity copy has two DWMS rows")
    return got[0][0] if got else fixed(seed, "kk", "dwms")


def dwms_setup(args, row_id: str) -> None:
    """The DWMS row with the test values, in both copies: an existing row's values are overwritten, never read."""
    for db in (args.dj_db, args.rs_db):
        if sql(db, "SELECT COUNT(*) FROM integration WHERE id = %s", row_id)[0][0] == "1":
            sql(db, "UPDATE integration SET token = %s, auth_token = %s, base_url = %s WHERE id = %s",
                TOKEN, PASSPHRASE, BASE_URL, row_id)
        else:
            sql(db, f"""INSERT INTO integration (id, name, token, auth_token, base_url, created_at, updated_at)
                        VALUES (%s, %s, %s, %s, %s, '{WHEN}', '{WHEN}')""", row_id, NAME, TOKEN, PASSPHRASE, BASE_URL)


def query(pairs: list[tuple[str, str]]) -> str:
    """A query string as KKEM writes it (values with `@` percent-encoded, as `urlencode` does)."""
    return urlencode(pairs)


def seal(specs: list[dict]) -> list[str]:
    """KKEM links: each spec is {plain: str or bytes, salt name, passphrase (default PASSPHRASE), raw (no padding),
    padded (keep the base64 `=`)}; the salt is the first 16 bytes of the SHA-256 of its name."""
    rows = [{"plain": (s["plain"].encode() if isinstance(s["plain"], str) else s["plain"]).hex(),
             "salt": hashlib.sha256(s["salt"].encode()).digest()[:16].hex(),
             "passphrase": s.get("passphrase", PASSPHRASE), "raw": bool(s.get("raw")),
             "padded": bool(s.get("padded"))} for s in specs]
    out = subprocess.run([str(VENV / "bin" / "python"), "-I", "-c", SEAL], input=json.dumps(rows),
                         capture_output=True, text=True, check=True).stdout
    return json.loads(out)


def side(db: str, fx: dict) -> str:
    """The side whose copy `db` is ("dj" or "rs"), from the arguments the setup kept."""
    return "dj" if db == fx["args"].dj_db else "rs"


def calls(who: str, prefix: str) -> list[list[str]]:
    """One side's calls to a partner fake (`/kkem/` or `/qs/`) as rows: [method, path, key ok, content type,
    body]. A QSeverse body is its JSON with sorted keys and its `api_key` replaced by whether it is the test key
    (Django writes `json=` with spaces, Rust compact JSON: the same payload)."""
    with PARTNER_LOCK:
        mine = [c for c in PARTNER_CALLS if c["side"] == who and c["path"].startswith(prefix)]
    out = []
    for c in mine:
        body = c["body"] or "-"
        if prefix == "/qs/" and c["body"]:
            try:
                parsed = json.loads(c["body"])
                if isinstance(parsed, dict) and "api_key" in parsed:
                    parsed["api_key"] = parsed["api_key"] == QSEVERSE_KEY
                body = json.dumps(parsed, sort_keys=True)
            except ValueError:
                pass
        key = f"Bearer {KKEM_KEY}" if prefix == "/kkem/" else f"ApiKey {QSEVERSE_KEY}"
        out.append([c["method"], c["path"], str(c["auth"] == key), c["ctype"] or "-", body])
    return out


def added_calls(diffs: list[dict], check: str) -> tuple[list, list] | None:
    """(Django's, Rust's) calls a request made, when they differ; None when both made the same calls."""
    for d in diffs:
        if d["path"] == f"<rows:{check}>":
            return d["dj"]["added"], d["rs"]["added"]
    return None
