#!/usr/bin/env python3
"""Tests for tools/roles_census.py and roles_census_report.py: python3 -m unittest tools/test_roles_census.py

The parsers read the real platform sources (so a change to the permission table that the census
cannot read fails here), the scanners read temporary trees, and the report is rendered from a
hand-made census. One test runs the whole census on the local `mu_test` database, read only.
"""

from __future__ import annotations

import doctest
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import roles_census as rc  # noqa: E402
import roles_census_report as rr  # noqa: E402

RULES_TEXT = '''
pub struct Rule {
    pub name: &'static str,
    pub everywhere: &'static [&'static str],
}
const PART: &[Rule] = &[
    Rule {
        permission: Permission::A,
        name: "a.read",
        everywhere: &[role::ADMINS],
        per_ig_lead: false,
        capability: None,
        django: "x",
    },
    Rule {
        permission: Permission::B,
        name: "b.write",
        everywhere: &[
            role::ADMINS,
            role::FELLOW,
        ],
        per_ig_lead: true,
        capability: Some(capability::kind::PUSH),
        django: "y",
    },
    Rule {
        permission: Permission::C,
        name: "c.staff",
        everywhere: role::STAFF,
        per_ig_lead: false,
        capability: None,
        django: "z",
    },
];
'''
ROLES = {"ADMINS": ["Admins"], "FELLOW": ["Fellow"], "STAFF": ["Campus Lead", "Enabler"]}


def load_tests(loader, tests, ignore):
    tests.addTests(doctest.DocTestSuite(rc))
    tests.addTests(doctest.DocTestSuite(rr))
    return tests


class Parsing(unittest.TestCase):
    def test_rules_read_lists_slices_and_capabilities_and_skip_the_struct(self):
        got = rc.rules([RULES_TEXT], ROLES, {"PUSH": ["Push Notifications"]})
        self.assertEqual([r["name"] for r in got], ["a.read", "b.write", "c.staff"])
        self.assertEqual(got[1]["everywhere"], ["Admins", "Fellow"])
        self.assertEqual(got[2]["everywhere"], ["Campus Lead", "Enabler"])
        self.assertEqual([r["per_ig_lead"] for r in got], [False, True, False])
        self.assertEqual([r["capability"] for r in got], [None, "Push Notifications", None])

    def test_a_slice_keeps_literals_and_unknown_names(self):
        self.assertEqual(rc.consts('pub const S: &[&str] = &["Lit", NOPE];')["S"], ["Lit", "NOPE"])

    def test_the_real_sources_parse_completely(self):
        role_rs = (rc.PLATFORM / "permission_role.rs").read_text()
        names, fixed = rc.consts(role_rs), rc.fixed_titles(role_rs)
        kinds = rc.consts((rc.PLATFORM / "capability_kind.rs").read_text())
        texts = [(rc.PLATFORM / f).read_text() for f in ("permission_rules.rs", "permission_rules_2.rs")]
        table = rc.rules(texts, names, kinds)
        self.assertEqual(len(table), sum(t.count("Rule {\n        permission:") for t in texts))
        self.assertGreaterEqual(len(table), 49)
        self.assertEqual(len(fixed), int(role_rs.split("pub const FIXED: [&str; ")[1].split("]")[0]))
        known = {t.casefold() for t in fixed}
        for rule in table:
            self.assertTrue(rule["everywhere"] or rule["capability"] or rule["per_ig_lead"], rule["name"])
            for title in rule["everywhere"]:
                self.assertIn(title.casefold(), known, f"{rule['name']}: {title} is not a resolved fixed title")
            if rule["capability"]:
                self.assertIn(rule["capability"], {v[0] for v in kinds.values()})
        self.assertEqual(len([k for k in names if k.endswith("_SUFFIX")]), 5)


