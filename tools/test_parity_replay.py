#!/usr/bin/env python3
"""Tests for the offline replay's write-back (tools/parity_replay.py --out):
python3 -m unittest tools/test_parity_replay.py"""

from __future__ import annotations

import doctest
import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import parity_replay  # noqa: E402


class Record(unittest.TestCase):
    def test_a_changed_verdict_is_written_and_marked(self):
        res = {"verdict": "REGRESSION", "why": [], "name": "p:get"}
        self.assertTrue(parity_replay.record(res, "INTENDED", ["W2-NTF-42: quiet_hours_enabled"]))
        self.assertEqual(res, {"verdict": "INTENDED", "why": ["W2-NTF-42: quiet_hours_enabled"], "name": "p:get",
                               "replayed": True})

    def test_an_unchanged_verdict_is_not_marked(self):
        res = {"verdict": "REGRESSION", "why": []}
        self.assertFalse(parity_replay.record(res, "REGRESSION", []))
        self.assertNotIn("replayed", res)

    def test_the_doctest(self):
        self.assertEqual(doctest.testmod(parity_replay).failed, 0)


if __name__ == "__main__":
    unittest.main()
