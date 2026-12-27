"""The Markdown page of tools/roles_census.py: `render(census)` turns the census into the report.

Kept apart from the reading code so each file stays short, and so the page can be tested
without a database. It prints counts, role titles, permission names and file paths: never an
id, a name or an address of a person.
"""

KINDS = ("fixed", "title-scoped", "ig-label", "execom", "other")
KIND_TEXT = {
    "fixed": "a fixed title the code names (`role::FIXED`)",
    "title-scoped": "a title ending in a group suffix the code reads (`web IGLead`)",
    "ig-label": "the member label Django makes with an interest group",
    "execom": "an execom role",
    "other": "none of these: grants nothing today",
}

SCOPE_TEXT = {"group": "group (`interest_group.code`)", "cluster": "cluster (`interest_group.category`)"}


def table(head: list[str], rows: list[list]) -> str:
    """A Markdown table; `|` inside a cell is escaped.

    >>> print(table(["a", "b"], [[1, "x|y"]]))
    | a | b |
    |---|---|
    | 1 | x\\|y |
    """
    def line(cells):
        return "| " + " | ".join(str(c).replace("|", "\\|") for c in cells) + " |"
    return "\n".join([line(head), "|" + "---|" * len(head), *(line(r) for r in rows)])


def total(roles: list[dict], field: str) -> int:
    """The sum of one count over every role.

    >>> total([{"held": 2}, {"held": 3}], "held")
    5
    """
    return sum(r[field] for r in roles)


def summary(c: dict) -> str:
    roles, dup, orphans = c["roles"], c["duplicates"], c["orphans"]
    rows = [["Roles", len(roles)]]
    rows += [[f"… {k}", sum(r["kind"] == k for r in roles)] for k in KINDS]
    rows += [["Role links", total(roles, "total")],
             ["… that grant (verified, active, not revoked)", total(roles, "held")],
             ["… waiting for verification", total(roles, "unverified")],
             ["… revoked", total(roles, "revoked")],
             ["… inactive, not revoked", total(roles, "inactive")],
             ["… carrying an interest group (`ig_id`)", total(roles, "with_ig")],
             ["Duplicate links (same person, role and group): groups, extra rows", f"{dup[0]}, {dup[1]}"],
             ["Links to a missing role, to a missing person", f"{orphans[0]}, {orphans[1]}"],
             ["Capability grants to roles (`dynamic_role`)", sum(int(n) for _, _, n in c["dynamic_role"])],
             ["Capability grants to people (`dynamic_user`)", sum(int(n) for _, n in c["dynamic_user"])]]
    kinds = "\n".join(f"- **{k}**: {KIND_TEXT[k]}." for k in KINDS)
    return f"## Summary\n\n{table(['', 'Count'], rows)}\n\nKinds, first match wins:\n\n{kinds}\n"


def roles_section(c: dict) -> str:
    rows = [[r["title"], r["kind"] + (f" (`{r['detail']}`)" if r["detail"] else ""),
             "in its group" if r["kind"] == "title-scoped" else r["grants"], r["held"],
             r["unverified"], r["revoked"], r["inactive"], r["with_ig"]] for r in c["roles"]]
    head = ["Role", "Kind", "Permissions everywhere", "Granting", "Waiting", "Revoked", "Inactive", "With group"]
    return f"## Every role\n\n{table(head, rows)}\n"


def fixed_section(c: dict) -> str:
    by_title = {r["title"].casefold(): r for r in c["roles"]}
    rows = []
    for title in c["fixed"]:
        row = by_title.get(title.casefold())
        perms = c["grants"].get(title.casefold(), [])
        rows.append([title, "yes" if row else "**no row**", row["held"] if row else 0,
                     ", ".join(f"`{p}`" for p in perms) or "nothing named in the table"])
    scoped = [r["name"] for r in c["table"] if r["per_ig_lead"]]
    note = ("A fixed title with no row cannot be held until the row exists. "
            "Inside one interest group, `\"{code} IGLead\"` also grants: "
            + (", ".join(f"`{p}`" for p in scoped) or "nothing") + ".")
    return f"## Fixed titles and what they grant\n\n{table(['Title', 'Row', 'Granting links', 'Permissions everywhere'], rows)}\n\n{note}\n"


