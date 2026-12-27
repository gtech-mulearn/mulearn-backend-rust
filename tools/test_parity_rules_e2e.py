#!/usr/bin/env python3
"""Tests for the wave 4 rules only the dev clone's real data needed (tools/paritylib/wave4/rules_real_data.py, and
the events and circles rules widened for it): python3 -m unittest tools/test_parity_rules_e2e.py

The rules read the database through `sql`; these tests put a stub in its place, so they need no MySQL."""

from __future__ import annotations

import doctest
import os
import sys
import unittest
from types import SimpleNamespace
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from paritylib.wave4 import rules_circles_writes, rules_events, rules_real_data as rd  # noqa: E402

CTX = {"args": SimpleNamespace(rs_db="mu_parity_rs")}


def res(body, status=200, text=None):
    return {"status": status, "json": {"response": body, "message": {"general": [text] if text else []}}}


def get(name, user="u1"):
    return {"name": name, "method": "GET", "meta": {"user": user}}


def ev(i, start):
    return {"id": i, "title": f"t{i}", "start_datetime": start}


def swaps(a, b, prefix=".response"):
    return [{"path": f"{prefix}[{n}].id", "dj": x["id"], "rs": y["id"]} for n, (x, y) in enumerate(zip(a, b))
            if x != y]


class TiePermuted(unittest.TestCase):
    key = staticmethod(lambda r: r["k"])
    a, b, c = {"id": "a", "k": 1}, {"id": "b", "k": 1}, {"id": "c", "k": 2}

    def test_a_tie_in_id_order_is_a_tie(self):
        self.assertTrue(rd.tie_permuted([self.b, self.a, self.c], [self.a, self.b, self.c], self.key))

    def test_a_tie_out_of_id_order_is_refused(self):
        self.assertFalse(rd.tie_permuted([self.a, self.b, self.c], [self.b, self.a, self.c], self.key))

    def test_rows_with_different_keys_may_not_move(self):
        self.assertFalse(rd.tie_permuted([self.a, self.c], [self.c, self.a], self.key))

    def test_other_rows_are_refused(self):
        self.assertFalse(rd.tie_permuted([self.b, self.a], [self.a, {"id": "b", "k": 1, "x": 1}], self.key))

    def test_the_same_list_is_no_tie(self):
        self.assertFalse(rd.tie_permuted([self.a, self.b], [self.a, self.b], self.key))


