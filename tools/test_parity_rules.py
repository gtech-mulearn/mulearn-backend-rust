#!/usr/bin/env python3
"""Tests for the parity rules widened for the dev clone's real data (W1-B9, W1-B42, W1-B44, W1-B45, W2-IGA-73,
W3-ORG-29), and the push keys of an unmerged Django PR mulearn-api follows (W2-NTF-42):
python3 -m unittest tools/test_parity_rules.py

The rules read the database through `column` or `sql`; these tests put a stub in its place, so they need no MySQL."""

from __future__ import annotations

import os
import sys
import unittest
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from types import SimpleNamespace  # noqa: E402

from paritylib.wave1 import rules, rules_cal  # noqa: E402
from paritylib.wave2 import rules_groups, rules_push  # noqa: E402
from paritylib.wave3 import rules_orgs  # noqa: E402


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


class ActiveListMentors(unittest.TestCase):
    """W2-IGA-73: a card's mentors come in link order in Rust; Django's prefetch set no order."""
    req = {"method": "GET", "path": "/api/v1/dashboard/ig/list/"}
    ctx = {"args": SimpleNamespace(rs_db="mu_test")}

    def lst(self, mentors):
        cards = [{"id": "g1", "name": "AI", "mentors": [{"muid": m, "email": f"{m}@x"} for m in mentors]}]
        return res({"interestGroup": cards})

    def judge(self, dj_mentors, rs_mentors, linked):
        rs = self.lst(rs_mentors)
        for c in rs["json"]["response"]["interestGroup"]:
            c["mentors"] = [{"muid": m["muid"]} for m in c["mentors"]]
        with mock.patch.object(rules_groups, "sql", return_value=[("g1", m) for m in linked]):
            return rules_groups.r_active_list(self.req, self.lst(dj_mentors), rs, [], self.ctx)

    def test_same_mentors_in_link_order_are_intended(self):
        self.assertEqual(self.judge(["b", "a", "c"], ["a", "c", "b"], ["a", "c", "b"]), "same groups, by name, no emails")

    def test_mentors_out_of_link_order_are_not(self):
        self.assertIsNone(self.judge(["a", "b"], ["b", "a"], ["a", "b"]))

    def test_a_missing_mentor_is_not(self):
        self.assertIsNone(self.judge(["a", "b"], ["a"], ["a", "b"]))

    def test_by_id_sorts_mentors_and_partners(self):
        card = {"mentors": [{"muid": "z"}, {"muid": "a"}], "community_partners": [{"id": "2"}, {"id": "1"}]}
        got = rules_groups.by_id(card)
        self.assertEqual([m["muid"] for m in got["mentors"]], ["a", "z"])
        self.assertEqual([p["id"] for p in got["community_partners"]], ["1", "2"])
        self.assertEqual([m["muid"] for m in card["mentors"]], ["z", "a"])


class RequestListDepartment(unittest.TestCase):
    """W3-ORG-29: Django leaves `department` out of a request with none; Rust sends null."""
    def row(self, **extra):
        return {"id": "r1", "title": "T", **extra}

    def judge(self, theirs, mine):
        return rules_orgs._drf_skipped(theirs, mine, ("department",), same=True)

    def test_a_missing_department_sent_as_null_is_intended(self):
        self.assertTrue(self.judge([self.row(), self.row(department="CS")], [self.row(department=None), self.row(department="CS")]))

    def test_a_department_value_or_another_key_is_not(self):
        self.assertFalse(self.judge([self.row()], [self.row(department="CS")]))
        self.assertFalse(self.judge([self.row()], [self.row(department=None, extra=None)]))

    def test_a_changed_value_or_row_count_is_not(self):
        self.assertFalse(self.judge([self.row(title="A")], [self.row(title="B", department=None)]))
        self.assertFalse(self.judge([self.row(), self.row()], [self.row(department=None)]))

    def test_the_place_lists_keep_their_looser_check(self):
        self.assertTrue(rules_orgs._drf_skipped([self.row(), self.row()], [self.row(district=None)]))


class PushPr3538(unittest.TestCase):
    """W2-NTF-42: push/preferences answers quiet_hours_enabled and push/admin/config answers limits (PR #3538)."""
    PREFS = "/api/v1/push/preferences/"
    CONFIG = "/api/v1/push/admin/config/"

    def judge(self, path, response, diffs, dj_status=200, method="GET"):
        req = {"method": method, "path": path, "body": {}}
        return rules_push.r_pr_3538(req, res({}, dj_status), res(response), diffs, {})

    def prefs(self, start, end, on):
        return {"push_enabled": True, "quiet_start": start, "quiet_end": end, "quiet_hours_enabled": on}

    def only(self, key, value):
        return [{"path": f".response.{key}", "dj": "<missing>", "rs": value}]

    def test_the_switch_that_matches_the_hours_is_intended(self):
        self.assertTrue(self.judge(self.PREFS, self.prefs(22, 8, True), self.only("quiet_hours_enabled", True)))
        self.assertTrue(self.judge(self.PREFS, self.prefs(9, 9, False), self.only("quiet_hours_enabled", False), method="PATCH"))

    def test_a_switch_that_contradicts_the_hours_is_not(self):
        self.assertFalse(self.judge(self.PREFS, self.prefs(22, 8, False), self.only("quiet_hours_enabled", False)))
        self.assertFalse(self.judge(self.PREFS, self.prefs(9, 9, 0), self.only("quiet_hours_enabled", 0)))

    def test_limits_of_whole_ranges_are_intended(self):
        limits = {"daily_cap": [0, 50], "nudge_window_end": [1, 24]}
        self.assertTrue(self.judge(self.CONFIG, {"configured": False, "limits": limits}, self.only("limits", limits)))

    def test_limits_that_are_not_ranges_are_not(self):
        for bad in ({}, {"daily_cap": [50, 0]}, {"daily_cap": [0]}, {"daily_cap": [0, 50.5]}, {"daily_cap": [False, 1]}):
            self.assertFalse(self.judge(self.CONFIG, {"limits": bad}, self.only("limits", bad)), bad)

    def test_any_other_difference_or_route_or_status_is_not(self):
        on = self.prefs(22, 8, True)
        extra = self.only("quiet_hours_enabled", True) + [{"path": ".response.timezone", "dj": "A", "rs": "B"}]
        self.assertFalse(self.judge(self.PREFS, on, extra))
        self.assertFalse(self.judge(self.PREFS, on, self.only("quiet_hours_enabled", True) + [{"path": "<rows:prefs>", "dj": {}, "rs": {}}]))
        self.assertFalse(self.judge(self.PREFS, on, [{"path": ".response.quiet_hours_enabled", "dj": False, "rs": True}]))
        self.assertFalse(self.judge(self.PREFS, on, self.only("quiet_hours_enabled", True), dj_status=400))
        self.assertFalse(self.judge("/api/v1/push/devices/", on, self.only("quiet_hours_enabled", True)))
        self.assertFalse(self.judge(self.CONFIG, on, self.only("quiet_hours_enabled", True)))


if __name__ == "__main__":
    unittest.main()
