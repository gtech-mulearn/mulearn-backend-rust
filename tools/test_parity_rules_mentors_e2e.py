#!/usr/bin/env python3
"""Tests for the wave 4 mentor rules the dev clone's real data needed: the scope source of the student-request list
and the overview (W4-MEN-9), the campus overview of an active learner (W4-MEN-8), the rejection Django lost to its
over-long notice button (W4-MEN-36) and the setup Admins a notice may reach at replay:
python3 -m unittest tools/test_parity_rules_mentors_e2e.py

The rules read the database through `sql`; these tests put a stub in its place, so they need no MySQL."""

from __future__ import annotations

import os
import sys
import unittest
from types import SimpleNamespace
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from paritylib.wave4 import rules_mentors as rm, rules_mentors_more as more, rules_mentors_writes as rw  # noqa: E402

CTX = {"args": SimpleNamespace(rs_db="mu_parity_rs", dj_db="mu_parity_dj")}


def res(body, status=200, text=None):
    return {"status": status, "json": {"response": body, "message": {"general": [text] if text else []}}}


def page(ids, count=None):
    n = len(ids) if count is None else count
    return res({"data": [{"id": i, "title": f"t{i}"} for i in ids],
                "pagination": {"count": n, "totalPages": 1, "isNext": False, "isPrev": False, "nextPage": None}})


class StudentRequests(unittest.TestCase):
    """r_student_requests: Rust lists the REQUESTED sessions of its IG grants, Django those of its MENTOR links."""

    def judge(self, dj_ids, rs_ids, grants=(("IG_MENTOR", "G1"),), links=("g2",), path="", rows=None):
        rows = rows or {"g1": ["s1", "s2"], "g2": []}
        seen = []

        def fake(db, query, *args):
            if "mentor_scope_grant" in query:
                return [list(g) for g in grants]
            if "user_ig_link" in query:
                return [[g] for g in links]
            seen.append((query, args))
            return [[i] for g in args if g in rows for i in rows[g]]

        req = {"name": "mx:student requests ig_mentor", "path": f"/api/x/session/student-requests/{path}",
               "meta": {"user": "u1"}}
        with mock.patch.object(more, "sql", side_effect=fake):
            return more.r_student_requests(req, page(dj_ids), page(rs_ids), [], CTX), seen

    def test_the_grants_rows_against_the_links_rows_are_accepted(self):
        self.assertIsNotNone(self.judge([], ["s1", "s2"])[0])

    def test_a_row_outside_the_grants_is_refused(self):
        self.assertIsNone(self.judge([], ["s1", "s2", "s3"])[0])

    def test_rust_out_of_id_order_is_refused(self):
        self.assertIsNone(self.judge([], ["s2", "s1"])[0])

    def test_django_rows_outside_its_links_are_refused(self):
        self.assertIsNone(self.judge(["s1"], ["s1", "s2"])[0])
        self.assertIsNone(self.judge(["s8"], ["s1", "s2"], rows={"g1": ["s1", "s2"], "g2": ["s9"]})[0])

    def test_django_rows_of_its_links_are_accepted(self):
        self.assertIsNotNone(self.judge(["s9"], ["s1", "s2"], rows={"g1": ["s1", "s2"], "g2": ["s9"]})[0])

    def test_the_same_groups_are_not_this_difference(self):
        self.assertIsNone(self.judge(["s2", "s1"], ["s1", "s2"], links=("g1",))[0])

    def test_a_global_mentor_is_not_this_difference(self):
        self.assertIsNone(self.judge([], ["s1", "s2"], grants=(("IG_MENTOR", "G1"), ("MENTOR", "NULL")))[0])

    def test_the_search_word_reaches_both_name_columns(self):
        got, seen = self.judge([], ["s1", "s2"], path="?search=a%20b")
        self.assertIsNotNone(got)
        self.assertEqual(seen[0][1], ("g1", "%a b%", "%a b%"))
        self.assertTrue(seen[0][0].rstrip().endswith("ORDER BY s.id"))


class OverviewScopes(unittest.TestCase):
    """r_overview: Rust's scopes are its grants (recomputed), Django's its MENTOR links and organisations."""

    mine = [{"scope_type": "IG_MENTOR", "scope_id": "g1", "scope_name": None, "metrics": {"ig_tasks": 0}}]

    def judge(self, dj_scope, rs_scopes=None, django=(("IG_MENTOR", "g2"),)):
        req = {"name": "mn:overview ig_on", "meta": {"user": "u1"}}
        dj = res({"scopes": [{"scope_type": "IG_MENTOR", "scope_id": dj_scope, "scope_name": "X", "metrics": {}}]})
        rs = res({"scopes": self.mine if rs_scopes is None else rs_scopes})
        with mock.patch.object(rm, "overview", return_value=self.mine), \
                mock.patch.object(rm, "sql", return_value=[list(d) for d in django]):
            return rm.r_overview(req, dj, rs, [{"path": ".response.scopes[0].scope_id"}], CTX)

    def test_grants_against_links_are_accepted(self):
        self.assertIsNotNone(self.judge("g2"))

    def test_django_scopes_that_are_not_its_links_are_refused(self):
        self.assertIsNone(self.judge("g3"))

    def test_a_rust_answer_that_is_not_the_recomputed_one_is_refused(self):
        self.assertIsNone(self.judge("g2", rs_scopes=[{**self.mine[0], "scope_name": "Y"}]))

    def test_the_same_scopes_are_not_this_difference(self):
        self.assertIsNone(self.judge("g1", django=(("IG_MENTOR", "g1"),)))


