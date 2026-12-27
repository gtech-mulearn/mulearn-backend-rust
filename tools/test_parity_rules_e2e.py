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
    theirs = {"id": "ea6", "meet_time": "2027-01-03T01:43:01Z", "meet_code": "8QAWAL", "title": "W4A2 new offline"}
    mine = {"id": "55f", "meet_time": "2027-01-03T01:43:01Z", "meet_code": None, "circle": "c", "created_by": "Lead",
            "title": "W4A2 new online"}
    copy = [["55f", "W4A2 new online", "Lead"], ["2b1", "W4A2 new offline", "Lead"]]  # Rust's copy: its own ids

    def check(self, copy=None, **change):
        with mock.patch.object(rules_circles_writes, "sql", return_value=self.copy if copy is None else copy) as stub:
            got = rules_circles_writes.tied_meeting("mu_parity_rs", {**self.mine, **change}, self.theirs, "c", "W4A2")
        return got, stub

    def test_the_largest_id_of_rusts_tied_meetings(self):
        got, stub = self.check()
        self.assertTrue(got)
        db, query, circle, when = stub.call_args.args
        self.assertEqual((db, circle, when), ("mu_parity_rs", "c", "2027-01-03T01:43:01Z"))
        self.assertIn("FROM circle_meeting_log m LEFT JOIN user u ON u.id = m.created_by WHERE m.circle_id = %s", query)

    def test_ids_compare_within_rusts_copy_only(self):
        self.assertLess(self.mine["id"], self.theirs["id"])  # Django's own id is larger, and does not count
        self.assertTrue(self.check()[0])

    def test_a_smaller_id_in_rusts_copy_is_refused(self):
        self.assertFalse(self.check(copy=[["55f", "W4A2 new online", "Lead"], ["9c0", "W4A2 new offline", "Lead"]])[0])

    def test_djangos_meeting_must_be_one_of_the_tie(self):
        self.assertFalse(self.check(copy=[["55f", "W4A2 new online", "Lead"], ["2b1", "W4A2 new hybrid", "Lead"]])[0])

    def test_djangos_title_missing_from_rusts_copy_is_refused(self):
        self.assertFalse(self.check(copy=[["55f", "W4A2 new online", "Lead"]])[0])

    def test_the_same_meeting_under_rusts_own_id(self):
        self.assertTrue(self.check(copy=[["55f", "W4A2 new offline", "Lead"]], title="W4A2 new offline")[0])

    def test_a_seeded_meeting_an_earlier_write_moved_into_the_tie(self):
        copy = [["a6b", "W4A2 m_edit alias", "Other Member"], ["55f", "W4A2 new online", "Lead"],
                ["2b1", "W4A2 new offline", "Lead"]]
        self.assertTrue(self.check(copy=copy, id="a6b", title="W4A2 m_edit alias", created_by="Other Member")[0])

    def test_the_maker_shown_must_be_the_meetings_own(self):
        self.assertFalse(self.check(created_by="Other Member")[0])

    def test_rusts_meeting_must_be_in_its_copy(self):
        self.assertFalse(self.check(copy=[])[0])
        self.assertFalse(self.check(copy=[["2b1", "W4A2 new offline", "Lead"]])[0])

    def test_another_time_is_refused(self):
        got, stub = self.check(meet_time="2027-01-03T01:44:01Z")
        self.assertFalse(got)
        stub.assert_not_called()

    def test_a_code_shown_to_a_member_is_refused(self):
        self.assertFalse(self.check(meet_code="AB12CD")[0])

    def test_a_meeting_of_another_run_is_refused(self):
        self.assertFalse(self.check(title="W4A1 new offline")[0])
        self.assertFalse(self.check(title="W4A2new online")[0])

    def test_another_circle_is_refused(self):
        self.assertFalse(self.check(circle="d")[0])


class PageAfterTie(unittest.TestCase):
    """lc:w info after, as seed 1 of the final run saw it: two new meetings at one time, each server's pick."""
    circle, maker, member = "c1", ["u-maker", "Lead Maker", "lead-maker@mulearn"], "u-member"
    fx = {"creator": [maker[0]], "member": [member], "ids": {"main": circle}}
    req = {"name": "lc:w info after", "meta": {"fx": fx, "user": member, "seed": 1}}
    when = "2027-01-03T03:45:44Z"

    def meeting(self, i, mode, **extra):
        return {"id": i, "circle": self.circle, "meet_code": None, "title": f"W4A1 new {mode}", "mode": mode,
                "meet_time": self.when, **extra}

    def page(self, members, nxt):
        return {"id": self.circle, "title": "W4A1 main circle", "total_members": members, "next_meetup": nxt}

    def judge(self, copy):
        dj = res(self.page(9, self.meeting("ea66", "offline", meet_code="OPLTC3")))
        rs = res(self.page(7, self.meeting("55f7", "online", created_by=self.maker[1])))
        calls = []

        def stub(db, query, *args):
            calls.append((db, query))
            return [self.maker] if "FROM user" in query else copy

        ctx = {"args": SimpleNamespace(rs_db="mu_parity_rs", dj_db="mu_parity_dj")}
        with mock.patch.object(rules_circles_writes, "sql", side_effect=stub):
            return rules_circles_writes.r_page_after_huge(self.req, dj, rs, [], ctx), calls

    def test_rusts_pick_of_its_own_tie(self):
        got, calls = self.judge([["55f7", "W4A1 new online", "Lead Maker"], ["0a1b", "W4A1 new offline", "Lead Maker"]])
        self.assertEqual(got, "W4-LC-8, 19: the page as Rust shows it to a member; a meeting tie ends with the id")
        self.assertEqual([db for db, q in calls if "circle_meeting_log" in q], ["mu_parity_rs"])

    def test_a_pick_that_is_not_rusts_largest_id_is_refused(self):
        self.assertIsNone(self.judge([["55f7", "W4A1 new online", "Lead Maker"],
                                      ["9e00", "W4A1 new offline", "Lead Maker"]])[0])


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
