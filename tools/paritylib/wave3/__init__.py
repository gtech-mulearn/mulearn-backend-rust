"""Wave 3: the zonal and district dashboards (`campus::region`), the enabler workspace (`campus::enabler`),
role management (`roles`), the affiliations (`orgs`), the learner home (`profile::home`) and the public
enablers list (`site`); the campus staff and organisation pages join as they are built.

The region, enabler and role pages run in the write phase: their leads, the Enabler's campuses and notes, and
the seed's roles and affiliations (the parity copy has none of them) are created by `setup_writes`, identically
in both copies.
"""

from . import rules_enabler, rules_home, rules_regions, rules_roles
from .enabler import enabler_fixtures, enabler_requests, enabler_rows, setup_enabler
from .home import home_fixtures, home_requests
from .regions import region_fixtures, region_requests, setup_regions
from .roles import role_fixtures, role_requests, role_rows, setup_roles

NAME = "wave3"
RULES = rules_regions.RULES + rules_enabler.RULES + rules_roles.RULES + rules_home.RULES
assert all(isinstance(r, tuple) and len(r) == 2 for r in RULES), "every rule is (code, rule)"
ROWS = "delta"


def fixtures(db: str, seed: int) -> dict:
    return {"regions": region_fixtures(db, seed), "home": home_fixtures(db, seed),
            "enabler": enabler_fixtures(db, seed), "roles": role_fixtures(db, seed)}


def read_requests(fx: dict, seed: int) -> list[dict]:
    return home_requests(fx["home"], seed)


def setup_writes(args, fx: dict, seed: int) -> None:
    setup_regions(args, fx["regions"], seed)
    setup_enabler(args, fx["enabler"], seed)
    setup_roles(args, fx["roles"], seed)


def write_requests(fx: dict, seed: int) -> list[dict]:
    return region_requests(fx["regions"], seed) + enabler_requests(fx["enabler"], seed) + role_requests(fx["roles"], seed)


def rows_for(db: str, check: str, req: dict) -> list[list[str]]:
    if check == "notes":
        return enabler_rows(db, check, req["meta"])
    if check in ("roles", "links", "affiliations"):
        return role_rows(db, check, req["meta"])
    raise KeyError(check)


def hook_view(db: str, messages: list[str], req: dict) -> list[str]:
    return sorted(messages)


__all__ = ["NAME", "ROWS", "RULES", "fixtures", "hook_view", "read_requests", "rows_for", "setup_writes", "write_requests"]
