#!/usr/bin/env python3
"""Tests for the parity rules widened for the dev clone's real data (W1-B9, W1-B42, W1-B44, W1-B45):
python3 -m unittest tools/test_parity_rules.py

The rules read the database through `column`; these tests put a stub in its place, so they need no MySQL."""

from __future__ import annotations

import os
import sys
import unittest
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from paritylib.wave1 import rules, rules_cal  # noqa: E402


def res(body, status=200):
    return {"status": status, "json": {"response": body}}


def session(i, starts):
    return {"id": i, "starts_at": starts, "title": f"s{i}"}


class SessionsReordered(unittest.TestCase):
    def buckets(self, upcoming):
        return {"sessions": {"upcoming": upcoming, "ongoing": [], "completed": []}}

    def test_same_rows_ordered_by_start_then_id(self):
        dj = res(self.buckets([session("b", "2026-12-01"), session("a", "2026-12-01"), session("c", "2026-11-30")]))
        rs = res(self.buckets([session("c", "2026-11-30"), session("a", "2026-12-01"), session("b", "2026-12-01")]))
        self.assertTrue(rules_cal.sessions_reordered(dj, rs))

    def test_a_tie_out_of_id_order_is_refused(self):
        dj = res(self.buckets([session("a", "2026-12-01"), session("b", "2026-12-01")]))
        rs = res(self.buckets([session("b", "2026-12-01"), session("a", "2026-12-01")]))
        self.assertFalse(rules_cal.sessions_reordered(dj, rs))

    def test_a_missing_row_is_refused(self):
        dj = res(self.buckets([session("a", "2026-12-01"), session("b", "2026-12-02")]))
        rs = res(self.buckets([session("a", "2026-12-01")]))
        self.assertFalse(rules_cal.sessions_reordered(dj, rs))


class ExternalCard(unittest.TestCase):
    req = {"name": "external-user", "meta": {"user": "u1"}}
    diffs = [{"path": ".response.interest_groups[0]"}]

    def card(self, groups):
        return res({"interest_groups": [{"id": g, "name": g.upper()} for g in groups]})

    def judge(self, dj_groups, rs_groups, current, diffs=None):
        with mock.patch.object(rules, "column", return_value=current):
            return rules.r_b42_card(self.req, self.card(dj_groups), self.card(rs_groups), diffs or self.diffs, {})

    def test_current_groups_by_link_id_are_intended(self):
        got = self.judge(["old", "b", "a"], ["a", "b"], ["a", "b"])
        self.assertEqual(got, "current groups only (1 left out), by link id")

    def test_wrong_order_or_extra_group_is_not(self):
        self.assertIsNone(self.judge(["b", "a"], ["b", "a"], ["a", "b"]))
        self.assertIsNone(self.judge(["a", "b", "old"], ["a", "b", "old"], ["a", "b"]))

    def test_other_requests_and_other_fields_are_not(self):
        self.assertIsNone(self.judge(["a"], ["a"], ["a"], diffs=[{"path": ".response.karma"}]))
        with mock.patch.object(rules, "column", return_value=["a"]):
            other = dict(self.req, name="external-ig")
            self.assertIsNone(rules.r_b42_card(other, self.card(["a"]), self.card(["a"]), self.diffs, {}))


class CampusChecks(unittest.TestCase):
    def campus(self, execom, circles):
        return {"campus_details": {"execom": [{"id": i, "role": "r"} for i in execom]},
                "lc_details": [{"title": t} for t in circles]}

    def test_execom_by_link_id_and_circles_by_members_then_title(self):
        dj = self.campus(["l2", "l1"], ["b", "a"])
        rs = self.campus(["l1", "l2"], ["a", "b"])
        with mock.patch.object(rules, "column", side_effect=[["l1", "l2"], ["a", "b"]]):
            got = rules.campus_checks(dj, rs, "org1", {})
            self.assertTrue(got[".response.campus_details.execom"]())
            self.assertTrue(got[".response.lc_details"]())

    def test_circles_out_of_member_order_are_refused(self):
        dj = self.campus([], ["a", "b"])
        rs = self.campus([], ["a", "b"])
        with mock.patch.object(rules, "column", return_value=["b", "a"]):
            self.assertFalse(rules.campus_checks(dj, rs, "org1", {})[".response.lc_details"]())

    def test_execom_out_of_order_is_refused(self):
        dj = self.campus(["l1", "l2"], [])
        rs = self.campus(["l2", "l1"], [])
        with mock.patch.object(rules, "column", return_value=["l1", "l2"]):
            self.assertFalse(rules.campus_checks(dj, rs, "org1", {})[".response.campus_details.execom"]())


if __name__ == "__main__":
    unittest.main()
