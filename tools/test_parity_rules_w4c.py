#!/usr/bin/env python3
"""Tests for the wave 4 parity rules widened for the dev clone's real data: the Office Hours audience without
the caller (W4-NTF-1, W4-MED-2), the CSV import's poster cell (W4-MED-5), the overview of a caller with a real
intern membership (W4-INT-18), the groups CSV's mentors in link order (W2-IGA-73), a comic's genres in link order
(W4-MUC-20), the comics reading-time mask and the interns team writes' time mask:
python3 -m unittest tools/test_parity_rules_w4c.py

The rules read the copies through `sql`; these tests put a stub in its place, so they need no MySQL."""

from __future__ import annotations

import os
import re
import sys
import unittest
from types import SimpleNamespace
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from paritylib.wave2 import rules_groups  # noqa: E402
from paritylib.wave4 import comics_rules_genres, comics_writes, rules_interns_live, rules_leftovers_sheets  # noqa: E402
from paritylib.core import compare  # noqa: E402
from paritylib.wave4 import interns_manage_writes, rules_media  # noqa: E402

CTX = {"args": SimpleNamespace(rs_db="mu_parity_rs", dj_db="mu_parity_dj")}
ME = "u-lead"
# (user, group code, suspended): the lead is a learner of AI too, as on the dev clone.
LEARNERS = [(ME, "AI", False), ("a1", "AI", False), ("a2", "AI", True), ("h1", "HW", False), ("a1", "HW", False)]


def fake_learners(db, query, *args):
    """`learners`' query over LEARNERS: the codes, then the actor when the query leaves one out; the suspended
    filter when the query has it."""
    excludes = "u.id <> %s" in query
    codes, actor = (args[:-1], args[-1]) if excludes else (args, None)
    active = "suspended_at" in query
    users = {u for u, c, s in LEARNERS if c in codes and u != actor and not (active and s)}
    return [[str(len(users))]]


def env(general, body=None, status=200):
    return {"status": status, "json": {"message": {"general": general}, "response": body or {}}}


def rows(dj, rs):
    return [{"path": "<rows:md>", "dj": {"added": sorted(dj), "removed": []}, "rs": {"added": sorted(rs), "removed": []}}]


def oh_req(name="md:w oh create by iglead", user=ME):
    return {"name": name, "method": "POST", "path": "/api/v1/dashboard/media-content/office-hours/",
            "meta": {"user": user, "seed": 1, "fx": {"iglead": [ME]}}}


REC = ["rec", "t", "office_hours|2027-01-06|18:30:00|A|E|ask|https://x|-|-|-|-|1|u-lead|u-lead"]
SAL = ["sal", "t", f"MEDIA_CONTENT_CREATE|{ME}|media_content"]


@mock.patch.object(rules_media, "sql", fake_learners)
class OfficeHoursAudience(unittest.TestCase):
    def test_learners_leave_the_caller_out_on_both_sides(self):
        self.assertEqual(rules_media.learners(CTX, ["AI"], ME), 2)
        self.assertEqual(rules_media.learners(CTX, ["AI"], ME, active=True), 1)
        self.assertEqual(rules_media.learners(CTX, ["AI", "HW"], "nobody"), 4)

    def note(self, n):
        return ["note", "t", f"OFFICE_HOURS_ANNOUNCED|{n}|New Office Hours"]

    def test_django_every_learner_but_the_caller_rust_the_active_is_intended(self):
        diffs = rows([["link", "t", "AI"], self.note(2), REC], [["link", "t", "AI"], self.note(1), REC, SAL])
        self.assertIsNotNone(rules_media.active_audience(oh_req(), {}, {}, diffs, CTX))

    def test_django_counting_the_caller_is_refused(self):
        diffs = rows([["link", "t", "AI"], self.note(3), REC], [["link", "t", "AI"], self.note(1), REC, SAL])
        self.assertIsNone(rules_media.active_audience(oh_req(), {}, {}, diffs, CTX))

    def test_rust_counting_a_suspended_learner_is_refused(self):
        diffs = rows([["link", "t", "AI"], self.note(2), REC], [["link", "t", "AI"], self.note(2), REC, SAL])
        self.assertIsNone(rules_media.active_audience(oh_req(), {}, {}, diffs, CTX))

    def other_group(self, n):
        dj, rs = env([rules_media.OH_MADE]), env([rules_media.OH_MADE + rules_media.NOT_ANNOUNCED])
        links = [["link", "t", "AI"], ["link", "t", "HW"]]
        diffs = [{"path": ".message.general[0]"}] + rows(links + [self.note(n), REC], links + [REC, SAL])
        return rules_media.lead_other_group(oh_req("md:w oh create by iglead other group"), dj, rs, diffs, CTX)

    def test_other_group_counts_the_groups_learners_but_the_caller(self):
        self.assertIsNotNone(self.other_group(3))
        self.assertIsNone(self.other_group(4))


def imp_req():
    return {"name": "md:w import", "method": "POST", "path": "/api/v1/dashboard/media-content/bulk/import/",
            "meta": {"user": ME, "seed": 1, "fx": {}}}


