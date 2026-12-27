#!/usr/bin/env python3
"""Census of roles and role links: step 1 of the roles-as-data plan.

    python3 -B tools/roles_census.py [--db mu_dev] [--repo NAME=DIR ...] > docs/roles/census-<date>.md

Reads only, and only a local copy (mu_dev, mu_test*, mu_parity*; never a remote database). It
reports every role with its links by state, the roles that carry an interest group in their
title, the capability grants, duplicate and orphan links, how many people hold more than one
access role, and, for each repository given, which files name which role title.

Role titles, capability kinds and the permission table are read from crates/platform/src, so
the census cannot drift from the code. It prints counts and role titles only: no person is named.
"""

import argparse
import os
import re
import subprocess
import sys
from datetime import date
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent
PLATFORM = REPO / "crates" / "platform" / "src"
DEVCLONE = REPO.parent / "_worktrees" / ".tools" / "devclone.sh"
# The server's own condition for a link that grants (platform::held_link!).
HELD = "l.verified = 1 AND l.is_active = 1 AND l.revoked_at IS NULL"
MEMBER_LABEL_TAIL = " Interest Group Member"
SOURCE_SUFFIXES = (".py", ".dart", ".ts", ".tsx", ".js", ".jsx")
SKIP_DIRS = {"node_modules", ".git", "build", ".dart_tool", "dist", ".next", "venv", ".venv", "migrations", "target"}
GENERATED = (".g.dart", ".freezed.dart")
# Tables a client may read itself, beside the API.
TABLE_WORDS = ("user_role_link", "dynamic_role", "dynamic_user")


def consts(text: str) -> dict[str, list[str]]:
    """Each `pub const NAME` of a Rust file that is a string or a slice of strings, as its titles.
    Slice items naming another constant of the file are expanded.

    >>> consts('pub const A: &str = "Admins";\\npub const B: &str = "Bee";\\npub const S: &[&str] = &[A, B];')
    {'A': ['Admins'], 'B': ['Bee'], 'S': ['Admins', 'Bee']}
    """
    out = {k: [v] for k, v in re.findall(r'pub const ([A-Z_0-9]+): &str = "([^"]*)";', text)}
    for name, items in re.findall(r"pub const ([A-Z_0-9]+): &\[&str\] = &\[(.*?)\];", text, re.S):
        out[name] = [t for item in re.findall(r'"[^"]*"|[A-Z_0-9]+', items)
                     for t in ([item.strip('"')] if item.startswith('"') else out.get(item, [item]))]
    return out


def fixed_titles(text: str) -> list[str]:
    """The titles listed in `pub const FIXED: [&str; N] = [...]`.

    >>> fixed_titles('pub const FIXED: [&str; 2] = [\\n    "Admins",\\n    "Fellow",\\n];')
    ['Admins', 'Fellow']
    """
    block = re.search(r"pub const FIXED: \[&str; \d+\] = \[(.*?)\];", text, re.S)
    return re.findall(r'"([^"]+)"', block.group(1)) if block else []


def rules(texts: list[str], roles: dict[str, list[str]], kinds: dict[str, list[str]]) -> list[dict]:
    """Each `Rule { permission: .. }` of the permission table: its name, the titles that grant it
    everywhere, whether `"{code} IGLead"` grants it in that group, and its capability type."""
    out = []
    for text in texts:
        for body in re.findall(r"Rule \{\s*permission: Permission::\w+,(.*?)\n\s*\},", text, re.S):
            every = re.search(r"everywhere: (&\[.*?\]|role::[A-Z_0-9]+)", body, re.S)
            titles = [t for name in re.findall(r"role::([A-Z_0-9]+)", every.group(1) if every else "")
                      for t in roles.get(name, [name])]
            cap = re.search(r"capability: Some\(capability::kind::([A-Z_0-9]+)\)", body)
            out.append({"name": re.search(r'name: "([^"]+)"', body).group(1), "everywhere": titles,
                        "per_ig_lead": "per_ig_lead: true" in body,
                        "capability": kinds.get(cap.group(1), [cap.group(1)])[0] if cap else None})
    return out


def grants_by_title(table: list[dict]) -> dict[str, list[str]]:
    """Title (case folded) -> the permission names it grants everywhere, in table order.

    >>> grants_by_title([{"name": "a.b", "everywhere": ["Admins"]}, {"name": "c.d", "everywhere": ["admins", "X"]}])
    {'admins': ['a.b', 'c.d'], 'x': ['c.d']}
    """
    out: dict[str, list[str]] = {}
    for rule in table:
        for title in rule["everywhere"]:
            out.setdefault(title.casefold(), []).append(rule["name"])
    return out


