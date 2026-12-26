"""Tests for tools/loadtest.py: its pure helpers (doctests), CPU accounting, and one oha phase on a local server."""

from __future__ import annotations

import doctest
import http.server
import os
import threading
import unittest
from pathlib import Path

import loadtest

HERE = Path(__file__).resolve().parent


def load_tests(loader, tests, ignore):
    tests.addTests(doctest.DocTestSuite(loadtest))
    return tests


class Hello(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self):  # noqa: N802 (http.server's name)
        body = b"{}" if self.path.startswith("/ok") else b"no"
        self.send_response(200 if self.path.startswith("/ok") else 403)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


class CpuSeconds(unittest.TestCase):
    def test_counts_this_process_and_skips_missing_pids(self):
        sum(i * i for i in range(300_000))
        own = loadtest.cpu_seconds([str(os.getpid())])
        self.assertGreater(own, 0)
        self.assertEqual(loadtest.cpu_seconds(["999999999"]), 0)
        self.assertGreaterEqual(loadtest.cpu_seconds([str(os.getpid()), "999999999"]), own)


class MixOf(unittest.TestCase):
    def test_slow_or_failing_reads_are_left_out(self):
        ops = [{"name": "a", "path": "/a", "token": "t"}, {"name": "b", "path": "/b", "token": "t"},
               {"name": "c", "path": "/c", "token": "t"}]
        res = [{"name": "a", "ok_2xx": 1.0, "mean_ms": 5}, {"name": "b", "ok_2xx": 0.5, "mean_ms": 5},
               {"name": "c", "ok_2xx": 1.0, "mean_ms": 80}]
        self.assertEqual(loadtest.mix_of(ops, res, 50)[0], ["/a"])

    def test_public_only_mix_sends_no_token(self):
        urls, headers = loadtest.mix_of([{"name": "p", "path": "/p"}], [{"name": "p", "ok_2xx": 1.0, "mean_ms": 1}], 50)
        self.assertEqual((urls, headers), (["/p"], ["Origin: https://app.mulearn.org"]))


@unittest.skipUnless(Path(loadtest.OHA).exists(), "oha is not installed")
class OnePhase(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.httpd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Hello)
        threading.Thread(target=cls.httpd.serve_forever, daemon=True).start()
        cls.base = f"http://127.0.0.1:{cls.httpd.server_address[1]}"

    @classmethod
    def tearDownClass(cls):
        cls.httpd.shutdown()

    def test_measured_counts_statuses_cpu_and_rss_of_the_server(self):
        server = loadtest.Server([])  # no process: CPU and RSS stay 0
        res = loadtest.measured(server, [f"{self.base}/ok", f"{self.base}/no"], ["Origin: x"], 2, 0.5)
        self.assertGreater(res["requests"], 10)
        self.assertEqual(set(res["status"]), {"200", "403"})
        self.assertTrue(0 < res["ok_2xx"] < 1)
        self.assertEqual((res["concurrency"], res["seconds"], res["cpu_ms_per_req"], res["peak_rss_mib"]),
                         (2, 0.5, 0.0, 0.0))

    def test_server_cpu_is_charged_per_request(self):
        server = loadtest.Server([str(os.getpid())])  # this process serves the requests
        res = loadtest.measured(server, [f"{self.base}/ok"], [], 4, 1.0)
        self.assertGreater(res["cpu_ms_per_req"], 0)
        self.assertGreater(res["peak_rss_mib"], 0)


class Processes(unittest.TestCase):
    def test_find_leaves_out_pgrep_and_reads_rss(self):
        server = loadtest.Server.find("test_loadtest|unittest")
        self.assertIn(str(os.getpid()), server.pids)
        self.assertTrue(all(Path(f"/proc/{p}/comm").read_text().strip() != "pgrep" for p in server.pids))
        self.assertGreater(server.rss(), 0)
        self.assertEqual(loadtest.rss_mib(["999999999"]), 0)
        self.assertEqual(loadtest.Server.find("no-such-process-pattern-xyz").pids, [])


if __name__ == "__main__":
    unittest.main()