class Classify(unittest.TestCase):
    FIXED = ["Admins", "Campus Lead"]
    SUFFIXES = [" IGLead", " CampusLead", " CampusIGLead"]

    def kind(self, title, execom=False, desc=""):
        return rc.classify(title, execom, desc, self.FIXED, self.SUFFIXES)

    def test_suffixes_match_whole_words_and_case_is_folded(self):
        self.assertEqual(self.kind("web CampusIGLead"), ("title-scoped", "web"))
        self.assertEqual(self.kind("WEB campuslead"), ("title-scoped", "WEB"))
        self.assertEqual(self.kind("campus lead"), ("fixed", ""))

    def test_a_bare_suffix_is_not_scoped(self):
        self.assertEqual(self.kind(" IGLead"), ("other", ""))

    def test_a_suffix_beats_a_member_label_and_execom(self):
        self.assertEqual(self.kind("ai IGLead", True, "ai Interest Group Member"), ("title-scoped", "ai"))

    def test_member_labels_execom_and_the_rest(self):
        self.assertEqual(self.kind("Web", False, "Web Interest Group Member"), ("ig-label", ""))
        self.assertEqual(self.kind("Web", True, "Web Interest Group Member"), ("execom", ""))
        self.assertEqual(self.kind("Web", False, "Web lead"), ("other", ""))
        self.assertEqual(self.kind("Admins", False, "Admins Interest Group Member"), ("fixed", ""))

    def test_grants_fold_titles(self):
        self.assertEqual(rc.grants_by_title([{"name": "a", "everywhere": ["X", "x"]}]), {"x": ["a", "a"]})


