#!/usr/bin/env python3
"""Tests for tools/e2e_gateway.py and tools/e2e_smtp.py: python3 -m unittest tools/test_e2e_stack.py"""

from __future__ import annotations

import doctest
import http.client
import json
import os
import smtplib
import sys
import tempfile
import threading
import unittest
from email.message import EmailMessage
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import e2e_gateway as gw  # noqa: E402
import e2e_smtp as smtp  # noqa: E402


def load_tests(loader, tests, ignore):
    tests.addTests(doctest.DocTestSuite(gw))
    return tests


class Echo(BaseHTTPRequestHandler):
    """An upstream that answers with what it received, and its own name."""

    protocol_version = "HTTP/1.1"
    name = ""

    def answer(self):
        body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        data = json.dumps({"name": self.name, "method": self.command, "path": self.path, "body": body.decode(),
                           "xff": self.headers.get("X-Forwarded-For"), "auth": self.headers.get("Authorization")}).encode()
        self.send_response(201)
        self.send_header("Content-Type", "application/json")
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    do_GET = do_POST = do_PATCH = answer

    def log_message(self, *a):
        pass


def start(server) -> int:
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server.server_address[1]


class GatewayTests(unittest.TestCase):
    def setUp(self):
        servers = [ThreadingHTTPServer(("127.0.0.1", 0), type(n, (Echo,), {"name": n})) for n in ("api", "auth")]
        api, auth = (f"http://127.0.0.1:{start(s)}" for s in servers)
        self.gw = gw.serve("127.0.0.1:0", api, auth)
        self.port = start(self.gw)
        for s in (*servers, self.gw):
            self.addCleanup(s.shutdown)
            self.addCleanup(s.server_close)

    def call(self, method, path, body=None, headers=None):
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=10)
        conn.request(method, path, body=body, headers=headers or {})
        resp = conn.getresponse()
        out = resp.status, dict(resp.getheaders()), json.loads(resp.read())
        conn.close()
        return out

    def test_auth_routes_reach_the_authserver_and_the_rest_the_api(self):
        self.assertEqual(self.call("POST", "/api/v1/auth/get-access-token/", b"{}")[2]["name"], "auth")
        self.assertEqual(self.call("POST", "/api/v1/auth/user-authentication/", b"{}")[2]["name"], "api")
        self.assertEqual(self.call("GET", "/api/v1/dashboard/profile/")[2]["name"], "api")

    def test_method_path_body_headers_and_status_pass_through(self):
        status, headers, got = self.call("PATCH", "/api/v1/x/?a=1", b'{"k": "v"}', {"Authorization": "Bearer t"})
        self.assertEqual(status, 201)
        self.assertEqual((got["method"], got["path"], got["body"], got["auth"]), ("PATCH", "/api/v1/x/?a=1", '{"k": "v"}', "Bearer t"))
        self.assertEqual(got["xff"], "127.0.0.1")
        self.assertEqual(headers["Access-Control-Allow-Origin"], "*")

    def test_only_loopback(self):
        with self.assertRaises(SystemExit):
            gw.serve("0.0.0.0:0", "http://a", "http://b")


class SmtpTests(unittest.TestCase):
    def test_mail_is_kept_and_found_by_recipient(self):
        folder = Path(tempfile.mkdtemp())
        server = smtp.serve("127.0.0.1:0", folder)
        port = start(server)
        self.addCleanup(server.shutdown)
        self.addCleanup(server.server_close)
        for to, code in (("Asha@Example.org", "111111"), ("ravi@example.org", "222222"), ("asha@example.org", "333333")):
            msg = EmailMessage()
            msg["From"], msg["To"], msg["Subject"] = "noreply@mulearn.test", to, "Your code"
            msg.set_content(f"Your code is {code}\n.\n..dots stay")
            with smtplib.SMTP("127.0.0.1", port, timeout=10) as client:
                client.send_message(msg)
        self.assertEqual(sorted(p.name for p in folder.glob("*.eml")), ["1.eml", "2.eml", "3.eml"])
        latest = smtp.latest_for(folder, "ASHA@example.org")
        self.assertIn("333333", latest.get_content())
        self.assertIn("\n.\n..dots stay", latest.get_content().replace("\r\n", "\n"))
        self.assertIn("222222", smtp.latest_for(folder, "ravi@example.org").get_content())
        self.assertIsNone(smtp.latest_for(folder, "nobody@example.org"))


if __name__ == "__main__":
    unittest.main()
