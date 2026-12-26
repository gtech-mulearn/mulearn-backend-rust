"""Wave 4a: the dashboard events (`events`), learning circles and their meetings (`learningcircle`), projects and
problem statements (`projects`, `problem-statements`) and the catalogue routes (`skill`, `category`, `channels`,
`feature`, `referral`).

Reads use the seed's rows. Writes run on rows `setup_writes` adds, identically in both copies and with fixed ids:
events with co-owners, collaborators and tasks; circles with members, invites and meetings (the parity copy has
none); projects with links, members, votes and comments; problem statements of a company whose owner gets the
`Company` role; and marked skills, channels, categories, referral rows and μCoins. Each area's last request of a
seed removes what the seed made. Rules: `rules_events`, `rules_circles`, `rules_projects` (projects and problem statements),
`rules_catalog`; 4b: `rules_orgs`, `rules_companies`, `rules_mentors`.

Wave 4b adds, after the 4a areas (helpers in `b_common`, MARK `W4B<seed>`): `og` organisation leftovers
(`orgs_left`, `orgs_left_writes`), `co` companies part 1 (`companies_core`, `companies_core_writes`), `cx` companies
part 2 (`companies_more`, `companies_more_writes`), `cl` career lab (`career_lab`), `mn` mentors part 1
(`mentors_apps`, `mentors_admin`) and `mx` mentors part 2 (`mentors_sessions`, `mentors_more`). Their rules come later.

Wave 4c adds, after the 4b areas (helpers in `c_common` and, for the intern areas, `interns_setup`; MARK
`W4C<seed>`): `in` the intern workspace (`interns_self`, `interns_self_writes`), `im` manage-interns
(`interns_manage`, `interns_manage_writes`), `rg` role grants for Intern, Intern Lead, Mentor, Company and a plain
role (`role_grants`, `role_grants_writes`), `md` media content (`media_shows`, `media_shows_writes`) and `mc`
muComics (`comics_core`, `comics_writes`, `comics_chapters`). Their rules come later.

Wave 4d adds, after the 4c areas (helpers in `d_common`; MARK `W4D<seed>`): `lf` the leftovers of waves 0 to 3
(`leftovers`, with `lf_profile`, `lf_register`, `lf_sheets` and `lf_ops`): the profile share, rank, permute, QR,
terms and preferences routes, the register lookups and checks, the task and groups spreadsheets, `bulk-claim/`,
the push send and test, and the beat probe. Their rules come later.
"""

from .career_lab import (cl_read_fixtures, cl_read_requests, cl_rows, cl_write_fixtures, cl_write_requests,
                         setup_cl)
from .catalog import (catalog_read_fixtures, catalog_read_requests, catalog_rows, catalog_write_fixtures,
                      catalog_write_requests, setup_catalog)
from .circles import circle_read_fixtures, circle_read_requests, circle_write_fixtures, setup_circles
from .circles_meet import circle_rows, circle_write_requests
from .comics_core import mc_read_fixtures, mc_read_requests, mc_rows, mc_write_fixtures, setup_mc
from .comics_writes import mc_write_requests
from .companies_core import co_read_fixtures, co_read_requests, co_rows, co_write_fixtures, setup_co
from .companies_core_writes import co_write_requests
from .companies_more import cx_read_fixtures, cx_read_requests, cx_rows, cx_write_fixtures, setup_cx
from .companies_more_writes import cx_write_requests
from .events_dash import event_dash_fixtures, event_dash_requests
from .events_manage import event_manage_fixtures, event_manage_requests, event_manage_rows, setup_events
from .interns_manage import im_read_fixtures, im_read_requests, im_rows, im_write_fixtures, setup_im
from .interns_manage_writes import im_write_requests
from .interns_self import in_read_fixtures, in_read_requests, in_rows, in_write_fixtures, setup_in
from .interns_self_writes import in_write_requests
from .leftovers import lf_read_fixtures, lf_read_requests, lf_rows, lf_write_fixtures, lf_write_requests, setup_lf
from .media_shows import md_read_fixtures, md_read_requests, md_rows, md_write_fixtures, setup_md
from .media_shows_writes import md_write_requests
from .mentors_admin import mn_rows, mn_write_fixtures, mn_write_requests, setup_mn
from .mentors_apps import mn_read_fixtures, mn_read_requests
from .mentors_more import mx_write_requests
from .mentors_sessions import mx_read_fixtures, mx_read_requests, mx_rows, mx_write_fixtures, setup_mx
from .orgs_left import og_read_fixtures, og_read_requests, og_rows, og_write_fixtures, setup_og
from .orgs_left_writes import og_write_requests
from .problems import (problem_read_fixtures, problem_read_requests, problem_rows, problem_write_fixtures,
                       problem_write_requests, setup_problems)
