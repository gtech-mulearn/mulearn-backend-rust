"""Tests for tools/e2e_personas.py and tools/e2e_pages.py with the database replaced by a fake that answers by query."""

from __future__ import annotations

import doctest
import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import e2e_pages
import e2e_personas


def load_tests(loader, tests, ignore):
    tests.addTests(doctest.DocTestSuite(e2e_personas))
    tests.addTests(doctest.DocTestSuite(e2e_pages))
    return tests


class FakeDb:
    """Answers run_sql by the first rule whose text occurs in the query; records every query."""

    def __init__(self, rules: list[tuple[str, list[list[str]]]]):
        self.rules, self.queries = rules, []

    def __call__(self, db: str, query: str) -> list[list[str]]:
        self.queries.append(query)
        for text, rows in self.rules:
            if text in query:
                return rows
        return []


def holder(uid: str, muid: str, title: str, roles: int, seeded: bool) -> list[str]:
    return [uid, muid, "Name", title, str(roles), "1" if seeded else "0"]


class Pick(unittest.TestCase):
    def setUp(self):
        self.personas = e2e_personas.PERSONAS
        e2e_personas.PERSONAS = [
            ("learner", "Learner", "r.title = 'Student'", "x"),
            ("mentor", "Mentor", "r.title = 'Mentor'", "x"),
            ("fellow", "Fellow", "r.title = 'Fellow'", "x"),
            ("tech_team", "Tech Team", "r.title = 'Tech Team'", "x"),
        ]

    def tearDown(self):
        e2e_personas.PERSONAS = self.personas

    def test_holders_are_picked_once_and_missing_roles_reported(self):
        db = FakeDb([("r.title = 'Student'", [holder("u1", "a@mulearn", "Student", 1, True)]),
                     ("r.title = 'Mentor'", [holder("u1", "a@mulearn", "Mentor", 2, True),
                                             holder("u2", "b@mulearn", "Mentor", 2, False)]),
                     ("= 'Student'\n", [])])
        with mock.patch.object(e2e_personas, "run_sql", db):
            got = {p["key"]: p for p in e2e_personas.pick("mu_test_x")}
        self.assertEqual(got["learner"]["user_id"], "u1")
        self.assertEqual((got["mentor"]["user_id"], got["mentor"]["seeded"]), ("u2", False))  # u1 already used
        self.assertTrue(got["fellow"]["missing"] and got["tech_team"]["missing"])  # no student to grant to

    def test_inactive_or_revoked_links_never_count_and_campus_personas_need_a_verified_college(self):
        plain = e2e_personas.candidates_query("r.title = 'Mentor'")
        campus = e2e_personas.candidates_query("r.title = 'Campus Lead'", campus=True)
        for q in (plain, campus):
            self.assertIn("l.is_active = 1 AND l.revoked_at IS NULL", q)
        self.assertNotIn("user_organization_link m", plain)
        self.assertIn("m.verified = 1 AND c.org_type = 'College'", campus)

    def test_only_campus_personas_ask_for_the_college(self):
        e2e_personas.PERSONAS = [("campus_lead", "Campus Lead", "r.title = 'Campus Lead'", "x"),
                                 ("mentor", "Mentor", "r.title = 'Mentor'", "x")]
        db = FakeDb([])
        with mock.patch.object(e2e_personas, "run_sql", db):
            e2e_personas.pick("mu_test_x")
        lead = [q for q in db.queries if "'Campus Lead'" in q]
        mentor = [q for q in db.queries if "'Mentor'" in q]
        self.assertTrue(lead and all("user_organization_link m" in q for q in lead))
        self.assertTrue(mentor and not any("user_organization_link m" in q for q in mentor))

    def test_a_granted_role_is_reused_on_a_rerun_and_granted_once_otherwise(self):
        db = FakeDb([("r.title = 'Fellow' ORDER", [["role-f", "Fellow"]]),
                     ("WHERE r.title = 'Fellow'", []),
                     ("r.title = 'Fellow'", [holder("u5", "f@mulearn", "Fellow", 2, True)]),
                     ("SELECT r.title FROM role r WHERE r.title = 'Tech Team'", [["Tech Team"]]),
                     ("u.email LIKE '%@example.test' AND u.suspended_at IS NULL AND u.id NOT IN",
                      [["u9", "s@mulearn", "Student Nine"]])])
        with mock.patch.object(e2e_personas, "run_sql", db):
            got = {p["key"]: p for p in e2e_personas.pick("mu_test_x")}
        self.assertEqual((got["fellow"]["user_id"], got["fellow"]["granted"]), ("u5", True))
        self.assertEqual((got["tech_team"]["user_id"], got["tech_team"]["role"]), ("u9", "Tech Team"))
        inserts = [q for q in db.queries if q.lstrip().startswith("INSERT INTO user_role_link")]
        self.assertEqual(len(inserts), 1)
        self.assertIn("'u9'", inserts[0])
        self.assertIn("r.title = 'Tech Team'", inserts[0])

    def test_a_campus_role_nobody_holds_with_a_college_is_granted_to_a_verified_student(self):
        e2e_personas.PERSONAS = [("lead_enabler", "Lead Enabler", "r.title = 'Lead Enabler'", "x"),
                                 ("intern", "Intern", "r.title = 'Intern'", "x")]
        db = FakeDb([("SELECT r.title FROM role r WHERE r.title = 'Lead Enabler'", [["Lead Enabler"]]),
                     ("SELECT r.title FROM role r WHERE r.title = 'Intern'", [["Intern"]]),
                     ("u.id NOT IN", [["u3", "s@mulearn", "S"]])])
        with mock.patch.object(e2e_personas, "run_sql", db):
            got = {p["key"]: p for p in e2e_personas.pick("mu_test_x")}
        self.assertEqual((got["lead_enabler"]["user_id"], got["lead_enabler"]["granted"]), ("u3", True))
        self.assertTrue(got["intern"]["missing"] and "reason" not in got["intern"])  # not a campus role: no grant
        students = [q for q in db.queries if "u.id NOT IN" in q]
        self.assertTrue(students and all("uol.verified = 1" in q for q in students))
        inserts = [q for q in db.queries if q.lstrip().startswith("INSERT INTO user_role_link")]
        self.assertEqual(len(inserts), 1)
        self.assertIn("r.title = 'Lead Enabler'", inserts[0])

    def test_a_dev_account_with_many_roles_does_not_count_as_granted(self):
        db = FakeDb([("r.title = 'Fellow'", [holder("u7", "d@mulearn", "Fellow", 5, False)]),
                     ("SELECT r.title FROM role r WHERE r.title = 'Fellow'", [["Fellow"]]),
                     ("u.id NOT IN", [["u8", "s@mulearn", "S"]])])
        with mock.patch.object(e2e_personas, "run_sql", db):
            got = {p["key"]: p for p in e2e_personas.pick("mu_test_x")}
        self.assertEqual(got["fellow"]["user_id"], "u8")
        self.assertEqual((got["tech_team"].get("missing"), got["tech_team"].get("reason")), (True, "no such role"))
        self.assertFalse(any(q.lstrip().startswith("INSERT") and "Tech Team" in q for q in db.queries))


