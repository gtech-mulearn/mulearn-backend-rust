#!/usr/bin/env python3
"""Tests for tools/merge_seed.py: python3 -m unittest tools/test_merge_seed.py

The SQL it writes is checked as text; one test merges two small databases in the local MySQL
container (mu_test_merge_tg and mu_test_merge_st, dropped afterwards) and checks every rule.
"""

from __future__ import annotations

import doctest
import os
import subprocess
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import merge_seed as ms  # noqa: E402
from paritylib.core import DEVCLONE, sql  # noqa: E402

ROLE = ms.Table("role", "id", "char(36)", ["id", "title", "created_by"], {"uq_title": ("title",)},
                {"created_by": "user"})


def load_tests(loader, tests, ignore):
    tests.addTests(doctest.DocTestSuite(ms))
    return tests


class Order(unittest.TestCase):
    def test_a_real_cycle_is_refused(self):
        t = {"a": ms.Table("a", "id", "char(36)", ["id"], fks={"b_id": "b"}),
             "b": ms.Table("b", "id", "char(36)", ["id"], fks={"a_id": "a"})}
        with self.assertRaises(SystemExit):
            ms.order(t)

    def test_bookkeeping_cycles_are_not_cycles(self):
        t = {"user": ms.Table("user", "id", "char(36)", ["id"], fks={"district_id": "district"}),
             "district": ms.Table("district", "id", "char(36)", ["id"], fks={"updated_by_id": "user"})}
        self.assertEqual(ms.order(t), ["district", "user"])


class Statements(unittest.TestCase):
    def test_unique_keys_compare_with_equals_and_natural_keys_null_safe(self):
        out = "\n".join(ms.statements(ROLE, "st", "tg", ("title", "created_by")))
        self.assertIn("x.`title` = y.`title`", out)
        self.assertIn("x.`title` <=> y.`title` AND x.`created_by` <=> y.`created_by`", out)

    def test_bookkeeping_references_wait_for_the_last_pass(self):
        out = ms.statements(ROLE, "st", "tg")
        self.assertFalse([s for s in out if "_merge_user" in s])
        self.assertEqual(ms.bookkeeping_statements({"role": ROLE}, "st", "tg"),
                         ["UPDATE `tg`.`role` x JOIN `st`.`_merge_user` p ON x.`created_by` = p.old "
                          "SET x.`created_by` = p.new"])

    def test_parent_references_are_rewritten_before_keys_are_compared(self):
        link = ms.Table("link", "id", "char(36)", ["id", "user_id"], {"uq": ("user_id",)}, {"user_id": "user"})
        out = ms.statements(link, "st", "tg")
        rewrite = next(i for i, s in enumerate(out) if s.startswith("UPDATE `st`.`link` x JOIN `st`.`_merge_user`"))
        compare = next(i for i, s in enumerate(out) if "JOIN `tg`.`link` y" in s)
        self.assertLess(rewrite, compare)

    def test_integer_keys_shift_past_the_target_and_uuid_keys_do_not(self):
        media = ms.Table("media", "id", "bigint", ["id"])
        self.assertIn("UPDATE `st`.`media` SET `id` = `id` + @shift ORDER BY `id` DESC", ms.statements(media, "st", "tg"))
        self.assertFalse([s for s in ms.statements(ROLE, "st", "tg") if "@shift" in s])

    def test_only_test_databases_are_accepted(self):
        for stage, target in (("mu_dev", "mu_test_x"), ("mu_test_x", "mu_bench"), ("mu_test_x", "mu_test_x")):
            with self.assertRaises(SystemExit):
                ms.merge(stage, target, ["role"])


def mysql(db: str, script: str) -> None:
    subprocess.run(["bash", str(DEVCLONE), "sql", db, "--default-character-set=utf8mb4"], input=script,
                   check=True, capture_output=True, text=True)


def reachable() -> bool:
    try:
        mysql("mysql", "SELECT 1;")
        return True
    except (subprocess.CalledProcessError, FileNotFoundError):
        return False


SCHEMA = """
CREATE TABLE user (id CHAR(36) PRIMARY KEY, email VARCHAR(100) NOT NULL, discord_id VARCHAR(30) NULL,
  district_id CHAR(36) NULL, UNIQUE KEY uq_email (email), UNIQUE KEY uq_discord (discord_id));
CREATE TABLE level (id CHAR(36) PRIMARY KEY, level_order INT NOT NULL, name VARCHAR(20) NOT NULL);
CREATE TABLE role (id CHAR(36) PRIMARY KEY, title VARCHAR(50) NOT NULL, code VARCHAR(10) NOT NULL,
  created_by CHAR(36) NOT NULL, UNIQUE KEY uq_title (title), UNIQUE KEY uq_code (code),
  FOREIGN KEY (created_by) REFERENCES user (id));
CREATE TABLE user_role_link (id CHAR(36) PRIMARY KEY, user_id CHAR(36) NOT NULL, role_id CHAR(36) NOT NULL,
  UNIQUE KEY uq_link (user_id, role_id), FOREIGN KEY (user_id) REFERENCES user (id),
  FOREIGN KEY (role_id) REFERENCES role (id));
CREATE TABLE media (id BIGINT PRIMARY KEY, role_id CHAR(36) NOT NULL, FOREIGN KEY (role_id) REFERENCES role (id));
"""