def classify(title: str, execom: bool, description: str, fixed: list[str], suffixes: list[str]) -> tuple[str, str]:
    """(kind, detail) of one role, first match wins:
    `title-scoped` (ends with a suffix the code reads; detail is the group code before it),
    `fixed` (one of the code's fixed titles), `ig-label` (the member label Django makes with an
    interest group, as `role::is_member_label` decides), `execom`, `other`.
    Titles compare case folded, as the database collation does.

    >>> classify("web IGLead", False, "", ["Admins"], [" IGLead"])
    ('title-scoped', 'web')
    >>> classify("ADMINS", False, "", ["Admins"], [" IGLead"])
    ('fixed', '')
    >>> classify("Web", False, "Web Interest Group Member", ["Admins"], [])
    ('ig-label', '')
    """
    folded = title.casefold()
    for suffix in suffixes:  # no suffix the code reads ends another (" IGLead" vs " CampusIGLead")
        if folded.endswith(suffix.casefold()) and len(folded) > len(suffix):
            return "title-scoped", title[: -len(suffix)]
    if folded in {f.casefold() for f in fixed}:
        return "fixed", ""
    if not execom and description.endswith(MEMBER_LABEL_TAIL):
        return "ig-label", ""
    return ("execom", "") if execom else ("other", "")


def scope_of(title: str, cluster_suffix: str) -> str:
    """What the prefix of a title-scoped role names: a `cluster` (an interest group category, for
    `"{cluster} ClusterIGLead"`) or one `group` (its code, for every other suffix).

    >>> scope_of("coder ClusterIGLead", " clusteriglead"), scope_of("web IGLead", " clusteriglead")
    ('cluster', 'group')
    """
    return "cluster" if title.casefold().endswith(cluster_suffix.casefold()) else "group"


def title_readers(root: Path, titles: list[str], words: list[str]) -> dict[str, list[str]]:
    """Title or word -> the source files under `root` that name it: a title as a quoted literal,
    a word (a suffix such as `IGLead`, a table name) as a word. Packages, build output, generated
    files and test folders are skipped."""
    pats = {t: re.compile(r"[\"'`]" + re.escape(t) + r"[\"'`]") for t in titles}
    pats |= {w.strip(): re.compile(r"\b" + re.escape(w.strip()) + r"\b") for w in words}
    found: dict[str, list[str]] = {}
    for top, dirs, files in os.walk(root):
        dirs[:] = sorted(d for d in dirs if d not in SKIP_DIRS and "test" not in d.lower())
        for name in sorted(files):
            path = Path(top) / name
            if path.suffix not in SOURCE_SUFFIXES or "test" in name.lower() or name.endswith(GENERATED):
                continue
            text = path.read_text(errors="replace")
            for key, pat in pats.items():
                if pat.search(text):
                    found.setdefault(key, []).append(str(path.relative_to(root)))
    return found


def rust_readers(crates: Path) -> dict[str, list[str]]:
    """`role::NAME`, `.roles(` or `grants(kind::NAME)` -> the Rust files outside the permission
    table that use it: code that reads role titles, or checks a capability, itself instead of asking
    for a named permission. Test files are skipped."""
    found: dict[str, list[str]] = {}
    for path in sorted(crates.rglob("*.rs")):
        rel = path.relative_to(crates.parent)
        if (path.name.startswith("permission") and path.parent == crates / "platform" / "src") or (
                "tests" in rel.parts or path.name.endswith("_tests.rs")):
            continue
        text = path.read_text()
        keys = {f"role::{n}" for n in re.findall(r"\brole::([A-Z_0-9]+)\b", text)}
        keys |= {f"grants(kind::{n})" for n in re.findall(r"\.grants\((?:capability::)?kind::([A-Z_0-9]+)\)", text)}
        for key in sorted(keys | ({".roles("} if ".roles(" in text else set())):
            found.setdefault(key, []).append(str(rel))
    return found


def allowed_db(db: str) -> bool:
    """Only local copies: the dev clone and the test and parity copies.

    >>> [allowed_db(d) for d in ("mu_dev", "mu_test_e2e", "mu_parity_rs", "mulearn", "mu_devx")]
    [True, True, True, False, False]
    """
    return db == "mu_dev" or db.startswith(("mu_test", "mu_parity"))


def sql(db: str, query: str) -> list[list[str]]:
    """Rows of a read-only query on the local copy `db`; anything but a SELECT is refused."""
    if not allowed_db(db):
        raise SystemExit(f"refusing to read {db}: only mu_dev, mu_test* and mu_parity* copies")
    if not query.lstrip().upper().startswith("SELECT"):
        raise SystemExit("the census only reads")
    out = subprocess.run(["bash", str(DEVCLONE), "sql", db, "--default-character-set=utf8mb4", "-N", "-e", query],
                         check=True, capture_output=True, text=True).stdout
    return [line.split("\t") for line in out.splitlines() if line]


def git_head(root: Path) -> str:
    """`branch commit` of a checkout, or '' when it is not one."""
    def git(*args: str) -> str:
        return subprocess.run(["git", "-c", "safe.directory=*", "-C", str(root), *args],
                              capture_output=True, text=True).stdout.strip()
    return f"{git('rev-parse', '--abbrev-ref', 'HEAD')} {git('rev-parse', '--short', 'HEAD')}".strip()


