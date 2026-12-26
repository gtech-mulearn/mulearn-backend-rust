#!/usr/bin/env python3
"""Tests for the parity cleanups that remove broadcasts: python3 -m unittest tools/test_parity_cleanup.py

broadcast_notification_read's foreign key is NO ACTION, so a broadcast someone has read can only go after
its reads. The cleanups' `sql` is replaced by a recorder, so these tests need no MySQL."""

from __future__ import annotations

import os
import sys
import unittest
from types import SimpleNamespace
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from paritylib import core  # noqa: E402
from paritylib.wave2 import ig_projects  # noqa: E402
from paritylib.wave4 import b_common, circles, media_shows  # noqa: E402

READS = "DELETE FROM broadcast_notification_read"
BROADCASTS = "DELETE FROM broadcast_notification WHERE"
ARGS = SimpleNamespace(dj_db="mu_parity_dj", rs_db="mu_parity_rs")


def reads_first(test: unittest.TestCase, calls: list[tuple], db: str) -> None:
    """In `db`'s statements, the reads' delete comes right before the broadcasts' delete."""
    mine = [c[1] for c in calls if c[0] == db]
    at = [i for i, s in enumerate(mine) if s.startswith(BROADCASTS)]
    test.assertEqual(len(at), 1, mine)
    test.assertTrue(mine[at[0] - 1].startswith(READS), mine)


class Recorder:
    def __init__(self, answer=None):
        self.calls: list[tuple] = []
        self.answer = answer or []

    def __call__(self, db, query, *args):
        self.calls.append((db, " ".join(query.split()), args))
        return self.answer


class BroadcastDeletes(unittest.TestCase):
    def test_reads_go_first_and_both_use_the_condition(self):
        reads, broadcasts = core.broadcast_deletes("created_by IN ('u1')")
        self.assertEqual(reads, "DELETE FROM broadcast_notification_read WHERE broadcast_id IN "
                                "(SELECT id FROM broadcast_notification WHERE created_by IN ('u1'))")
        self.assertEqual(broadcasts, "DELETE FROM broadcast_notification WHERE created_by IN ('u1')")

    def test_a_placeholder_appears_once_in_each(self):
        for statement in core.broadcast_deletes("target_id IN (%s, %s)"):
            self.assertEqual(statement.count("%s"), 2)


class Cleanups(unittest.TestCase):
    def test_forget_circles_removes_reads_before_broadcasts_in_both_copies(self):
        rec = Recorder()
        fx = {p: [f"id-{p}"] for p in circles.PEOPLE}
        with mock.patch.object(circles, "sql", rec):
            circles.forget_circles(ARGS, fx, 1)
        for db in (ARGS.dj_db, ARGS.rs_db):
            reads_first(self, rec.calls, db)

    def test_forget_md_removes_reads_before_broadcasts_in_both_copies(self):
        rec = Recorder()
        with mock.patch.object(media_shows, "sql", Recorder([["m1"]])), mock.patch.object(b_common, "sql", rec):
            media_shows.forget_md(ARGS, {"users": ["u1"]}, 1)
        for db in (ARGS.dj_db, ARGS.rs_db):
            reads_first(self, rec.calls, db)

    def test_drop_announcements_passes_the_groups_to_both_statements(self):
        rec = Recorder()
        with mock.patch.object(ig_projects, "sql", rec):
            ig_projects.drop_announcements("mu_parity_dj", 3)
        reads_first(self, rec.calls, "mu_parity_dj")
        self.assertTrue(all(len(c[2]) == 2 for c in rec.calls))

    def test_the_first_seed_has_no_earlier_announcements(self):
        rec = Recorder()
        with mock.patch.object(ig_projects, "sql", rec):
            ig_projects.drop_announcements("mu_parity_dj", 1)
        self.assertEqual(rec.calls, [])


if __name__ == "__main__":
    unittest.main()