class Passwords(unittest.TestCase):
    def test_each_chosen_account_gets_its_own_hashed_password(self):
        db = FakeDb([])
        people = [{"key": "a", "user_id": "u1"}, {"key": "b", "missing": True}, {"key": "c", "user_id": "u3"}]
        with mock.patch.object(e2e_personas, "run_sql", db):
            e2e_personas.set_passwords("mu_test_x", people)
        self.assertNotIn("password", people[1])
        self.assertNotEqual(people[0]["password"], people[2]["password"])
        self.assertEqual(len(db.queries), 2)
        for q, p in zip(db.queries, (people[0], people[2])):
            self.assertIn("pbkdf2_sha256$600000$", q)
            self.assertIn(f"id = '{p['user_id']}'", q)
            self.assertNotIn(p["password"], q)

    def test_main_refuses_a_database_that_is_not_a_test_copy(self):
        with mock.patch("sys.argv", ["e2e_personas.py", "--db", "mu_dev"]):
            with self.assertRaises(SystemExit) as ctx:
                e2e_personas.main()
        self.assertIn("refusing mu_dev", str(ctx.exception))

    def test_admin_is_read_never_changed(self):
        db = FakeDb([("muid = 'admin@mulearn'", [["a1", "Dev Admin"]])])
        with mock.patch.object(e2e_personas, "run_sql", db):
            got = e2e_personas.admin("mu_test_x")
        self.assertEqual((got["user_id"], got["password_env"]), ("a1", "E2E_ADMIN_PASSWORD"))
        self.assertTrue(all(q.lstrip().startswith("SELECT") for q in db.queries))
        with mock.patch.object(e2e_personas, "run_sql", FakeDb([])), self.assertRaises(SystemExit):
            e2e_personas.admin("mu_test_x")


