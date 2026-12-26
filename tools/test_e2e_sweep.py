#!/usr/bin/env python3
"""Tests for tools/e2e_sweep.py: python3 -m unittest tools/test_e2e_sweep.py"""

from __future__ import annotations

import doctest
import json
import os
import sys
import threading
import unittest
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import e2e_sweep as sw  # noqa: E402


def load_tests(loader, tests, ignore):
    tests.addTests(doctest.DocTestSuite(sw))
    return tests


class Fake(BaseHTTPRequestHandler):
    """An API that lists ids, needs a token for /private/, and expires the first token it sees once."""

    seen: list[tuple[str, str, str]] = []
    expired: set[str] = set()

    def _answer(self):
        length = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(length).decode() if length else ""
        auth = self.headers.get("Authorization", "")
        Fake.seen.append((self.command, self.path, auth))
        if self.path == "/api/v1/auth/user-authentication/":
            form = urllib.parse.parse_qs(body)
            token = f"tok-{form['emailOrMuid'][0]}-{len(Fake.seen)}"
            return self._json(200, {"response": {"accessToken": token}})
        if self.path.startswith("/private/"):
            if not auth:
                return self._json(401, {"message": {"general": ["Authentication required"]}})
            if auth not in Fake.expired:
                Fake.expired.add(auth)
                if len(Fake.expired) == 1:
                    return self._json(401, {"message": {"general": ["Token expired"]}})
        if self.path == "/things/":
            return self._json(200, {"response": {"data": [{"id": "t1"}, {"id": "t2"}]}})
        if self.path == "/mine/":
            return self._json(200, {"response": [{"id": "signed-in" if auth else "public"}]})
        if self.path == "/boom/":
            return self._json(500, {"message": {"general": ["x@y.org broke"]}})
        return self._json(200 if self.command != "POST" or body == "{}" else 400, {"response": {}})

    def _json(self, status, obj):
        raw = json.dumps(obj).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    do_GET = do_POST = do_PATCH = do_PUT = do_DELETE = _answer

    def log_message(self, *args):
        pass


class SweepTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = ThreadingHTTPServer(("127.0.0.1", 0), Fake)
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()
        cls.base = f"http://127.0.0.1:{cls.server.server_address[1]}"

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()

    def setUp(self):
        Fake.seen.clear()
        Fake.expired.clear()

    def run_sweep(self, ops):
        rows: list[dict] = []
        personas = {"anonymous": None, "admin": lambda: sw.login(self.base, "admin@x", "pw")}
        sw.sweep(ops, self.base, personas, rows)
        return rows

    def test_passes_run_in_order_and_real_ids_come_from_earlier_reads(self):
        ops = [("DELETE", "/api/v1/dashboard/profile/"), ("DELETE", "/things/<str:pk>/"),
               ("PATCH", "/things/<str:pk>/"), ("GET", "/things/<str:pk>/"), ("GET", "/things/")]
        rows = self.run_sweep(ops)
        phases = [r["phase"] for r in rows]
        order = ["read", "write", "delete", "self-delete"]
        self.assertEqual(phases, sorted(phases, key=order.index))
        self.assertEqual(list(dict.fromkeys(phases)), order)
        sent = [(m, p) for m, p, _ in Fake.seen if not p.startswith("/api/v1/auth/")]
        # the read of the detail page comes before the list read in census order, so it gets a dummy id;
        # the edit and the delete come after it and get the listed id
        self.assertIn(("GET", f"/things/{sw.DUMMY_UUID}/"), sent)
        self.assertIn(("PATCH", "/things/t1/"), sent)
        self.assertIn(("DELETE", "/things/t1/"), sent)
        self.assertEqual(sent[-1], ("DELETE", "/api/v1/dashboard/profile/"))
        detail = [r for r in rows if r["method"] == "PATCH" and r["persona"] == "admin"][0]
        self.assertTrue(detail["real_id"])
        listing = [r for r in rows if r["path"] == "/things/" and r["persona"] == "admin"][0]
        self.assertFalse(listing["real_id"])

    def test_any_personas_list_gives_ids_and_the_first_kept(self):
        rows: list[dict] = []
        sw.sweep([("GET", "/things/"), ("PATCH", "/things/<str:pk>/")], self.base, {"anonymous": None}, rows)
        self.assertIn(("PATCH", "/things/t1/", ""), Fake.seen)

    def test_the_first_persona_whose_list_gives_ids_keeps_them(self):
        self.run_sweep([("GET", "/mine/"), ("DELETE", "/mine/<str:pk>/")])
        deletes = [p for m, p, _ in Fake.seen if m == "DELETE"]
        self.assertEqual(deletes, ["/mine/public/", "/mine/public/"])

    def test_a_read_that_needs_a_query_gets_one(self):
        rows: list[dict] = []
        sw.sweep([("GET", "/api/v1/register/location/"), ("POST", "/api/v1/register/location/")], self.base,
                 {"anonymous": None}, rows)
        self.assertIn(("GET", "/api/v1/register/location/?q=ko", ""), Fake.seen)
        self.assertIn(("POST", "/api/v1/register/location/", ""), Fake.seen)

    def test_an_expired_token_is_renewed_once_and_the_request_retried(self):
        rows = self.run_sweep([("GET", "/private/a/")])
        admin = [r for r in rows if r["persona"] == "admin"][0]
        self.assertEqual(admin["status"], 200)
        logins = [p for _, p, _ in Fake.seen if p.startswith("/api/v1/auth/")]
        self.assertEqual(len(logins), 2)
        anon = [r for r in rows if r["persona"] == "anonymous"][0]
        self.assertEqual((anon["status"], anon["verdict"]), (401, "denied"))

    def test_rows_carry_verdicts_and_masked_messages(self):
        rows = self.run_sweep([("GET", "/boom/")])
        self.assertEqual({(r["verdict"], r["message"]) for r in rows}, {("server-error", "<email> broke")})
        self.assertTrue(all(r["ms"] >= 0 for r in rows))

    def test_no_answer_is_status_zero(self):
        status, body, _ = sw.send("http://127.0.0.1:9", "GET", "/x/", None)
        self.assertEqual((status, body), (0, None))

    def test_operations_lists_every_method_of_every_route(self):
        census = {"routes": [{"path": "^api/a/$", "methods": ["get", "post"]}, {"path": "api/b/<int:id>/", "methods": ["delete"]}]}
        self.assertEqual(sw.operations(census), [("GET", "/api/a/"), ("POST", "/api/a/"), ("DELETE", "/api/b/<int:id>/")])


if __name__ == "__main__":
    unittest.main()
