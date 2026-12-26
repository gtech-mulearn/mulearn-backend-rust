"""Local fakes for the queue-served jobs, so neither side reaches a real service.

- One HTTP server on 127.0.0.1:8199 for Discord, FCM (with its token endpoint) and a poster image.
  Each side has its own path prefix (`/dj/...`, `/rs/...`): Django's hard-coded Discord and FCM URLs
  are rewritten to it by the driver, Rust's come from MULEARN_RS_DISCORD_API, MULEARN_RS_FCM_BASE_URL
  and the service account's token_uri.
- One SMTP sink per side (no TLS, no AUTH advertised), each recording the messages it received.

Every call is recorded with its side, so the harness compares what the two sides sent. The tokens the
fakes answer to are test values chosen by the seed: `jp.<mode>.<id>` for Discord (mode `ok`, `ok204`,
`deny` (the guild join answers 403), `me401`), and device tokens starting `dead` (404 UNREGISTERED) or
`quota` (429 QUOTA_EXCEEDED) for FCM; every other device token is accepted.
"""

from __future__ import annotations

import email
import email.policy
import hashlib
import json
import socketserver
import struct
import threading
import zlib
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

HOST = "127.0.0.1"
HTTP_PORT = 8199
SMTP_PORTS = {"dj": 8197, "rs": 8198}
FCM_ERROR = "type.googleapis.com/google.firebase.fcm.v1.FcmError"


def png() -> bytes:
    """A 1x1 PNG (the poster image)."""
    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 1, 1, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(b"\x00\xff\x00\x00")) + chunk(b"IEND", b""))


class Calls:
    """What the fakes were sent, by side; thread-safe."""

    def __init__(self):
        self.lock = threading.Lock()
        self.http: list[dict] = []
        self.mail: list[dict] = []

    def add(self, kind: str, record: dict) -> None:
        with self.lock:
            getattr(self, kind).append(record)

    def take(self) -> tuple[list[dict], list[dict]]:
        """Everything recorded since the last take."""
        with self.lock:
            http, mail, self.http, self.mail = self.http, self.mail, [], []
        return http, mail


def discord(method: str, path: str, auth: str, body) -> tuple[int, object]:
    """Discord's answer: `/users/@me` names the account of the Bearer token, the guild join answers
    per the token's mode."""
    token = auth.split(" ", 1)[1] if auth.startswith("Bearer ") else (body or {}).get("access_token", "")
    parts = token.split(".")
    mode, ident = (parts[1], parts[2]) if len(parts) == 3 and parts[0] == "jp" else ("unknown", "")
    if method == "GET" and path == "/users/@me":
        if mode in ("me401", "unknown"):
            return 401, {"message": "401: Unauthorized", "code": 0}
        return 200, {"id": ident, "username": "jobparity"}
    if method == "PUT" and path.startswith("/guilds/") and "/members/" in path:
        if mode == "deny":
            return 403, {"message": "Missing Access", "code": 50001}
        return (204, None) if mode == "ok204" else (201, {"user": {"id": path.rsplit("/", 1)[1]}})
    return 404, {"message": "404: Not Found", "code": 0}


def fcm(path: str, body) -> tuple[int, object, str]:
    """FCM's answer and the call's kind (`token` calls are not compared: each side fetches its own)."""
    if path == "/token":
        return 200, {"access_token": "jobparity-access", "expires_in": 3600, "token_type": "Bearer"}, "token"
    message = (body or {}).get("message") or {}
    token = str(message.get("token", ""))
    if token.startswith("dead"):
        return 404, {"error": {"code": 404, "message": "Requested entity was not found.", "status": "NOT_FOUND",
                               "details": [{"@type": FCM_ERROR, "errorCode": "UNREGISTERED"}]}}, "send"
    if token.startswith("quota"):
        return 429, {"error": {"code": 429, "message": "Quota exceeded.", "status": "RESOURCE_EXHAUSTED",
                               "details": [{"@type": FCM_ERROR, "errorCode": "QUOTA_EXCEEDED"}]}}, "send"
    return 200, {"name": f"projects/jobparity/messages/{hashlib.sha1(token.encode()).hexdigest()[:12]}"}, "send"


