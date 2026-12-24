"""The fake authserver and Discord webhook the parity servers call (127.0.0.1:8199): the login proxies'
answers, signup's token calls and each server's webhook messages."""

from __future__ import annotations

import http.server
import json
import threading
import urllib.parse

UPSTREAM_PORT = 8199
# The key of the authserver's internal routes in parity runs (scripts/parity_run.sh sets it for both servers);
# never the real one.
PROTECTION_KEY = "parity-protection-key"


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

    def do_POST(self) -> None:  # noqa: N802
        raw = self.rfile.read(int(self.headers.get("Content-Length") or 0))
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
