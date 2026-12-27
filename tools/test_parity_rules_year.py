#!/usr/bin/env python3
"""Tests for the wave 0 PR-3494 rule (tools/paritylib/wave0/rules_year.py): python3 -m unittest
tools/test_parity_rules_year.py

The rule reads the database through `sql`; these tests put a stub in its place, so they need no MySQL. The
differences come from the harness's own `compare`, as in a run."""

from __future__ import annotations

import os
import sys
import unittest
from types import SimpleNamespace
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from paritylib.core import classify, compare  # noqa: E402
from paritylib.wave0 import rules_year as ry  # noqa: E402
from paritylib.wave0.rules import RULES  # noqa: E402

CTX = {"args": SimpleNamespace(rs_db="mu_parity_rs", dj_db="mu_parity_dj")}
PROFILE = {"full_name": "A", "email": "a@example.test", "mobile": "9", "gender": None, "dob": "2001-02-03",
           "communities": ["c1", "c2"], "district": None, "department": None}


def res(body, status=200):
    envelope = {"hasError": False, "statusCode": status, "message": {"general": []}, "response": body}
    return {"status": status, "headers": {}, "json": envelope}


def req(name="own:edit", method="GET", path=ry.PATH, **meta):
    return {"name": name, "method": method, "path": path, "body": {}, "meta": {"user": "u1", **meta}}


def judge(r, dj_body, rs_body, year_rows, rs_status=200):
    dj, rs = res(dj_body), res(rs_body, rs_status)
    with mock.patch.object(ry, "sql", return_value=year_rows) as stub:
        verdict = classify(r, dj, rs, compare(dj, rs), CTX, RULES)
    return verdict, stub


def with_year(body, year):
    return {**body, "graduation_year": year}


class NewestYear(unittest.TestCase):
    def test_reads_the_year_of_the_users_newest_college_link(self):
        with mock.patch.object(ry, "sql", return_value=[["2027"]]) as stub:
            self.assertEqual(ry.newest_year("mu_parity_rs", "u1"), "2027")
        db, query, uid = stub.call_args.args
        self.assertEqual((db, uid), ("mu_parity_rs", "u1"))
        self.assertIn("o.org_type = 'College'", query)
        self.assertIn("ORDER BY l.created_at DESC, l.id DESC LIMIT 1", query)

    def test_an_empty_year_or_no_college_link_is_none(self):
        for rows in ([[""]], []):
            with mock.patch.object(ry, "sql", return_value=rows):
                self.assertIsNone(ry.newest_year("mu_parity_rs", "u1"))


class YearAlone(unittest.TestCase):
    def test_the_newest_college_year_is_intended(self):
        verdict, _ = judge(req(), PROFILE, with_year(PROFILE, "2027"), [["2027"]])
        self.assertEqual(verdict, ("INTENDED", [f"PR-3494: {ry.YEAR}"]))

    def test_no_college_link_shows_none(self):
        verdict, _ = judge(req(method="PATCH", name="edit:form"), PROFILE, with_year(PROFILE, None), [])
        self.assertEqual(verdict[0], "INTENDED")

    def test_another_year_is_a_regression(self):
        verdict, _ = judge(req(), PROFILE, with_year(PROFILE, "2026"), [["2027"]])
        self.assertEqual(verdict, ("REGRESSION", []))

    def test_an_empty_year_must_show_as_none(self):
        verdict, _ = judge(req(), PROFILE, with_year(PROFILE, ""), [[""]])
        self.assertEqual(verdict[0], "REGRESSION")

    def test_reads_rusts_copy_for_the_callers_user(self):
        _, stub = judge(req(), PROFILE, with_year(PROFILE, "2027"), [["2027"]])
        self.assertEqual((stub.call_args.args[0], stub.call_args.args[2]), ("mu_parity_rs", "u1"))

    def test_only_the_profile_edit_route(self):
        for r in (req(path="/api/v1/dashboard/profile/user-profile/"), req(method="PUT")):
            verdict, stub = judge(r, PROFILE, with_year(PROFILE, "2027"), [["2027"]])
            self.assertEqual(verdict[0], "REGRESSION")
            stub.assert_not_called()

    def test_only_a_successful_answer(self):
        verdict, stub = judge(req(), PROFILE, with_year(PROFILE, "2027"), [["2027"]], rs_status=400)
        self.assertEqual(verdict[0], "REGRESSION")
        stub.assert_not_called()

    def test_django_showing_another_year_is_not_this_rule(self):
        verdict, stub = judge(req(), with_year(PROFILE, "2026"), with_year(PROFILE, "2027"), [["2027"]])
        self.assertEqual(verdict[0], "REGRESSION")
        stub.assert_not_called()

    def test_any_other_difference_is_still_a_regression(self):
        verdict, _ = judge(req(), PROFILE, with_year({**PROFILE, "gender": "Male"}, "2027"), [["2027"]])
        self.assertEqual(verdict, ("REGRESSION", []))


class YearBesideAnotherRule(unittest.TestCase):
    def test_communities_in_link_order_b21(self):
        dj = {**PROFILE, "communities": ["c2", "c1"]}
        verdict, _ = judge(req(name="edit:communities", method="PATCH"), dj, with_year(PROFILE, "2028"), [["2028"]])
        self.assertEqual(verdict[0], "INTENDED")
        self.assertTrue(verdict[1][0].startswith(f"PR-3494: {ry.YEAR}; and B21: same communities"))

    def test_communities_that_differ_are_a_regression(self):
        dj = {**PROFILE, "communities": ["c2", "c3"]}
        verdict, _ = judge(req(name="edit:communities", method="PATCH"), dj, with_year(PROFILE, "2028"), [["2028"]])
        self.assertEqual(verdict[0], "REGRESSION")

    def test_a_cleared_mobile_b14(self):
        r = req(name="edit:mobile-clear", method="PATCH", rule="B14")
        verdict, _ = judge(r, {**PROFILE, "mobile": ""}, with_year({**PROFILE, "mobile": None}, "2027"), [["2027"]])
        self.assertEqual(verdict, ("INTENDED", [f"PR-3494: {ry.YEAR}; and B14: cleared mobile stored as NULL, "
                                                "not '' (unique index)"]))

    def test_rules_without_the_year_keep_their_own_code(self):
        r = req(name="edit:mobile-clear", method="PATCH", rule="B14")
        verdict, stub = judge(r, {**PROFILE, "mobile": ""}, {**PROFILE, "mobile": None}, [["2027"]])
        self.assertEqual(verdict[0], "INTENDED")
        self.assertTrue(verdict[1][0].startswith("B14: "))
        stub.assert_not_called()


class WithYear(unittest.TestCase):
    def test_the_rules_first_then_pr_3494(self):
        rule = (lambda *a: None)
        self.assertEqual([c for c, _ in ry.with_year([("A", rule), ("B", rule)])], ["A", "B", "PR-3494"])


if __name__ == "__main__":
    unittest.main()