class Ties(unittest.TestCase):
    def test_linkable_events_tied_on_start(self):
        dj, rs = [ev("b", "2026-12-25"), ev("a", "2026-12-25")], [ev("a", "2026-12-25"), ev("b", "2026-12-25")]
        got = rd.r_ties(get("ev:linkable learner"), res(dj), res(rs), swaps(dj, rs), CTX)
        self.assertEqual(got, "order: rows tied on the sort key end with the id")

    def test_linkable_events_at_different_starts_are_refused(self):
        dj, rs = [ev("b", "2026-12-26"), ev("a", "2026-12-25")], [ev("a", "2026-12-25"), ev("b", "2026-12-26")]
        self.assertIsNone(rd.r_ties(get("ev:linkable learner"), res(dj), res(rs), swaps(dj, rs), CTX))

    def test_a_difference_outside_the_list_is_refused(self):
        dj, rs = [ev("b", "2026-12-25"), ev("a", "2026-12-25")], [ev("a", "2026-12-25"), ev("b", "2026-12-25")]
        diffs = swaps(dj, rs) + [{"path": ".message.general[0]", "dj": "x", "rs": "y"}]
        self.assertIsNone(rd.r_ties(get("ev:linkable learner"), res(dj), res(rs), diffs, CTX))

    def test_organisation_titles_the_collation_holds_equal(self):
        lower, upper = {"id": "59e", "title": "company 1"}, {"id": "19a", "title": "Company 1"}
        dj, rs = {"organizations": [lower, upper]}, {"organizations": [upper, lower]}
        diffs = swaps(dj["organizations"], rs["organizations"], ".response.organizations")
        self.assertIsNotNone(rd.r_ties(get("ev:w tasks meta"), res(dj), res(rs), diffs, CTX))

    def test_organisations_with_different_titles_may_not_move(self):
        one, two = {"id": "59e", "title": "Company 1"}, {"id": "19a", "title": "Company 2"}
        dj, rs = {"organizations": [one, two]}, {"organizations": [two, one]}
        diffs = swaps(dj["organizations"], rs["organizations"], ".response.organizations")
        self.assertIsNone(rd.r_ties(get("ev:event-tasks-meta task_owner"), res(dj), res(rs), diffs, CTX))

    def test_hiring_posts_tied_on_posted_date(self):
        x, y = {"id": "d76", "role": "Analyst"}, {"id": "265", "role": "Designer"}
        dj, rs = {"data": [x, y]}, {"data": [y, x]}
        with mock.patch.object(rd, "sql", return_value=[("d76", "2026-10-11"), ("265", "2026-10-11")]):
            got = rd.r_ties(get("cl:r list lastdate range"), res(dj), res(rs), swaps([x, y], [y, x], ".response.data"), CTX)
        self.assertIsNotNone(got)

    def test_hiring_posts_on_different_days_may_not_move(self):
        x, y = {"id": "d76", "role": "Analyst"}, {"id": "265", "role": "Designer"}
        dj, rs = {"data": [x, y]}, {"data": [y, x]}
        with mock.patch.object(rd, "sql", return_value=[("d76", "2026-10-12"), ("265", "2026-10-11")]):
            got = rd.r_ties(get("cl:r list lastdate range"), res(dj), res(rs), swaps([x, y], [y, x], ".response.data"), CTX)
        self.assertIsNone(got)

    def test_an_unknown_check_is_left_alone(self):
        dj, rs = [ev("b", "2026-12-25"), ev("a", "2026-12-25")], [ev("a", "2026-12-25"), ev("b", "2026-12-25")]
        self.assertIsNone(rd.r_ties(get("ev:list all"), res(dj), res(rs), swaps(dj, rs), CTX))


class UnorderedInvites(unittest.TestCase):
    old = {"link_id": "e23", "created_at": "2026-11-12T15:19:58Z", "circle_title": "Flutter"}
    new = {"link_id": "006", "created_at": "2026-11-12T15:20:04Z", "circle_title": "Prompt"}

    def run_rule(self, dj, rs):
        diffs = [{"path": ".response[0].link_id", "dj": dj[0]["link_id"], "rs": rs[0]["link_id"]}]
        return rd.r_unordered_invites(get("lc:invite-status"), res(dj), res(rs), diffs, CTX)

    def test_oldest_first(self):
        self.assertIsNotNone(self.run_rule([self.new, self.old], [self.old, self.new]))

    def test_newest_first_is_refused(self):
        self.assertIsNone(self.run_rule([self.old, self.new], [self.new, self.old]))

    def test_other_rows_are_refused(self):
        self.assertIsNone(self.run_rule([self.new, self.old], [self.old, {**self.new, "circle_title": "x"}]))


class FeedLinks(unittest.TestCase):
    def meeting(self, i, circle, link):
        return {"id": i, "circle_id": circle, "meet_link": link, "title": i}

    def run_rule(self, dj_rows, rs_rows, inside, name="lc:feed"):
        diffs = [{"path": f".response.data[{n}].meet_link", "dj": a["meet_link"], "rs": b["meet_link"]}
                 for n, (a, b) in enumerate(zip(dj_rows, rs_rows)) if a != b]
        dj, rs = {"data": dj_rows, "pagination": {"count": 2}}, {"data": rs_rows, "pagination": {"count": 2}}
        with mock.patch.object(rd, "sql", return_value=[(c,) for c in inside]):
            return rd.r_feed_links(get(name), res(dj), res(rs), diffs, CTX)

    def test_links_of_other_circles_are_hidden(self):
        dj = [self.meeting("m1", "mine", "https://a"), self.meeting("m2", "theirs", "https://b")]
        rs = [self.meeting("m1", "mine", "https://a"), self.meeting("m2", "theirs", None)]
        self.assertEqual(self.run_rule(dj, rs, ["mine"], "lc:public-feed?search=a"),
                         "W4-LC-18: no meeting link outside the circle")

    def test_a_members_link_hidden_is_refused(self):
        dj = [self.meeting("m1", "mine", "https://a"), self.meeting("m2", "theirs", "https://b")]
        rs = [self.meeting("m1", "mine", None), self.meeting("m2", "theirs", None)]
        self.assertIsNone(self.run_rule(dj, rs, ["mine"]))

    def test_another_difference_is_refused(self):
        dj, rs = [self.meeting("m1", "theirs", "https://a")], [self.meeting("m1", "theirs", "https://b")]
        self.assertIsNone(self.run_rule(dj, rs, []))

    def test_a_page_difference_beside_the_links_is_refused(self):
        dj, rs = [self.meeting("m1", "theirs", "https://a")], [self.meeting("m1", "theirs", None)]
        diffs = [{"path": ".response.pagination.count", "dj": 2, "rs": 3}]
        with mock.patch.object(rd, "sql", return_value=[]):
            got = rd.r_feed_links(get("lc:feed"), res({"data": dj, "pagination": {"count": 2}}),
                                  res({"data": rs, "pagination": {"count": 3}}), diffs, CTX)
        self.assertIsNone(got)