def handler(calls: Calls):
    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):  # quiet
            pass

        def answer(self, method: str) -> None:
            length = int(self.headers.get("Content-Length") or 0)
            raw = self.rfile.read(length) if length else b""
            try:
                body = json.loads(raw) if raw and "json" in (self.headers.get("Content-Type") or "") else None
            except ValueError:
                body = None
            _, side, service, *rest = (self.path.split("?", 1)[0].split("/", 3) + ["", ""])[:4]
            path = "/" + "/".join(rest)
            auth = self.headers.get("Authorization") or ""
            kind, payload, ctype = service, b"", "application/json"
            if service == "discord":
                status, data = discord(method, path, auth, body)
            elif service == "fcm":
                status, data, kind = fcm(path, body)
                body = (body or {}).get("message") if kind == "send" else None
            elif service == "img":
                status, data, payload, ctype = 200, None, png(), "image/png"
            else:
                status, data = 404, {"error": "no such fake"}
            if data is not None:
                payload = json.dumps(data).encode()
            calls.add("http", {"side": side, "kind": kind, "method": method, "path": path,
                               "auth": auth if kind != "send" else auth.split(" ", 1)[0], "body": body,
                               "status": status})
            self.send_response(status)
            if status != 204:
                self.send_header("Content-Type", ctype)
                self.send_header("Content-Length", str(len(payload)))
            self.end_headers()
            if status != 204:
                self.wfile.write(payload)

        def do_GET(self):
            self.answer("GET")

        def do_POST(self):
            self.answer("POST")

        def do_PUT(self):
            self.answer("PUT")

    return Handler


def parse_mail(side: str, sender: str, rcpts: list[str], data: bytes) -> dict:
    """One received message as compared: envelope, headers, and each leaf part (a text body by its
    whitespace-normalised text, anything else by name, type, size and digest)."""
    msg = email.message_from_bytes(data, policy=email.policy.default)
    parts = []
    for part in msg.walk():
        if part.is_multipart():
            continue
        raw = part.get_payload(decode=True) or b""
        name = part.get_filename()
        leaf = {"type": part.get_content_type(), "filename": name}
        if part.get_content_maintype() == "text" and not name:
            leaf["text"] = " ".join(part.get_content().split())
        else:
            leaf.update(size=len(raw), sha=hashlib.sha256(raw).hexdigest()[:16])
        parts.append(leaf)
    return {"side": side, "from": sender, "rcpt": rcpts, "to": str(msg["To"]), "subject": str(msg["Subject"]),
            "parts": parts}


def smtp_handler(side: str, calls: Calls):
    class Sink(socketserver.StreamRequestHandler):
        def say(self, line: str) -> None:
            self.wfile.write((line + "\r\n").encode())

        def handle(self):
            self.say("220 jobparity ESMTP")
            sender, rcpts = "", []
            while line := self.rfile.readline():
                verb = line.decode(errors="replace").strip()
                upper = verb.upper()
                if upper.startswith("EHLO"):
                    self.wfile.write(b"250-jobparity\r\n250-8BITMIME\r\n250 SMTPUTF8\r\n")
                elif upper.startswith("HELO") or upper.startswith("NOOP"):
                    self.say("250 OK")
                elif upper.startswith("RSET"):
                    sender, rcpts = "", []
                    self.say("250 OK")
                elif upper.startswith("MAIL FROM:"):
                    sender, rcpts = verb[10:].split()[0].strip("<>"), []
                    self.say("250 OK")
                elif upper.startswith("RCPT TO:"):
                    rcpts.append(verb[8:].split()[0].strip("<>"))
                    self.say("250 OK")
                elif upper == "DATA":
                    self.say("354 end with <CRLF>.<CRLF>")
                    data = bytearray()
                    while (chunk := self.rfile.readline()) not in (b".\r\n", b".\n", b""):
                        data += chunk[1:] if chunk.startswith(b"..") else chunk
                    calls.add("mail", parse_mail(side, sender, rcpts, bytes(data)))
                    self.say("250 queued")
                elif upper == "QUIT":
                    self.say("221 bye")
                    return
                else:
                    self.say("502 not implemented")

    return Sink


class Server(ThreadingHTTPServer):
    allow_reuse_address = True
    daemon_threads = True


class SmtpServer(socketserver.ThreadingTCPServer):
    allow_reuse_address = True
    daemon_threads = True


@contextmanager
def running():
    """The fakes, up for the block; yields their `Calls`."""
    calls = Calls()
    servers = [Server((HOST, HTTP_PORT), handler(calls))]
    servers += [SmtpServer((HOST, port), smtp_handler(side, calls)) for side, port in SMTP_PORTS.items()]
    threads = [threading.Thread(target=s.serve_forever, daemon=True) for s in servers]
    for t in threads:
        t.start()
    try:
        yield calls
    finally:
        for s in servers:
            s.shutdown()
            s.server_close()
