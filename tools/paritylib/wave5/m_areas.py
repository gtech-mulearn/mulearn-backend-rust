"""Wave 5 areas of 5b media: upload grants (`mu`, `m_uploads`), the media worker's calls (`mw`, `m_worker`), the
media file route (`mf`, `m_files`) and profile covers with the media worker on (`cv`, `m_covers`).

AREAS maps an area prefix (two letters, the request names start with "<area>:") to
(read fixtures, read requests, write fixtures, setup, write requests, rows); RULES lists (code, rule) pairs,
each wrapped with `scope.scoped` to its own areas. Every area sends its requests in the write phase, after the
setup wrote its rows or files; `mf` compares no rows.
"""

from __future__ import annotations

from . import m_rules, m_rules_covers
from .m_covers import cv_fixtures, cv_rows, cv_setup, cv_write_requests
from .m_files import mf_fixtures, mf_setup, mf_write_requests
from .m_uploads import mu_fixtures, mu_rows, mu_setup, mu_write_requests
from .m_worker import mw_fixtures, mw_rows, mw_setup, mw_write_requests
from .scope import scoped


def _no_fixtures(db: str, seed: int) -> dict:
    return {}


def _no_reads(fx: dict, seed: int) -> list[dict]:
    return []


def _no_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    return []


AREAS: dict = {
    "mu": (_no_fixtures, _no_reads, mu_fixtures, mu_setup, mu_write_requests, mu_rows),
    "mw": (_no_fixtures, _no_reads, mw_fixtures, mw_setup, mw_write_requests, mw_rows),
    "mf": (_no_fixtures, _no_reads, mf_fixtures, mf_setup, mf_write_requests, _no_rows),
    "cv": (_no_fixtures, _no_reads, cv_fixtures, cv_setup, cv_write_requests, cv_rows),
}
RULES: tuple = scoped(("mu:", "mw:", "mf:"), m_rules.RULES) + scoped(("cv:",), m_rules_covers.RULES)