def scoped_section(c: dict) -> str:
    scoped = [r for r in c["roles"] if r["kind"] == "title-scoped"]
    if not scoped:
        return "## Titles that name an interest group\n\nNone.\n"
    rows = [[r["title"], SCOPE_TEXT[r["scope"]], f"`{r['detail']}`", "yes" if r["group_known"] else "**no match**",
             r["held"], r["with_ig"]] for r in scoped]
    text = ("Step 3 turns each into a scoped grant (a role plus the group or cluster it names). A prefix "
            "that matches nothing cannot be migrated as it is and needs a decision.")
    head = ["Role", "Scope", "Prefix", "Exists", "Granting links", "Links with ig_id"]
    return f"## Titles that name an interest group\n\n{text}\n\n{table(head, rows)}\n"


def capability_section(c: dict) -> str:
    by_kind = {}
    for rule in c["table"]:
        if rule["capability"]:
            by_kind.setdefault(rule["capability"], []).append(f"`{rule['name']}`")
    perms = table(["Capability type", "Permissions it grants"], [[k, ", ".join(v)] for k, v in sorted(by_kind.items())])
    to_roles = table(["Type", "Role", "Rows"], c["dynamic_role"]) if c["dynamic_role"] else "No rows."
    to_people = table(["Type", "Rows"], c["dynamic_user"]) if c["dynamic_user"] else "No rows."
    return (f"## Capability grants\n\n{perms}\n\nGranted to roles (`dynamic_role`):\n\n{to_roles}\n\n"
            f"Granted to people (`dynamic_user`):\n\n{to_people}\n")


def several_section(c: dict) -> str:
    rows = [[n, people] for n, people in c["several"]]
    text = ("An access role is a title the permission table names, or a title that names a group. "
            "People hold several at once; every screen and check must allow for it.")
    body = table(["Access roles held", "People"], rows) if rows else "Nobody holds an access role."
    return f"## People with several access roles\n\n{text}\n\n{body}\n"


def nothing_section(c: dict) -> str:
    idle = [r for r in c["roles"] if r["kind"] in ("other", "execom") or (r["kind"] == "fixed" and not r["grants"])]
    rows = [[r["title"], r["kind"], r["held"]] for r in idle]
    text = ("These grant no permission in the table today; they label people, or other code reads "
            "them (below). Step 3 gives each a kind.")
    return f"## Roles that grant nothing in the table\n\n{text}\n\n{table(['Role', 'Kind', 'Granting links'], rows)}\n"


def rust_section(c: dict) -> str:
    rows = [[f"`{k}`", len(v), ", ".join(f"`{f}`" for f in v)] for k, v in sorted(c["rust"].items())]
    text = ("Code outside the permission table that names a role, reads a caller's titles or checks a "
            "capability itself. "
            "Step 2 moves each check that decides access to a named permission; what stays (labels, "
            "role assignment, title-scoped lookups) is listed in the plan's resource rules.")
    body = table(["Use", "Files", "Where"], rows) if rows else "None."
    return f"## Rust code that reads role titles\n\n{text}\n\n{body}\n"


def readers_section(c: dict) -> str:
    if not c["readers"]:
        return ""
    parts = ["## Who else reads role titles\n\nFiles that name a fixed title as a string literal, or a "
             "group suffix or a role table as a word. These are candidates: a common word such as "
             "Company or Mentor is often only a screen label, so step 7 checks each file. A file that "
             "decides access by title must move to `/me/access` before titles become editable; one that "
             "reads `user_role_link` itself must move before the tables change."]
    for name, head, found in c["readers"]:
        files = sorted({f for fs in found.values() for f in fs})
        rows = [[f"`{k}`", len(v), ", ".join(f"`{f}`" for f in v)] for k, v in sorted(found.items())]
        body = table(["Title or word", "Files", "Where"], rows) if rows else "No file names a role title."
        parts.append(f"### {name} ({head or 'not a git checkout'}): {len(files)} files\n\n{body}")
    return "\n\n".join(parts) + "\n"


def render(c: dict) -> str:
    """The whole report."""
    head = (f"# Roles census: `{c['db']}`, {c['date']}\n\n"
            "Step 1 of the [roles-as-data plan](../architecture/roles-as-data-plan.md). Made by "
            f"`tools/roles_census.py` at mulearn-rs `{c['commit']}`, reading the local copy `{c['db']}` "
            "(reads only).\n\n"
            "**This is dev-clone data.** Run it again on a copy of production before step 3 (schema and "
            "`roles seed`): production has more links and may have roles this copy lacks.\n")
    sections = [summary, roles_section, fixed_section, scoped_section, capability_section,
                several_section, nothing_section, rust_section, readers_section]
    return "\n".join([head, *(s(c) for s in sections)]).rstrip("\n") + "\n"