class Pages(unittest.TestCase):
    def test_routes_are_listed_and_segments_filled_or_skipped_with_a_reason(self):
        with tempfile.TemporaryDirectory() as tmp:
            app = Path(tmp) / "src" / "app"
            for route in ("(auth)/login", "(dashboard)/dashboard/events/[id]", "(dashboard)/dashboard/campus/[id]",
                          "(dashboard)/dashboard/learning-circle/[id]/meeting/[meet_id]", "(x)/odd/[slug]"):
                (app / route).mkdir(parents=True)
                (app / route / "page.tsx").write_text("export default 1")
            db = FakeDb([("FROM events", [["ev1"]]), ("FROM circle_meeting_log", [["c1", "m1"]]),
                         ("FROM organization", [])])
            with mock.patch.object(e2e_pages, "run_sql", db):
                got = {p["route"]: p for p in e2e_pages.pages(Path(tmp), "mu_test_x")}
        self.assertEqual(got["/login"]["url"], "/login")
        self.assertEqual(got["/dashboard/events/[id]"]["url"], "/dashboard/events/ev1")
        self.assertEqual(got["/dashboard/learning-circle/[id]/meeting/[meet_id]"]["url"],
                         "/dashboard/learning-circle/c1/meeting/m1")
        self.assertEqual(got["/dashboard/campus/[id]"]["skipped"], "no row on this database")
        self.assertEqual(got["/odd/[slug]"]["skipped"], "no sample query")

    def test_main_writes_the_list_and_refuses_other_databases(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / "pages.json"
            with mock.patch.object(e2e_pages, "pages", return_value=[{"route": "/", "url": "/"}]), \
                    mock.patch("sys.argv", ["e2e_pages.py", "--db", "mu_test_x", "--out", str(out)]):
                self.assertEqual(e2e_pages.main(), 0)
            self.assertEqual(json.loads(out.read_text()), [{"route": "/", "url": "/"}])
            with mock.patch("sys.argv", ["e2e_pages.py", "--db", "mu_parity_x"]), self.assertRaises(SystemExit):
                e2e_pages.main()


class Output(unittest.TestCase):
    def test_the_logins_file_is_private(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / ".auth" / "personas.json"
            with mock.patch.object(e2e_personas, "admin", return_value={"key": "admin", "muid": "admin@mulearn",
                                                                         "role": "Admins"}), \
                    mock.patch.object(e2e_personas, "pick", return_value=[]), \
                    mock.patch.object(e2e_personas, "set_passwords"), \
                    mock.patch("sys.argv", ["e2e_personas.py", "--db", "mu_test_x", "--out", str(out)]):
                e2e_personas.main()
            self.assertEqual(os.stat(out).st_mode & 0o777, 0o600)


if __name__ == "__main__":
    unittest.main()