POSTER = "W4C1 md csv oh poster"
DJ_POSTER = ["rec", POSTER, "office_hours|2027-01-12|18:00:00|-|-|-|-|-|-|http://127.0.0.1:8199/w4c/poster.png|-|0|x|x"]
RS_POSTER = ["rec", POSTER, "office_hours|2027-01-12|18:00:00|-|-|-|-|-|-|-|-|0|x|x"]
OTHER = ["rec", "W4C1 md csv oh", "office_hours|2027-01-10|18:00:00|Asha|-|-|-|-|-|-|-|1|x|x"]


def audit(title):
    return ["sal", title, f"MEDIA_CONTENT_IMPORT|{ME}|media_content"]


class ImportPoster(unittest.TestCase):
    def judge(self, dj_rows, rs_rows, rs_body=None):
        dj, rs = env(["Bulk import completed."], {"success_count": 2}), env(["Bulk import completed."],
                                                                            rs_body or {"success_count": 2})
        return rules_media.import_poster(imp_req(), dj, rs, rows(dj_rows, rs_rows), CTX)

    def test_the_poster_cell_and_audit_rows_alone_are_intended(self):
        got = self.judge([DJ_POSTER, OTHER], [RS_POSTER, OTHER, audit(POSTER), audit(OTHER[1])])
        self.assertIsNotNone(got)

    def test_another_field_or_a_missing_audit_row_is_not(self):
        changed = ["rec", OTHER[1], OTHER[2].replace("Asha", "Ravi")]
        self.assertIsNone(self.judge([DJ_POSTER, OTHER], [RS_POSTER, changed, audit(POSTER), audit(OTHER[1])]))
        self.assertIsNone(self.judge([DJ_POSTER, OTHER], [RS_POSTER, OTHER, audit(POSTER)]))

    def test_a_poster_rust_also_stored_or_a_different_answer_is_not(self):
        self.assertIsNone(self.judge([DJ_POSTER, OTHER], [DJ_POSTER, OTHER, audit(POSTER), audit(OTHER[1])]))
        self.assertIsNone(self.judge([DJ_POSTER, OTHER], [RS_POSTER, OTHER, audit(POSTER), audit(OTHER[1])],
                                     {"success_count": 3}))


def fake_interns(db, query, *args):
    """The copies' answers to `rules_interns_live`'s three queries."""
    if "ORDER BY id LIMIT 1" in query:
        return [["team-pm", "2026-12-08"]] if args == ("u-admin",) else []
    if "is_verified" in query:
        assert db == "mu_parity_rs" and "COLLATE utf8mb4_bin" in query and "l.verified = 1" in query, query
        assert args == ("team-pm", "u-admin", "team-pm"), args
        return [["1", "0"]]
    assert db == "mu_parity_dj" and "MIN(created_at)" in query and "COMPLETED" in query, query
    return [["8", "2026-12-01", "0"]]


def overview(total=1, joined="2026-12-08", team="team-pm"):
    return {"team": {"id": team}, "join_date": joined, "total_interns": total, "completed_tasks": 0}


@mock.patch.object(rules_interns_live, "sql", fake_interns)
class OverviewLive(unittest.TestCase):
    def judge(self, dj_body, rs_body, user="u-admin", fields=(".response.total_interns", ".response.join_date")):
        req = {"method": "GET", "path": "/api/v1/dashboard/intern/overview/status/", "meta": {"user": user}}
        return rules_interns_live.r_overview_live(req, env([], dj_body), env([], rs_body),
                                                   [{"path": f} for f in fields], CTX)

    def test_the_callers_team_against_every_team_is_intended(self):
        self.assertIsNotNone(self.judge(overview(8, "2026-12-01"), overview()))

    def test_numbers_the_copies_do_not_give_are_refused(self):
        self.assertIsNone(self.judge(overview(8, "2026-12-01"), overview(2)))
        self.assertIsNone(self.judge(overview(8, "2026-12-02"), overview()))
        self.assertIsNone(self.judge(overview(7, "2026-12-01"), overview()))
        self.assertIsNone(self.judge(overview(8, "2026-12-01"), overview(team="team-x")))

    def test_another_field_or_a_caller_without_membership_is_refused(self):
        self.assertIsNone(self.judge(overview(8, "2026-12-01"), overview(), fields=(".response.status",)))
        self.assertIsNone(self.judge(overview(8, "2026-12-01"), overview(), user="u-none"))


def mentor(muid, company="C"):
    return {"muid": muid, "full_name": muid.upper(), "company": company}


def ig_csv_judge(dj_mentors, rs_mentors, order):
    head = ["id", "name", "media_content_links", "community_partners", "impact_projects", "mentors"]
    a = [head, ["g1", "AI", "[]", "[]", "[]", repr(dj_mentors)]]
    b = [head, ["g1", "AI", "[]", "[]", "[]", repr(rs_mentors)]]
    req = {"method": "GET", "path": "/api/v1/dashboard/ig/csv/", "name": "lf:r ig csv admin"}
    with mock.patch.object(rules_groups, "sql", lambda db, q, *a: [["g1", m] for m in order]):
        return rules_leftovers_sheets.ig_csv(req, {"status": 200, "json": {"<csv>": a}},
                                             {"status": 200, "json": {"<csv>": b}}, [{"path": ".<csv>[1][5]"}], CTX)


