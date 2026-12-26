"""The fake authserver and Discord webhook the parity servers call (127.0.0.1:8199): the login proxies'
answers, signup's token calls and each server's webhook messages; the two partners of wave 5's integrations,
KKEM under `/kkem/` and QSeverse under `/qs/` (`kkem_answer`, `qseverse_answer`); and wave 5's media worker under
`/media-worker/` (`UpstreamHandler.media_put`, `verify_grants`)."""

from __future__ import annotations

import hashlib
import http.server
import json
import os
import subprocess
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

UPSTREAM_PORT = 8199
# The key of the authserver's internal routes in parity runs (scripts/parity_run.sh sets it for both servers);
# never the real one.
PROTECTION_KEY = "parity-protection-key"
# The partners' test keys: KKEM's is written into the copies' DWMS row by the wave 5 setup, QSeverse's is given to
# both servers by scripts/parity_run.sh. Never the real ones.
KKEM_KEY = "parity-kkem-key"
QSEVERSE_KEY = "parity-qseverse-key"
# Every partner call, in order: {side, method, path (with its query), auth, ctype, body, at (time.monotonic())}.
# `side` is "dj" for Django (python-requests names itself in User-Agent) and "rs" for Rust (whose client sends
# none). The answers depend only on the request, so both servers get the same answer to the same request.
PARTNER_CALLS: list[dict] = []
PARTNER_LOCK = threading.Lock()
SEEKER = "Parity Seeker"

# The media worker fake (ADR 0015's worker, wave 5 media): every upload it was sent, oldest first, as {side, upload_id,
# status (its answer), grant (`verify_grants`' reading), ctype, size, sha (of the bytes)}. MEDIA_CALLBACK maps a side
# to its server's origin, for the `complete/` report (the media areas' setup fills it).
MEDIA_PUTS: list[dict] = []
MEDIA_CALLBACK: dict[str, str] = {}
VENV = Path(os.environ.get("DJANGO_VENV", Path.home() / ".cache/mulearn-rs/django-dev-venv"))
VERIFY = r"""
import base64, json, sys
from Crypto.Cipher import AES
from Crypto.Hash import SHA256
from Crypto.PublicKey import ECC
from Crypto.Signature import DSS
job = json.load(sys.stdin)
key = ECC.import_key(open(job["public_key"]).read())
aes = SHA256.new(b"media-grant-key-v1:" + job["secret"].encode()).digest()
def b64(s):
    return base64.urlsafe_b64decode(s + "=" * (-len(s) % 4))
out = []
for token in job["tokens"]:
    try:
        head, body, sig = token.split(".")
        DSS.new(key, "fips-186-3").verify(SHA256.new(f"{head}.{body}".encode()), b64(sig))
        claims = json.loads(b64(body))
        raw = b64(claims["storage_key_enc"])
        cipher = AES.new(aes, AES.MODE_GCM, nonce=raw[:12], mac_len=16)
        cipher.update(claims["jti"].encode())
        stored = cipher.decrypt_and_verify(raw[12:-16], raw[-16:]).decode()
        out.append({"header": b64(head).decode(), "claims": claims, "order": list(claims), "storage_key": stored})
    except Exception as e:
        out.append({"error": type(e).__name__})
json.dump(out, sys.stdout)
"""


def verify_grants(tokens: list) -> list[dict]:
    """Each grant read as the worker's `verifyGrant` does, in the Django baseline's venv (pycryptodome): the ES256
    signature under the run's public key (PARITY_MEDIA_PUBLIC_KEY), then `storage_key_enc` decrypted with the
    service secret and the upload id. Each is {header (its JSON text), claims, order (the claims' key order),
    storage_key} or {error}."""
    job = {"public_key": os.environ.get("PARITY_MEDIA_PUBLIC_KEY", ""),
           "secret": os.environ.get("MEDIA_SERVICE_SECRET", ""), "tokens": [str(t) for t in tokens]}
    out = subprocess.run([str(VENV / "bin" / "python"), "-I", "-c", VERIFY], input=json.dumps(job),
                         capture_output=True, text=True)
    return json.loads(out.stdout) if out.returncode == 0 else [{"error": "verifier failed"} for _ in tokens]


def grant_ok(got: dict, now: float) -> bool:
    """A verified grant the worker takes: ES256 with the run's key id, from the API to the worker, unexpired."""
    claims = got.get("claims") or {}
    header = json.loads(got.get("header") or "{}")
    return ("error" not in got and header.get("alg") == "ES256" and header.get("kid") == os.environ.get(
        "MEDIA_GRANT_KEY_ID") and claims.get("iss") == "mulearn-api" and claims.get("aud") == "media-worker"
        and isinstance(claims.get("exp"), int) and claims["exp"] > now)


