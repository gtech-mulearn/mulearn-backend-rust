#!/usr/bin/env python3
"""Mints test access tokens shaped exactly like the authserver's (utils/views.py generate_jwt).

    python3 tools/mint_token.py <user_id> <muid> [--expired] [--refresh] [--bad-signature]

Payload: {id, muid, roles: [], expiry: "YYYY-MM-DD HH:MM:SS+00:00", tokenType, iat}, HS256-signed
with SECRET_KEY from mulearnbackend/.env (or $SECRET_KEY). Standard library only. Prints the
token; never prints the key. For the local parity harness and benchmark only.
"""

from __future__ import annotations

import argparse
import base64
import datetime as dt
import hashlib
import hmac
import json
import os
from pathlib import Path


def secret_key() -> str:
    if os.environ.get("SECRET_KEY"):
        return os.environ["SECRET_KEY"]
    env = Path(__file__).resolve().parents[2] / "mulearnbackend" / ".env"
    for line in env.read_text().splitlines():
        if line.startswith("SECRET_KEY="):
            return line.split("=", 1)[1].strip().strip("'\"")
    raise SystemExit("SECRET_KEY not found")


def b64(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def mint(user_id: str, muid: str, *, expired=False, refresh=False, bad_signature=False, key=None) -> str:
    now = dt.datetime.now(dt.timezone.utc).replace(microsecond=0)
    expiry = now + (dt.timedelta(minutes=-5) if expired else dt.timedelta(days=1))
    payload = {"id": user_id, "muid": muid, "roles": [], "expiry": str(expiry),
               "tokenType": "refresh" if refresh else "access", "iat": int(now.timestamp())}
    head = b64(json.dumps({"alg": "HS256", "typ": "JWT"}, separators=(",", ":")).encode())
    body = b64(json.dumps(payload, separators=(",", ":")).encode())
    signing_key = (key or secret_key()) + ("-wrong" if bad_signature else "")
    sig = b64(hmac.new(signing_key.encode(), f"{head}.{body}".encode(), hashlib.sha256).digest())
    return f"{head}.{body}.{sig}"


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("user_id")
    p.add_argument("muid")
    p.add_argument("--expired", action="store_true")
    p.add_argument("--refresh", action="store_true")
    p.add_argument("--bad-signature", action="store_true")
    a = p.parse_args()
    print(mint(a.user_id, a.muid, expired=a.expired, refresh=a.refresh, bad_signature=a.bad_signature))