class IgCsvMentors(unittest.TestCase):
    def test_the_same_mentors_in_link_order_are_intended(self):
        self.assertIsNotNone(ig_csv_judge([mentor("b"), mentor("a")], [mentor("a"), mentor("b")], ["a", "b"]))

    def test_mentors_out_of_link_order_or_changed_are_not(self):
        self.assertIsNone(ig_csv_judge([mentor("a"), mentor("b")], [mentor("b"), mentor("a")], ["a", "b"]))
        self.assertIsNone(ig_csv_judge([mentor("b"), mentor("a")], [mentor("a"), mentor("b", "D")], ["a", "b"]))
        self.assertIsNone(ig_csv_judge([mentor("b")], [mentor("a"), mentor("b")], ["a", "b"]))


def genre(i):
    return {"id": i, "name": f"G {i}", "slug": f"g-{i}"}


def comics(genres, comic="c-d"):
    return {"status": 200, "json": {"response": {"data": [{"id": comic, "title": "d", "genres": genres}],
                                                 "pagination": {"count": 1, "totalPages": 1}}}}


def genre_judge(dj_genres, rs_genres, links, comic="c-d"):
    req = {"method": "GET", "path": "/api/v1/muComics/comics/", "meta": {"fx": {"comic": {"d": "c-d"}}}}
    diffs = [{"path": ".response.data[0].genres[0].name"}]
    with mock.patch.object(comics_rules_genres, "sql", lambda db, q, *a: [[g] for g in links]):
        return comics_rules_genres.embedded_genre_order(req, comics(dj_genres, comic), comics(rs_genres, comic),
                                                        diffs, CTX)


class ComicGenres(unittest.TestCase):
    def test_rusts_genres_in_link_order_are_intended(self):
        self.assertIsNotNone(genre_judge([genre("a"), genre("b")], [genre("b"), genre("a")], ["b", "a"]))

    def test_out_of_link_order_or_other_genres_are_not(self):
        self.assertIsNone(genre_judge([genre("b"), genre("a")], [genre("a"), genre("b")], ["b", "a"]))
        self.assertIsNone(genre_judge([genre("a"), genre("b")], [genre("b"), genre("c")], ["b", "c"]))

    def test_links_gone_accepts_a_setup_comic_only(self):
        self.assertIsNotNone(genre_judge([genre("a"), genre("b")], [genre("b"), genre("a")], []))
        self.assertIsNone(genre_judge([genre("a"), genre("b")], [genre("b"), genre("a")], [], comic="c-new"))


class ReadingTimeMask(unittest.TestCase):
    def test_last_read_at_is_each_servers_own_and_nothing_else_is(self):
        masks = [re.compile(m) for m in comics_writes.MASK]
        self.assertTrue(any(m.fullmatch(".response.data[0].last_read_at") for m in masks))
        self.assertFalse(any(m.fullmatch(".response.data[0].last_page_number") for m in masks))
        self.assertFalse(any(m.fullmatch(".response.data[0].last_chapter_id") for m in masks))


class TeamWriteStamps(unittest.TestCase):
    """The team writes that stamp the row answer its updated_at (and deactivated_at): each server's own clock, a
    second apart when the two requests straddle a second (the final run's seed 2 rename)."""

    class Any(str):
        """A fixture that answers every key, so the request list can be built without a database."""
        def __getitem__(self, key):
            return type(self)("x")

        def get(self, key, default=None):
            return type(self)("x")

    def masks(self):
        with mock.patch.dict(os.environ, {"SECRET_KEY": "test-key"}):  # signs the requests' tokens
            return self.masks_of_the_requests()

    def masks_of_the_requests(self):
        reqs = interns_manage_writes.im_write_requests(self.Any("x"), 1)
        return {r["name"]: r.get("mask") for r in reqs if r["name"].startswith("im:w team")}

    def test_the_writes_that_stamp_the_row_mask_their_times(self):
        stamped = {n for n, m in self.masks().items() if m == interns_manage_writes.STAMPED}
        self.assertEqual(stamped, {"im:w team edit own", "im:w team rename", "im:w team deactivate",
                                   "im:w team activate"})

    def test_a_second_apart_is_masked_and_nothing_else(self):
        def team(**k):
            return {"status": 200, "headers": {}, "json": {"response": {"name": "b", "updated_at": "T:53Z",
                                                                         "deactivated_at": None, **k}}}
        mask = interns_manage_writes.STAMPED
        self.assertEqual(compare(team(), team(updated_at="T:54Z"), mask), [])
        self.assertEqual(compare(team(deactivated_at="T:1Z"), team(deactivated_at="T:2Z"), mask), [])
        self.assertEqual([d["path"] for d in compare(team(), team(deactivated_at="T:2Z"), mask)],
                         [".response.deactivated_at"])
        self.assertEqual([d["path"] for d in compare(team(), team(name="c", updated_at="T:54Z"), mask)],
                         [".response.name"])


if __name__ == "__main__":
    unittest.main()