class TiedMeeting(unittest.TestCase):
    theirs = {"id": "5ae", "meet_time": "2027-01-03T01:43:01Z", "meet_code": "8QAWAL"}
    mine = {"id": "b53", "meet_time": "2027-01-03T01:43:01Z", "meet_code": None, "circle": "c", "created_by": "Lead",
            "title": "W4A2 new offline"}

    def check(self, **change):
        return rules_circles_writes.tied_meeting({**self.mine, **change}, self.theirs, "c", "Lead", "W4A2")

    def test_the_larger_id_at_the_same_time(self):
        self.assertTrue(self.check())

    def test_a_smaller_id_is_refused(self):
        self.assertFalse(self.check(id="1aa"))

    def test_another_time_is_refused(self):
        self.assertFalse(self.check(meet_time="2027-01-03T01:44:01Z"))

    def test_a_code_shown_to_a_member_is_refused(self):
        self.assertFalse(self.check(meet_code="AB12CD"))

    def test_a_meeting_of_another_run_is_refused(self):
        self.assertFalse(self.check(title="W4A1 new offline"))


class EventRulesWidened(unittest.TestCase):
    def test_the_featured_strip_follows_the_link_rule(self):
        diffs = [{"path": ".response.data[3].venue.venue_online_link", "dj": "https://m", "rs": None}]
        with mock.patch.object(rules_events.f, "is_admin", return_value=False), \
                mock.patch.object(rules_events.f, "links_follow_rule", return_value=True) as rule:
            got = rules_events.r_links(get("ev:is-featured"), res({"data": [{"id": "e"}]}),
                                       res({"data": [{"id": "e"}]}), diffs, CTX)
        self.assertEqual(got, "W4-EVT-17: links follow the registration rule")
        rule.assert_called_once()

    def test_an_admin_iglead_gets_the_responder_rule(self):
        rs = res([{"id": "i2"}], text="Pending invites retrieved.")
        with mock.patch.object(rules_events.f, "is_admin", return_value=True), \
                mock.patch.object(rules_events.f, "pending_invites",
                                  return_value=[["i1", "collab_ig", "g1", "NULL"], ["i2", "collab_ig", "g2", "NULL"]]), \
                mock.patch.object(rules_events.f, "responders", side_effect=lambda db, k, e, c: {"u1"} if e == "g2" else set()):
            got = rules_events.r_my_invites_admin(get("ev:w my-invites iglead"), res([{"id": "i1"}, {"id": "i2"}]), rs,
                                                  [], CTX)
            self.assertEqual(got, "W4-EVT-12: an Admin answers 1 of the pending invites by the responder rule")
            self.assertIsNone(rules_events.r_my_invites_admin(get("ev:w my-invites other"),
                                                              res([{"id": "i1"}]), rs, [], CTX))


def load_tests(loader, tests, ignore):
    tests.addTests(doctest.DocTestSuite(rd))
    return tests


if __name__ == "__main__":
    unittest.main()