def image_type(raw: bytes) -> str | None:
    """The image types the worker takes, by their first bytes."""
    if raw.startswith(b"\xff\xd8\xff"):
        return "image/jpeg"
    if raw.startswith(b"\x89PNG\r\n\x1a\n"):
        return "image/png"
    return "image/webp" if raw[:4] == b"RIFF" and raw[8:12] == b"WEBP" else None


def report_stored(side: str, upload_id: str, claims: dict, stored: str, raw: bytes) -> int:
    """The worker's `complete/` call to the server that sent the upload: its status (0 when unreachable)."""
    report = {"media_id": claims["media_id"], "storage_key": stored, "mime_type": "image/webp",
              "size_bytes": len(raw), "width": 120, "height": 40, "etag": "parity-etag"}
    url = f"{MEDIA_CALLBACK.get(side, '')}/api/v1/media/internal/uploads/{upload_id}/complete/"
    req = urllib.request.Request(url, data=json.dumps(report).encode(), method="POST", headers={
        "Content-Type": "application/json", "X-Media-Service-Key": os.environ.get("MEDIA_SERVICE_SECRET", "")})
    try:
        with urllib.request.urlopen(req, timeout=30) as res:
            return res.status
    except urllib.error.HTTPError as e:
        return e.code
    except (urllib.error.URLError, ValueError, OSError):
        return 0


def kkem_answer(path: str, raw: bytes) -> tuple[int, object]:
    """KKEM's answer to `update/muLearnId` or `jobseeker-details`, by the first two digits of the jsid the body
    names: update 91 refused, 92 not JSON, 93 no `request_status`, else accepted; details 91 refused with no
    message, 92 not JSON, 93 no `request_status`, 94 refused with a message, 95 no `data`, 96 `data` null, 97
    refused with a list of messages, 98 a 500 that still holds data, else the jobseeker (echoing the body it got).
    A body that is not JSON (a jsid with leading zeros, as Django writes it) is refused with a message."""
    try:
        parsed = json.loads(raw)
    except ValueError:
        return 400, {"request_status": False, "msg": "KKEM could not read the body"}
    update = path.endswith("/update/muLearnId")
    jsid = parsed.get("jsid" if update else "job_seeker_id") if isinstance(parsed, dict) else None
    code = str(jsid)[:2] if isinstance(jsid, int) and not isinstance(jsid, bool) else ""
    if code == "92":
        return 200, b"<html>gateway</html>"
    if update:
        return 200, {"91": {"request_status": False, "msg": "No such jobseeker"}, "93": {"status": "ok"}}.get(
            code, {"request_status": True})
    data = {"job_seeker_id": jsid, "name": f"{SEEKER} {jsid}", "asked": raw.decode(errors="replace")}
    answers = {"91": {"request_status": False}, "93": {"response": {"data": data}},
               "94": {"response": {"request_status": False, "msg": "No such jobseeker"}},
               "95": {"response": {"request_status": True}}, "96": {"request_status": True, "data": None},
               "97": {"request_status": 0, "msg": ["First KKEM message", "Second KKEM message"]}}
    if code == "98":
        return 500, {"request_status": True, "data": data}
    return 200, answers.get(code, {"response": {"request_status": True, "data": data}})


def qseverse_answer(method: str, path: str, query: dict, raw: bytes) -> tuple[int, object]:
    """QSeverse's answer: the connected users, a DID search (two DIDs of the value, an empty one and a user without
    one), the credential templates, and an issue that echoes the payload it got without its key (template ids
    ending in `-down` get a 500, in `-html` a page that is not JSON)."""
    if method == "GET" and path == "/qs/api/app/connected-users":
        return 200, [{"did": "did:parity:all", "name": "Parity Someone", "email": "someone@parity.example"}]
    if method == "GET" and path == "/qs/api/app/connected-users/search":
        v = query.get("value", "")
        return 200, {"matching_users": [{"did": f"did:parity:{v}:1"}, {"did": ""}, {"did": f"did:parity:{v}:2"},
                                        {"name": "no did"}]}
    if method == "GET" and path == "/qs/api/user/credentials":
        return 200, {"credentials": [{"id": "parity-c1", "name": "Parity Badge", "template_type": "badge"}]}
    if method == "POST" and path == "/qs/api/issue_vc_app":
        try:
            payload = json.loads(raw)
        except ValueError:
            return 400, {"detail": "not JSON"}
        template = str(payload.get("template_id", "")) if isinstance(payload, dict) else ""
        if template.endswith("-down"):
            return 500, {"detail": "down"}
        if template.endswith("-html"):
            return 200, b"<html>maintenance</html>"
        key_ok = isinstance(payload, dict) and payload.pop("api_key", None) == QSEVERSE_KEY
        return 200, {"message": "issued", "key_ok": key_ok, "received": payload}
    return 404, {"detail": "not found"}