class CampusOverview(unittest.TestCase):
    """r_overview_campus: the learner Django counts is active or inactive by its wallet's last 30 days."""

    def judge(self, active, moved, counted=1):
        def fake(db, query, *args):
            return [["1" if active else "0"]] if "wallet" in query else [["11"]]

        metrics = {"total_learners": 1, "active_learners": counted * active,
                   "inactive_learners": counted * (not active), "pending_task_reviews": 11}
        req = {"name": "mn:w overview campus", "meta": {"user": "u3", "fx": {"as3": ["u3"], "orgs": {"col": "c1"}}}}
        dj = res({"scopes": [{"scope_id": "c1", "metrics": metrics}]})
        rs = res({"scopes": [{"scope_id": "c1", "metrics": {k: 0 for k in metrics}}]})
        diffs = [{"path": f".response.scopes[0].metrics.{k}", "dj": metrics[k], "rs": 0}
                 for k in ("total_learners", moved, "pending_task_reviews")]
        with mock.patch.object(rw, "sql", side_effect=fake):  # `one` reads through rules_mentors_writes
            return rm.r_overview_campus(req, dj, rs, diffs, CTX)

    def test_an_active_learner_moves_the_active_count(self):
        self.assertIsNotNone(self.judge(True, "active_learners"))

    def test_an_inactive_learner_moves_the_inactive_count(self):
        self.assertIsNotNone(self.judge(False, "inactive_learners"))

    def test_the_count_that_does_not_follow_the_wallet_is_refused(self):
        self.assertIsNone(self.judge(True, "inactive_learners"))
        self.assertIsNone(self.judge(False, "active_learners"))

    def test_more_than_the_one_learner_is_refused(self):
        self.assertIsNone(self.judge(True, "active_learners", counted=2))


BOSS, ME, NOTE = "boss", "me", "not this time"
APP = ("app", ME, 'IG_MENTOR|-|PENDING|-|["g"]|-|-')
TEXT = "Boss Name has rejected the ig mentor application for Me Name."


def note(to):
    return ["note", to, f"IG Mentor Application Rejected|{TEXT}|{BOSS}"]


class LostRejection(unittest.TestCase):
    """r_reject_lost (and `rejects`): Django answered 200 and changed nothing; Rust rejected and told the Admins."""

    areas = {"mn": {"write": {"boss": [BOSS]}}, "mx": {"write": {"boss": ["mxboss"]}}}

    def judge(self, notes, dj_text="Mentor status updated to REJECTED successfully.", added=None):
        def fake(db, query, *args):
            if "Admins" in query:
                return [["a1", "0"], ["a2", "0"], [BOSS, "1"]]
            return [["Boss Name" if args[0] == BOSS else "Me Name"]]

        req = {"name": "mn:w reject", "method": "PATCH", "body": {"verification_note": NOTE},
               "meta": {"user": BOSS, "fx": {"boss": [BOSS], "r_rej": [ME]}}}
        rows = added if added is not None else [["app", ME, f'IG_MENTOR|-|REJECTED|{NOTE}|["g"]|-|-'],
                                                ["sal", BOSS, f"MENTOR_VERIFY|{ME}|mentor_application|-"]]
        diffs = [{"path": "<rows:mn>", "dj": {"added": [], "removed": []},
                  "rs": {"added": rows + [note(t) for t in notes], "removed": [list(APP)]}}]
        ctx = {**CTX, "fx": self.areas}
        ok_text = "Mentor status updated to REJECTED successfully."
        with mock.patch.object(rw, "sql", side_effect=fake):
            return rm.r_reject_lost(req, res({}, text=dj_text), res({}, text=ok_text), diffs, ctx)

    def test_every_admin_but_the_actor_told_is_accepted(self):
        self.assertIsNotNone(self.judge(["a1", "a2"]))

    def test_the_other_areas_setup_admin_may_be_told(self):
        self.assertIsNotNone(self.judge(["a1", "a2", "mxboss"]))

    def test_a_missing_admin_is_refused(self):
        self.assertIsNone(self.judge(["a1"]))

    def test_a_stranger_told_is_refused(self):
        self.assertIsNone(self.judge(["a1", "a2", "x9"]))

    def test_a_django_refusal_is_not_this_rule(self):
        self.assertIsNone(self.judge(["a1", "a2"], dj_text="This mentor application has already been rejected."))

    def test_a_rejection_without_its_audit_row_is_refused(self):
        self.assertIsNone(self.judge(["a1", "a2"], added=[["app", ME, f'IG_MENTOR|-|REJECTED|{NOTE}|["g"]|-|-']]))


class SetupAdmins(unittest.TestCase):
    def test_setup_admins_may_but_need_not_be_told(self):
        ctx = {**CTX, "fx": {"mn": {"write": {"boss": ["b1"]}}, "mx": {"write": {"boss": ["b2"]}}, "ev": {}}}
        with mock.patch.object(rw, "sql", return_value=[["a1", "0"], ["a2", "1"]]):
            must, may = rw.admins(ctx, {"meta": {"fx": {"boss": ["b1"]}}}, but="a1")
        self.assertEqual((must, may), ({"b1"}, {"a2", "b1", "b2"}))


if __name__ == "__main__":
    unittest.main()
