"""The fake authserver and Discord webhook the parity servers call (127.0.0.1:8199): the login proxies'
answers, signup's token calls and each server's webhook messages; and the two partners of wave 5's integrations,
KKEM under `/kkem/` and QSeverse under `/qs/` (`kkem_answer`, `qseverse_answer`)."""

from __future__ import annotations

import http.server
import json
import threading
import time
import urllib.parse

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