class Readers(unittest.TestCase):
    def test_quoted_titles_and_suffix_words_outside_packages_and_tests(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            files = {
                "src/auth.ts": 'const A = "Admins"; const B = `Campus Lead`;',
                "src/ig.py": 'title = f"{code} IGLead"',
                "src/plain.dart": "// Admins without quotes, CampusIGLead is another word",
                "src/notes.md": '"Admins"',
                "node_modules/x/index.js": '"Admins"',
                "test/a.py": '"Admins"',
                "src/auth_test.ts": '"Admins"',
                "lib/role.freezed.dart": '"Admins"',
                "bot/q.py": "SELECT * FROM user_role_link url",
                "bot/r.py": "user_role_links_view",
            }
            for rel, text in files.items():
                (root / rel).parent.mkdir(parents=True, exist_ok=True)
                (root / rel).write_text(text)
            got = rc.title_readers(root, ["Admins", "Campus Lead", "Mentor"], [" IGLead", "user_role_link"])
        self.assertEqual(got, {"Admins": ["src/auth.ts"], "Campus Lead": ["src/auth.ts"], "IGLead": ["src/ig.py"],
                               "user_role_link": ["bot/q.py"]})

    def test_rust_readers_skip_the_permission_table_and_tests(self):
        with tempfile.TemporaryDirectory() as tmp:
            crates = Path(tmp) / "crates"
            files = {
                "platform/src/permission_rules.rs": "role::ADMINS",
                "platform/src/session.rs": "let t = perms.roles(id).await; role::MENTOR",
                "orgs/src/merge.rs": "caps.grants(kind::MANAGE_ORGANIZATION); c.grants(capability::kind::LC_REPORTS)",
                "roles/src/system.rs": "role::ADMINS, role::ADMINS, role::IG_CAMPUS_LEAD_SUFFIX; myrole::X",
                "roles/src/system_tests.rs": "role::ADMINS",
                "server/tests/api/a.rs": "role::ADMINS",
            }
            for rel, text in files.items():
                (crates / rel).parent.mkdir(parents=True, exist_ok=True)
                (crates / rel).write_text(text)
            got = rc.rust_readers(crates)
        self.assertEqual(got, {".roles(": ["crates/platform/src/session.rs"],
                               "role::MENTOR": ["crates/platform/src/session.rs"],
                               "role::ADMINS": ["crates/roles/src/system.rs"],
                               "role::IG_CAMPUS_LEAD_SUFFIX": ["crates/roles/src/system.rs"],
                               "grants(kind::LC_REPORTS)": ["crates/orgs/src/merge.rs"],
                               "grants(kind::MANAGE_ORGANIZATION)": ["crates/orgs/src/merge.rs"]})


class Sql(unittest.TestCase):
    def test_only_local_copies_and_only_selects(self):
        with mock.patch.object(rc.subprocess, "run") as run:
            for db in ("mulearn", "mu_bench", "prod"):
                with self.assertRaises(SystemExit):
                    rc.sql(db, "SELECT 1")
            with self.assertRaises(SystemExit):
                rc.sql("mu_dev", "DELETE FROM role")
            run.assert_not_called()

    def test_rows_split_on_tabs(self):
        done = mock.Mock(stdout="a\tb\n\nc\td\n")
        with mock.patch.object(rc.subprocess, "run", return_value=done) as run:
            self.assertEqual(rc.sql("mu_test_x", "  select 1"), [["a", "b"], ["c", "d"]])
        self.assertEqual(run.call_args.args[0][2:4], ["sql", "mu_test_x"])


class AgainstTheTestDatabase(unittest.TestCase):
    """The whole census on the local `mu_test` database (read only), checked against counts taken
    by separate queries."""

    def test_counts_agree_with_the_tables(self):
        db = os.environ.get("MULEARN_RS_TEST_DB", "mu_test")
        got = rc.census(db, [])
        one = lambda q: int(rc.sql(db, q)[0][0])  # noqa: E731
        self.assertEqual(len(got["roles"]), one("SELECT COUNT(*) FROM role"))
        self.assertEqual(rr.total(got["roles"], "total"),
                         one("SELECT COUNT(*) FROM user_role_link") - int(got["orphans"][0]))
        self.assertEqual(rr.total(got["roles"], "held"), one(
            f"SELECT COUNT(*) FROM user_role_link l JOIN role r ON r.id = l.role_id WHERE {rc.HELD}"))
        self.assertEqual(sum(int(n) for _, _, n in got["dynamic_role"]), one("SELECT COUNT(*) FROM dynamic_role"))
        for r in got["roles"]:
            scoped = r["kind"] == "title-scoped"
            self.assertEqual(r["scope"] in ("group", "cluster"), scoped, r["title"])
            self.assertEqual(isinstance(r["group_known"], bool), scoped, r["title"])
        self.assertIn(".roles(", got["rust"])
        self.assertIn("## Every role", rr.render(got))


def role(title, kind, detail="", grants=0, held=0, **counts):
    row = {"id": "11111111-2222-3333-4444-555555555555", "title": title, "kind": kind, "detail": detail,
           "group_known": None, "grants": grants, "held": held, "total": held}
    row.update({k: counts.get(k, 0) for k in ("unverified", "revoked", "inactive", "with_ig")})
    return row


CENSUS = {
    "db": "mu_dev", "date": "2026-12-27", "commit": "abc1234", "fixed": ["Admins", "Mentor", "Pre Member"],
    "suffixes": [" IGLead"],
    "roles": [role("Admins", "fixed", grants=2, held=3), role("Mentor", "fixed", grants=1, held=1, unverified=4),
              {**role("web IGLead", "title-scoped", "web", held=2, with_ig=1), "scope": "group", "group_known": True},
              {**role("zz ClusterIGLead", "title-scoped", "zz"), "scope": "cluster", "group_known": False},
              role("Web", "ig-label", held=5), role("Treasurer", "execom"), role("Old", "other", revoked=2)],
    "grants": {"admins": ["a.read", "b.write"], "mentor": ["m.read"]},
    "table": [{"name": "a.read", "everywhere": ["Admins"], "per_ig_lead": False, "capability": None},
              {"name": "b.write", "everywhere": ["Admins"], "per_ig_lead": True, "capability": "Push Notifications"}],
    "several": [["1", "7"], ["2", "3"]], "duplicates": ["1", "2"], "orphans": ["0", "4"],
    "dynamic_role": [["Push Notifications", "Mentor", "1"]], "dynamic_user": [["Error Log", "2"]],
    "rust": {"role::ADMINS": ["crates/roles/src/a.rs"], ".roles(": ["crates/roles/src/a.rs", "crates/x/src/b.rs"]},
    "readers": [("app", "dev ac88145", {"Admins": ["lib/a.dart", "lib/b.dart"], "IGLead": ["lib/a.dart"]}),
                ("bot", "", {})],
}


class Report(unittest.TestCase):
    def setUp(self):
        self.page = rr.render(CENSUS)

    def test_the_summary_adds_every_role(self):
        self.assertIn("| Role links | 11 |", self.page)
        self.assertIn("| … that grant (verified, active, not revoked) | 11 |", self.page)
        self.assertIn("| … waiting for verification | 4 |", self.page)
        self.assertIn("| … revoked | 2 |", self.page)
        self.assertIn("| … title-scoped | 2 |", self.page)
        self.assertIn("| Duplicate links (same person, role and group): groups, extra rows | 1, 2 |", self.page)
        self.assertIn("| Links to a missing role, to a missing person | 0, 4 |", self.page)
        self.assertIn("| Capability grants to roles (`dynamic_role`) | 1 |", self.page)
        self.assertIn("| Capability grants to people (`dynamic_user`) | 2 |", self.page)

    def test_fixed_titles_show_missing_rows_and_grants(self):
        self.assertIn("| Admins | yes | 3 | `a.read`, `b.write` |", self.page)
        self.assertIn("| Pre Member | **no row** | 0 | nothing named in the table |", self.page)
        self.assertIn('`"{code} IGLead"` also grants: `b.write`.', self.page)

    def test_scoped_titles_flag_unknown_groups(self):
        self.assertIn("| web IGLead | group (`interest_group.code`) | `web` | yes | 2 | 1 |", self.page)
        self.assertIn("| zz ClusterIGLead | cluster (`interest_group.category`) | `zz` | **no match** | 0 | 0 |", self.page)

    def test_capabilities_several_and_idle_roles(self):
        self.assertIn("| Push Notifications | `b.write` |", self.page)
        self.assertIn("| Push Notifications | Mentor | 1 |", self.page)
        self.assertIn("| 2 | 3 |", self.page)
        idle = self.page.split("## Roles that grant nothing")[1].split("##")[0]
        self.assertIn("| Treasurer | execom | 0 |", idle)
        self.assertIn("| Old | other | 0 |", idle)
        self.assertNotIn("Admins", idle)

    def test_rust_readers_and_scoped_grants_in_the_role_list(self):
        self.assertIn("| `.roles(` | 2 | `crates/roles/src/a.rs`, `crates/x/src/b.rs` |", self.page)
        self.assertIn("| web IGLead | title-scoped (`web`) | in its group | 2 |", self.page)
        self.assertIn("| Admins | fixed | 2 | 3 |", self.page)

    def test_readers_count_distinct_files(self):
        self.assertIn("### app (dev ac88145): 2 files", self.page)
        self.assertIn("| `Admins` | 2 | `lib/a.dart`, `lib/b.dart` |", self.page)
        self.assertIn("### bot (not a git checkout): 0 files\n\nNo file names a role title.", self.page)

    def test_the_page_names_its_source_and_never_an_id(self):
        self.assertTrue(self.page.startswith("# Roles census: `mu_dev`, 2026-12-27"))
        self.assertIn("**This is dev-clone data.**", self.page)
        self.assertNotIn("11111111-2222", self.page)

    def test_empty_parts_say_so(self):
        page = rr.render({**CENSUS, "roles": [], "several": [], "dynamic_role": [], "dynamic_user": [], "readers": [],
                          "rust": {}})
        self.assertIn("## Rust code that reads role titles", page)
        self.assertIn("## Titles that name an interest group\n\nNone.", page)
        self.assertIn("Nobody holds an access role.", page)
        self.assertIn("Granted to roles (`dynamic_role`):\n\nNo rows.", page)
        self.assertNotIn("## Who reads role titles", page)


if __name__ == "__main__":
    unittest.main()
