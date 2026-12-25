"""Wave 4a: the dashboard events (`events`), learning circles and their meetings (`learningcircle`), projects and
problem statements (`projects`, `problem-statements`) and the catalogue routes (`skill`, `category`, `channels`,
`feature`, `referral`).

Reads use the seed's rows. Writes run on rows `setup_writes` adds, identically in both copies and with fixed ids:
events with co-owners, collaborators and tasks; circles with members, invites and meetings (the parity copy has
none); projects with links, members, votes and comments; problem statements of a company whose owner gets the
`Company` role; and marked skills, channels, categories, referral rows and μCoins. Each area's last request of a
seed removes what the seed made. Rules: `rules_events`, `rules_circles`, `rules_projects` (projects and problem statements),
`rules_catalog`.
"""

from .catalog import (catalog_read_fixtures, catalog_read_requests, catalog_rows, catalog_write_fixtures,
                      catalog_write_requests, setup_catalog)
from .circles import circle_read_fixtures, circle_read_requests, circle_write_fixtures, setup_circles
from .circles_meet import circle_rows, circle_write_requests
from .events_dash import event_dash_fixtures, event_dash_requests
from .events_manage import event_manage_fixtures, event_manage_requests, event_manage_rows, setup_events
from .problems import (problem_read_fixtures, problem_read_requests, problem_rows, problem_write_fixtures,
                       problem_write_requests, setup_problems)
from . import rules_catalog, rules_circles, rules_events, rules_projects
from .projects import (project_read_fixtures, project_read_requests, project_rows, project_write_fixtures,
                       project_write_requests, setup_projects)

NAME = "wave4"
RULES = rules_events.RULES + rules_circles.RULES + rules_projects.RULES + rules_catalog.RULES
assert all(isinstance(r, tuple) and len(r) == 2 for r in RULES), "every rule is (code, rule)"
ROWS = "delta"

# area: (read fixtures, read requests, write fixtures, setup, write requests, rows)
AREAS = {
    "ev": (event_dash_fixtures, event_dash_requests, event_manage_fixtures, setup_events, event_manage_requests,
           event_manage_rows),
    "lc": (circle_read_fixtures, circle_read_requests, circle_write_fixtures, setup_circles, circle_write_requests,
           circle_rows),
    "pj": (project_read_fixtures, project_read_requests, project_write_fixtures, setup_projects,
           project_write_requests, project_rows),
    "ps": (problem_read_fixtures, problem_read_requests, problem_write_fixtures, setup_problems,
           problem_write_requests, problem_rows),
    "ct": (catalog_read_fixtures, catalog_read_requests, catalog_write_fixtures, setup_catalog,
           catalog_write_requests, catalog_rows),
}


def fixtures(db: str, seed: int) -> dict:
    return {area: {"read": f[0](db, seed), "write": f[2](db, seed)} for area, f in AREAS.items()}


def read_requests(fx: dict, seed: int) -> list[dict]:
    return [r for area, f in AREAS.items() for r in f[1](fx[area]["read"], seed)]


def setup_writes(args, fx: dict, seed: int) -> None:
    for area, f in AREAS.items():
        f[3](args, fx[area]["write"], seed)


def write_requests(fx: dict, seed: int) -> list[dict]:
    return [r for area, f in AREAS.items() for r in f[4](fx[area]["write"], seed)]


def rows_for(db: str, check: str, req: dict) -> list[list[str]]:
    if check in AREAS:
        return AREAS[check][5](db, check, req["meta"])
    raise KeyError(check)


def hook_view(db: str, messages: list[str], req: dict) -> list[str]:
    return sorted(messages)


__all__ = ["NAME", "ROWS", "RULES", "fixtures", "hook_view", "read_requests", "rows_for", "setup_writes", "write_requests"]
