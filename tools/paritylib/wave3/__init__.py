"""Wave 3: the zonal and district dashboards (`campus::region`), the learner home (`profile::home`) and
the public enablers list (`site`); the campus, enabler, roles and organisation pages join as they are built.

The region pages are read in the write phase: their leads (and the roles themselves, which the parity
copy lacks) are created by `setup_writes`, identically in both copies.
"""

from . import rules_home, rules_regions
from .home import home_fixtures, home_requests
from .regions import region_fixtures, region_requests, setup_regions

NAME = "wave3"
RULES = rules_regions.RULES + rules_home.RULES
assert all(isinstance(r, tuple) and len(r) == 2 for r in RULES), "every rule is (code, rule)"
ROWS = "delta"


def fixtures(db: str, seed: int) -> dict:
    return {"regions": region_fixtures(db, seed), "home": home_fixtures(db, seed)}


def read_requests(fx: dict, seed: int) -> list[dict]:
    return home_requests(fx["home"], seed)


def setup_writes(args, fx: dict, seed: int) -> None:
    setup_regions(args, fx["regions"], seed)


def write_requests(fx: dict, seed: int) -> list[dict]:
    return region_requests(fx["regions"], seed)


def rows_for(db: str, check: str, req: dict) -> list[list[str]]:
    raise KeyError(check)


def hook_view(db: str, messages: list[str], req: dict) -> list[str]:
    return sorted(messages)


__all__ = ["NAME", "ROWS", "RULES", "fixtures", "hook_view", "read_requests", "rows_for", "setup_writes", "write_requests"]
