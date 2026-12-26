"""Wave 5 areas of 5b integrations: kkem (`kk`, `i_kkem` and `i_kkem_links`) and qseverse (`qs`, `i_qseverse`).

AREAS maps an area prefix (two letters, the request names start with "<area>:") to
(read fixtures, read requests, write fixtures, setup, write requests, rows); RULES lists (code, rule) pairs,
each wrapped with `scope.scoped` to its own areas. Both areas send every request in the write phase: KKEM's needs
the DWMS row the setup writes, QSeverse's the setup's achievements.
"""

from __future__ import annotations

from . import i_rules_kkem, i_rules_qseverse
from .i_kkem import kk_fixtures, kk_rows, kk_setup
from .i_kkem_links import kk_write_requests
from .i_qseverse import qs_fixtures, qs_rows, qs_setup, qs_write_requests
from .scope import scoped


def _no_fixtures(db: str, seed: int) -> dict:
    return {}


def _no_reads(fx: dict, seed: int) -> list[dict]:
    return []


AREAS: dict = {
    "kk": (_no_fixtures, _no_reads, kk_fixtures, kk_setup, kk_write_requests, kk_rows),
    "qs": (_no_fixtures, _no_reads, qs_fixtures, qs_setup, qs_write_requests, qs_rows),
}
RULES: tuple = scoped(("kk:",), i_rules_kkem.RULES) + scoped(("qs:",), i_rules_qseverse.RULES)