@unittest.skipUnless(reachable(), "the local mulearn-mysql container is not running")
class MergeTwoDatabases(unittest.TestCase):
    TG, ST = "mu_test_merge_tg", "mu_test_merge_st"

    def setUp(self):
        for db in (self.TG, self.ST):
            mysql("mysql", f"DROP DATABASE IF EXISTS {db}; CREATE DATABASE {db};")
            mysql(db, SCHEMA)
        mysql(self.TG, """
            INSERT INTO user VALUES ('u-dev', 'dev@x.org', NULL, NULL);
            INSERT INTO level VALUES ('l-dev', 1, 'lvl1');
            INSERT INTO role VALUES ('r-admins', 'Admins', 'ADM', 'u-dev');
            INSERT INTO media VALUES (1, 'r-admins');""")
        # The seeded world: its own Admins (same title) and a Boss with the Admins code (so both are the dev
        # Admins, and the seed user's two links to them become one), a user whose email is the dev user's, a
        # NULL discord id like the dev user's (NULLs never collide), "Level 1" for lvl1, and a media row whose
        # id 1 is taken in the target. l-dev is the dev row itself (the stage is a copy): neither merged nor added.
        mysql(self.ST, """
            SET foreign_key_checks = 0;
            INSERT INTO user VALUES ('u-seed', 'seed@x.org', NULL, NULL), ('u-twin', 'DEV@x.org', 'd-1', NULL);
            INSERT INTO level VALUES ('l-dev', 1, 'lvl1'), ('l-seed', 1, 'Level 1'), ('l-seed2', 2, 'Level 2');
            INSERT INTO role VALUES ('r-seed-admins', 'Admins', 'SA1', 'u-seed'), ('r-mentor', 'Mentor', 'MEN', 'u-twin'),
                                    ('r-boss', 'Boss', 'ADM', 'u-seed');
            INSERT INTO user_role_link VALUES ('k-1', 'u-seed', 'r-seed-admins'), ('k-2', 'u-twin', 'r-mentor'),
                                              ('k-3', 'u-seed', 'r-boss');
            INSERT INTO media VALUES (1, 'r-seed-admins'), (2, 'r-mentor');""")
        self.addCleanup(lambda: mysql("mysql", f"DROP DATABASE IF EXISTS {self.TG}; DROP DATABASE IF EXISTS {self.ST};"))
        self.natural = ms.NATURAL
        ms.NATURAL = {"level": ("level_order",)}
        self.addCleanup(lambda: setattr(ms, "NATURAL", self.natural))

    def rows(self, query: str) -> list[list[str]]:
        return sql(self.TG, query)

    def test_dev_rows_stay_and_seeded_rows_merge_or_join(self):
        report = {name: rest for name, *rest in ms.merge(self.ST, self.TG, ["user", "level", "role", "user_role_link", "media"])}
        # (stage rows, merged into existing rows, rows added)
        self.assertEqual(report["user"], [2, 1, 1])
        self.assertEqual(report["level"], [3, 1, 1])
        self.assertEqual(report["role"], [3, 2, 1])
        self.assertEqual(report["user_role_link"], [3, 1, 2])
        self.assertEqual(report["media"], [2, 0, 2])
        self.assertEqual(self.rows("SELECT id, email, discord_id FROM user ORDER BY id"),
                         [["u-dev", "dev@x.org", "NULL"], ["u-seed", "seed@x.org", "NULL"]])
        self.assertEqual(self.rows("SELECT id, name FROM level ORDER BY level_order"), [["l-dev", "lvl1"], ["l-seed2", "Level 2"]])
        # One Admins only; the Mentor role's creator was the dev user's twin, so it is the dev user now.
        self.assertEqual(self.rows("SELECT id, title, created_by FROM role ORDER BY title"),
                         [["r-admins", "Admins", "u-dev"], ["r-mentor", "Mentor", "u-dev"]])
        self.assertEqual(self.rows("SELECT user_id, role_id FROM user_role_link ORDER BY user_id"),
                         [["u-dev", "r-mentor"], ["u-seed", "r-admins"]])
        self.assertEqual(self.rows("SELECT id, role_id FROM media ORDER BY id"),
                         [["1", "r-admins"], ["2", "r-admins"], ["3", "r-mentor"]])
        self.assertEqual(sql(self.ST, f"SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = '{self.ST}' "
                                      "AND table_name LIKE '\\_merge\\_%'"), [["0"]])


if __name__ == "__main__":
    unittest.main()
