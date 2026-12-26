#!/usr/bin/env python3
"""A local SMTP sink for the end-to-end run: every mail the worker sends is kept as a file, none leaves.

    tools/e2e_smtp.py --listen 127.0.0.1:2525 --dir /path/to/mails

Speaks the plain SMTP that lettre uses without TLS (EHLO/HELO, MAIL, RCPT, DATA, RSET, NOOP, QUIT); the
worker runs with EMAIL_HOST=127.0.0.1, EMAIL_PORT=2525 and both TLS settings False. Each message is
written as <n>.eml with its envelope recipients in an X-Envelope-To header, so a test can find the code
mailed to an address with `latest_for`.
"""

from __future__ import annotations

import argparse
import email
import email.policy
import socketserver
import threading
from pathlib import Path


def latest_for(folder: Path, address: str) -> email.message.EmailMessage | None:
    """The newest mail whose envelope included `address` (case-insensitive), or None."""
    want = address.strip().lower()
    for path in sorted(folder.glob("*.eml"), key=lambda p: int(p.stem), reverse=True):
        msg = email.message_from_bytes(path.read_bytes(), policy=email.policy.default)
        if want in [r.strip().lower() for r in str(msg.get("X-Envelope-To", "")).split(",")]:
            return msg
    return None


class Sink(socketserver.StreamRequestHandler):
    folder: Path = Path(".")
    lock = threading.Lock()

    def reply(self, line: str) -> None:
        self.wfile.write(line.encode() + b"\r\n")

    def handle(self) -> None:
        self.reply("220 e2e-smtp ready")
        rcpts: list[str] = []
        while line := self.rfile.readline():
            cmd = line.decode("utf-8", "replace").strip()
            verb = cmd.split(" ", 1)[0].upper()
            if verb == "EHLO":
                self.wfile.write(b"250-e2e-smtp\r\n250-8BITMIME\r\n250 SMTPUTF8\r\n")
            elif verb in ("HELO", "NOOP"):
                self.reply("250 ok")
            elif verb == "MAIL":
                rcpts = []
                self.reply("250 ok")
            elif verb == "RCPT":
                rcpts.append(cmd.split(":", 1)[1].split(">")[0].strip(" <"))
                self.reply("250 ok")
            elif verb == "RSET":
                rcpts = []
                self.reply("250 ok")
            elif verb == "DATA":
                self.reply("354 end with <CRLF>.<CRLF>")
                self.store(rcpts, self.read_data())
                self.reply("250 stored")
            elif verb == "QUIT":
                self.reply("221 bye")
                return
            else:
                self.reply("502 not implemented")

    def read_data(self) -> bytes:
        lines = []
        while (line := self.rfile.readline()) not in (b".\r\n", b".\n", b""):
            lines.append(line[1:] if line.startswith(b"..") else line)  # dot-unstuffing (RFC 5321 4.5.2)
        return b"".join(lines)

    def store(self, rcpts: list[str], data: bytes) -> None:
        with self.lock:
            n = 1 + max((int(p.stem) for p in self.folder.glob("*.eml")), default=0)
            (self.folder / f"{n}.eml").write_bytes(f"X-Envelope-To: {', '.join(rcpts)}\r\n".encode() + data)


def serve(listen: str, folder: Path) -> socketserver.ThreadingTCPServer:
    host, port = listen.rsplit(":", 1)
    if host not in ("127.0.0.1", "localhost"):
        raise SystemExit("the sink listens on 127.0.0.1 only")
    folder.mkdir(parents=True, exist_ok=True)
    socketserver.ThreadingTCPServer.allow_reuse_address = True
    return socketserver.ThreadingTCPServer((host, int(port)), type("BoundSink", (Sink,), {"folder": folder}))


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--listen", default="127.0.0.1:2525")
    ap.add_argument("--dir", required=True, type=Path)
    a = ap.parse_args()
    server = serve(a.listen, a.dir)
    print(f"smtp sink on {a.listen}, mails in {a.dir}", flush=True)
    server.serve_forever()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