class Upstream(http.server.ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self) -> None:
        super().__init__(("127.0.0.1", UPSTREAM_PORT), UpstreamHandler)
        self.hooks: dict[str, list[str]] = {"dj": [], "rs": []}
        self.lock = threading.Lock()
        self.refuse_tokens = False

    def take_hooks(self) -> dict[str, list[str]]:
        with self.lock:
            out = {k: sorted(v) for k, v in self.hooks.items()}
            for v in self.hooks.values():
                v.clear()
        return out


class UpstreamHandler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_a) -> None:
        pass

    def reply(self, status: int, body: object, ctype: str = "application/json") -> None:
        raw = body if isinstance(body, bytes) else json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def body(self, raw: bytes):
        """The JSON body, or a form's fields (signup's token calls send forms, as Django's helpers do)."""
        if (self.headers.get("Content-Type") or "").startswith("application/x-www-form-urlencoded"):
            return dict(urllib.parse.parse_qsl(raw.decode(), keep_blank_values=True))
        try:
            return json.loads(raw or b"null")
        except ValueError:
            return None

    def tokens(self, who: str) -> None:
        self.reply(200, {"hasError": False, "statusCode": 200, "message": {"general": []},
                         "response": {"accessToken": f"access-{who}", "refreshToken": f"refresh-{who}"}})

    def refuse(self, status: int, text: str) -> None:
        self.reply(status, {"hasError": True, "statusCode": status, "message": {"general": [text]}, "response": {}})

    def signup_call(self, path: str, body) -> bool:
        """The authserver calls of `POST register/`: a login by muid (any muid of a new account gets
        tokens), tokens by user id, and the Google session. The last two need PROTECTED_API_KEY. A Google
        session is the JSON of its profile, or `expired`; a profile with `refuse_tokens` makes the next
        tokens-by-id call refuse, so both servers' undo can be compared."""
        keyed = self.headers.get("protectionKey") == PROTECTION_KEY
        if path.startswith("/api/v1/auth/token-verification/"):
            if not keyed:
                self.refuse(403, "Invalid protection key")
            elif self.server.refuse_tokens:
                self.server.refuse_tokens = False
                self.refuse(503, "Token service down")
            else:
                self.tokens("google")
            return True
        if path == "/api/v1/auth/google/verify-temp-token/":
            temp = (body or {}).get("tempToken", "") if isinstance(body, dict) else ""
            if not keyed:
                self.refuse(403, "Invalid protection key")
                return True
            try:
                profile = json.loads(temp)
            except ValueError:
                profile = None
            if not isinstance(profile, dict):
                self.refuse(400, "Google session expired")
                return True
            self.server.refuse_tokens = bool(profile.pop("refuse_tokens", False))
            self.reply(200, {"hasError": False, "statusCode": 200, "message": {"general": []}, "response": profile})
            return True
        who = body.get("emailOrMuid", "") if isinstance(body, dict) else ""
        if path == "/api/v1/auth/user-authentication/" and who.endswith("@mulearn"):
            self.tokens(who.removesuffix("@mulearn"))
            return True
        return False

    def partner_call(self, raw: bytes) -> bool:
        """A call to the KKEM or QSeverse fake: recorded in PARTNER_CALLS and answered (a wrong key is a 401)."""
        path, _, query = self.path.partition("?")
        kkem = path.startswith("/kkem/")
        if not (kkem or path.startswith("/qs/")):
            return False
        auth = self.headers.get("Authorization")
        side = "dj" if (self.headers.get("User-Agent") or "").startswith("python-requests") else "rs"
        with PARTNER_LOCK:
            PARTNER_CALLS.append({"side": side, "method": self.command, "path": self.path, "auth": auth,
                                  "ctype": self.headers.get("Content-Type"), "body": raw.decode(errors="replace"),
                                  "at": time.monotonic()})
        if auth != (f"Bearer {KKEM_KEY}" if kkem else f"ApiKey {QSEVERSE_KEY}"):
            status, answer = 401, {"request_status": False, "msg": "bad key"} if kkem else {"detail": "bad key"}
        elif kkem:
            status, answer = kkem_answer(path.removeprefix("/kkem"), raw)
        else:
            status, answer = qseverse_answer(self.command, path, dict(urllib.parse.parse_qsl(query)), raw)
        self.reply(status, answer, "text/html" if isinstance(answer, bytes) else "application/json")
        return True

    def media_put(self, raw: bytes) -> bool:
        """An upload to the media worker fake, answered as the worker does: 401 for a grant it does not take, 403
        for another upload's grant, 413 past the grant's size, 415 for bytes that are not a JPEG, PNG or WebP image;
        else it reports the upload stored to the sender and answers 200 (409 when the server refused the report).
        Recorded in MEDIA_PUTS."""
        path = self.path.split("?")[0]
        if not path.startswith("/media-worker/v1/uploads/"):
            return False
        upload_id, now = path.rsplit("/", 1)[1], time.time()
        side = "dj" if (self.headers.get("User-Agent") or "").startswith("python-requests") else "rs"
        auth = self.headers.get("Authorization") or ""
        got = verify_grants([auth.removeprefix("Bearer ")])[0] if auth.startswith("Bearer ") else {"error": "none"}
        claims = got.get("claims") or {}
        if not grant_ok(got, now):
            status, answer = 401, {"error": "unauthorized", "code": "unauthorized"}
        elif claims.get("jti") != upload_id:
            status, answer = 403, {"error": "wrong_upload", "code": "wrong_upload"}
        elif len(raw) > claims.get("max_bytes", 0):
            status, answer = 413, {"error": "too_large", "code": "too_large"}
        elif image_type(raw) is None:
            status, answer = 415, {"error": "unsupported_type", "code": "unsupported_type"}
        else:
            done = report_stored(side, upload_id, claims, got["storage_key"], raw)
            if 400 <= done < 500:
                status, answer = 409, {"error": "upload_not_accepted", "code": "upload_not_accepted"}
            elif not 200 <= done < 300:
                status, answer = 502, {"error": "backend_unavailable", "code": "backend_unavailable"}
            else:
                status, answer = 200, {"media_id": claims["media_id"], "width": 120, "height": 40, "url":
                                       f"{os.environ.get('MEDIA_PUBLIC_BASE_URL', '')}/v1/media/{claims['media_id']}"}
        with PARTNER_LOCK:
            MEDIA_PUTS.append({"side": side, "upload_id": upload_id, "status": status, "grant": got,
                               "ctype": self.headers.get("Content-Type"), "size": len(raw),
                               "sha": hashlib.sha256(raw).hexdigest()[:16]})
        self.reply(status, answer)
        return True

    def do_PUT(self) -> None:  # noqa: N802
        """Only the media worker fake answers PUT."""
        raw = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        if not self.media_put(raw):
            self.send_error(501, f"Unsupported method ({self.command!r})")

    def do_GET(self) -> None:  # noqa: N802
        """Only the QSeverse fake answers GET; any other path keeps the 501 the server gave before it had GET."""
        if not self.partner_call(b""):
            self.send_error(501, f"Unsupported method ({self.command!r})")

    def do_POST(self) -> None:  # noqa: N802
        raw = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        if self.partner_call(raw):
            return
        body = self.body(raw)
        path = self.path.split("?")[0]
        if self.signup_call(path, body):
            return
        if path.startswith("/webhook/"):
            with self.server.lock:
                self.server.hooks[path.rsplit("/", 1)[1]].append((body or {}).get("content", ""))
            self.send_response(204)
            self.end_headers()
            return
        if path == "/api/v1/auth/user-authentication/":
            who = (body or {}).get("emailOrMuid") if isinstance(body, dict) else None
            if who == "ok@mulearn.test":
                return self.reply(200, {"hasError": False, "statusCode": 200, "message": {"general": ["Login successful"]},
                                        "response": {"accessToken": "access-t", "refreshToken": "refresh-t", "forwarded": body}})
            if who == "html@mulearn.test":
                return self.reply(502, b"<html>bad gateway</html>", "text/html")
            if who == "list@mulearn.test":
                return self.reply(200, [1, 2])
            if who == "plain@mulearn.test":
                return self.reply(401, {"hasError": True})
            return self.reply(400, {"hasError": True, "statusCode": 400, "message": {"general": ["Invalid credentials"]}})
        if path in ("/api/v1/auth/google-mobile/", "/api/v1/auth/apple-mobile/", "/api/v1/auth/get-access-token/"):
            return self.reply(200, {"hasError": False, "statusCode": 200, "message": {"general": []},
                                    "response": {"forwarded": body}})
        self.reply(404, {"detail": "not found"})