ROLES = ("SELECT r.id, r.title, IFNULL(r.is_execom_role, 0), IFNULL(r.description, ''), COUNT(l.id), "
         f"IFNULL(SUM({HELD}), 0), IFNULL(SUM(l.verified = 0 AND l.revoked_at IS NULL), 0), "
         "IFNULL(SUM(l.revoked_at IS NOT NULL), 0), IFNULL(SUM(l.is_active = 0 AND l.revoked_at IS NULL), 0), "
         "IFNULL(SUM(l.ig_id IS NOT NULL), 0) FROM role r LEFT JOIN user_role_link l ON l.role_id = r.id "
         "GROUP BY r.id, r.title, r.is_execom_role, r.description ORDER BY r.title")


def census(db: str, repos: list[tuple[str, Path]]) -> dict:
    """Everything the report shows, read from `db`, the code and `repos`."""
    role_rs = (PLATFORM / "permission_role.rs").read_text()
    names, fixed = consts(role_rs), fixed_titles(role_rs)
    suffixes = [v[0] for k, v in names.items() if k.endswith("_SUFFIX")]
    kinds = consts((PLATFORM / "capability_kind.rs").read_text())
    table = rules([(PLATFORM / f).read_text() for f in ("permission_rules.rs", "permission_rules_2.rs")], names, kinds)
    grants = grants_by_title(table)
    groups = sql(db, "SELECT IFNULL(code, ''), IFNULL(category, '') FROM interest_group")
    known = {"group": {g[0].casefold() for g in groups}, "cluster": {g[1].casefold() for g in groups}}
    roles = []
    for rid, title, execom, desc, total, held, unverified, revoked, inactive, with_ig in sql(db, ROLES):
        kind, detail = classify(title, execom == "1", desc, fixed, suffixes)
        scope = scope_of(title, names["CLUSTER_LEAD_SUFFIX"][0]) if kind == "title-scoped" else None
        roles.append({"id": rid, "title": title, "kind": kind, "detail": detail, "scope": scope,
                      "group_known": detail.casefold() in known[scope] if scope else None,
                      "grants": len(grants.get(title.casefold(), [])),
                      "total": int(total), "held": int(held), "unverified": int(unverified),
                      "revoked": int(revoked), "inactive": int(inactive), "with_ig": int(with_ig)})
    access = [r["id"] for r in roles if r["kind"] == "title-scoped" or r["grants"]]
    ids = ", ".join("'" + i.replace("'", "''") + "'" for i in access) or "''"
    return {
        "db": db, "date": date.today().isoformat(), "commit": git_head(REPO), "roles": roles, "grants": grants,
        "fixed": fixed, "suffixes": suffixes, "table": table,
        "several": sql(db, f"SELECT n, COUNT(*) FROM (SELECT l.user_id, COUNT(DISTINCT l.role_id) n FROM user_role_link l "
                           f"WHERE {HELD} AND l.role_id IN ({ids}) GROUP BY l.user_id) x GROUP BY n ORDER BY n"),
        "duplicates": sql(db, "SELECT COUNT(*), IFNULL(SUM(c) - COUNT(*), 0) FROM (SELECT COUNT(*) c FROM user_role_link "
                              "GROUP BY user_id, role_id, IFNULL(ig_id, '') HAVING c > 1) d")[0],
        "orphans": sql(db, "SELECT (SELECT COUNT(*) FROM user_role_link l LEFT JOIN role r ON r.id = l.role_id WHERE r.id IS NULL), "
                           "(SELECT COUNT(*) FROM user_role_link l LEFT JOIN user u ON u.id = l.user_id WHERE u.id IS NULL)")[0],
        "dynamic_role": sql(db, "SELECT d.type, IFNULL(r.title, '(missing role)'), COUNT(*) FROM dynamic_role d "
                                "LEFT JOIN role r ON r.id = d.role GROUP BY d.type, r.title ORDER BY d.type, r.title"),
        "dynamic_user": sql(db, "SELECT type, COUNT(*) FROM dynamic_user GROUP BY type ORDER BY type"),
        "rust": rust_readers(REPO / "crates"),
        "readers": [(name, git_head(root), title_readers(root, fixed, [*suffixes, *TABLE_WORDS])) for name, root in repos],
    }


from roles_census_report import render  # noqa: E402  (the report is its own file, to keep both short)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--db", default="mu_dev")
    ap.add_argument("--repo", action="append", default=[], help="NAME=DIR of a client that may read role titles")
    args = ap.parse_args()
    repos = [(spec.split("=", 1)[0], Path(spec.split("=", 1)[1])) for spec in args.repo]
    sys.stdout.write(render(census(args.db, repos)))
    return 0


if __name__ == "__main__":
    sys.exit(main())
