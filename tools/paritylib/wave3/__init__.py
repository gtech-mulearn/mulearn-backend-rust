"""Wave 3: the zonal and district dashboards (`campus::region`), the enabler workspace (`campus::enabler`),
role management (`roles`), the affiliations, organisations, departments and organisation requests (`orgs`), the
learner home (`profile::home`), the public enablers list (`site`), the campus staff pages (`campus::college`),
the campus role writes (`campus::manage`) and the chapter, activity, social and session reads.

The region, enabler, role and organisation pages run in the write phase: their leads, the Enabler's campuses and
notes, and the seed's roles, affiliations and organisations (the parity copy has none of them) are created by
`setup_writes`, identically in both copies.
"""

from . import rules_campus, rules_campus_more, rules_campus_roles, rules_enabler, rules_home, rules_orgs, rules_regions, rules_roles
from .campus_more import campus_more_fixtures, campus_more_requests
from .campus_reads import campus_fixtures, campus_requests
from .campus_roles import campus_role_fixtures, campus_role_requests, campus_role_rows
from .enabler import enabler_fixtures, enabler_requests, enabler_rows, setup_enabler
from .home import home_fixtures, home_requests
from .orgs import org_fixtures, org_requests, org_rows, setup_orgs
from .regions import region_fixtures, region_requests, setup_regions
from .roles import role_fixtures, role_requests, role_rows, setup_roles

NAME = "wave3"
RULES = (rules_regions.RULES + rules_enabler.RULES + rules_roles.RULES + rules_orgs.RULES + rules_campus.RULES
         + rules_campus_roles.RULES + rules_campus_more.RULES + rules_home.RULES)
assert all(isinstance(r, tuple) and len(r) == 2 for r in RULES), "every rule is (code, rule)"
ROWS = "delta"


def fixtures(db: str, seed: int) -> dict:
    campus = campus_fixtures(db, seed)
    return {"campus": campus, "croles": campus_role_fixtures(db, seed, campus),
            "cmore": campus_more_fixtures(db, seed, campus), "regions": region_fixtures(db, seed),
            "home": home_fixtures(db, seed), "enabler": enabler_fixtures(db, seed), "roles": role_fixtures(db, seed),
            "orgs": org_fixtures(db, seed)}


def read_requests(fx: dict, seed: int) -> list[dict]:
    return home_requests(fx["home"], seed) + campus_requests(fx["campus"], seed) + campus_more_requests(fx["cmore"], seed)


def setup_writes(args, fx: dict, seed: int) -> None:
    setup_regions(args, fx["regions"], seed)
    setup_enabler(args, fx["enabler"], seed)
    setup_roles(args, fx["roles"], seed)
    setup_orgs(args, fx["orgs"], seed)


def write_requests(fx: dict, seed: int) -> list[dict]:
    return (campus_role_requests(fx["croles"], seed) + region_requests(fx["regions"], seed)
            + enabler_requests(fx["enabler"], seed) + role_requests(fx["roles"], seed) + org_requests(fx["orgs"], seed))


def rows_for(db: str, check: str, req: dict) -> list[list[str]]:
    if check == "notes":
        return enabler_rows(db, check, req["meta"])
    if check in ("roles", "links", "affiliations"):
        return role_rows(db, check, req["meta"])
    if check in ("orgs", "departments", "requests", "members"):
        return org_rows(db, check, req["meta"])
    if check.startswith("cr_"):
        return campus_role_rows(db, check, req["meta"])
    raise KeyError(check)


def hook_view(db: str, messages: list[str], req: dict) -> list[str]:
    return sorted(messages)


__all__ = ["NAME", "ROWS", "RULES", "fixtures", "hook_view", "read_requests", "rows_for", "setup_writes", "write_requests"]