from . import (rules_catalog, rules_circles, rules_comics, rules_companies, rules_events, rules_interns,
               rules_interns_manage, rules_leftovers, rules_media, rules_mentors, rules_orgs, rules_projects,
               rules_role_grants)
from .projects import (project_read_fixtures, project_read_requests, project_rows, project_write_fixtures,
                       project_write_requests, setup_projects)
from .role_grants import rg_read_fixtures, rg_read_requests, rg_rows, rg_write_fixtures, setup_rg
from .role_grants_writes import rg_write_requests

NAME = "wave4"


def scoped(prefixes: tuple[str, ...], rules) -> tuple:
    """Each rule of an area runs only on that area's requests, so no rule reads another area's body."""
    def guard(rule):
        return lambda req, *rest: rule(req, *rest) if req["name"].startswith(prefixes) else None
    return tuple((code, guard(rule)) for code, rule in rules)


RULES = (rules_events.RULES + rules_circles.RULES + rules_projects.RULES + rules_catalog.RULES
         + scoped(("og:",), rules_orgs.RULES) + scoped(("co:", "cx:", "cl:"), rules_companies.RULES)
         + scoped(("mn:", "mx:"), rules_mentors.RULES) + scoped(("in:",), rules_interns.RULES)
         + scoped(("im:",), rules_interns_manage.RULES) + scoped(("rg:",), rules_role_grants.RULES)
         + scoped(("md:",), rules_media.RULES) + scoped(("mc:",), rules_comics.RULES)
         + scoped(("lf:",), rules_leftovers.RULES))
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
    # wave 4b
    "og": (og_read_fixtures, og_read_requests, og_write_fixtures, setup_og, og_write_requests, og_rows),
    "co": (co_read_fixtures, co_read_requests, co_write_fixtures, setup_co, co_write_requests, co_rows),
    "cx": (cx_read_fixtures, cx_read_requests, cx_write_fixtures, setup_cx, cx_write_requests, cx_rows),
    "cl": (cl_read_fixtures, cl_read_requests, cl_write_fixtures, setup_cl, cl_write_requests, cl_rows),
    "mn": (mn_read_fixtures, mn_read_requests, mn_write_fixtures, setup_mn, mn_write_requests, mn_rows),
    "mx": (mx_read_fixtures, mx_read_requests, mx_write_fixtures, setup_mx, mx_write_requests, mx_rows),
    # wave 4c
    "in": (in_read_fixtures, in_read_requests, in_write_fixtures, setup_in, in_write_requests, in_rows),
    "im": (im_read_fixtures, im_read_requests, im_write_fixtures, setup_im, im_write_requests, im_rows),
    "rg": (rg_read_fixtures, rg_read_requests, rg_write_fixtures, setup_rg, rg_write_requests, rg_rows),
    "md": (md_read_fixtures, md_read_requests, md_write_fixtures, setup_md, md_write_requests, md_rows),
    "mc": (mc_read_fixtures, mc_read_requests, mc_write_fixtures, setup_mc, mc_write_requests, mc_rows),
    # wave 4d
    "lf": (lf_read_fixtures, lf_read_requests, lf_write_fixtures, setup_lf, lf_write_requests, lf_rows),
}


def fixtures(db: str, seed: int) -> dict:
    return {area: {"read": f[0](db, seed), "write": f[2](db, seed)} for area, f in AREAS.items()}


def read_requests(fx: dict, seed: int) -> list[dict]:
    return [r for area, f in AREAS.items() for r in f[1](fx[area]["read"], seed)]


def selected(area: str, only) -> bool:
    """An area runs when `--only` is empty or one of its prefixes falls in the area (`cx:` or `cx:w list`)."""
    tag = f"{area}:"
    return not only or any(p.startswith(tag) or tag.startswith(p) for p in only)


def setup_writes(args, fx: dict, seed: int) -> None:
    """Only the selected areas set up rows: an area left out of `--only` never sends the request that removes them,
    and its rows would reach the areas under test (a mentor role link in a company's IG fan-out)."""
    for area, f in AREAS.items():
        if selected(area, getattr(args, "only", None)):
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
