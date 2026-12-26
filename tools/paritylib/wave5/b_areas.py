"""Wave 5a areas of lane B: admin and links.

AREAS maps an area prefix (two letters, the request names start with "<area>:") to
(read fixtures, read requests, write fixtures, setup, write requests, rows); RULES lists (code, rule) pairs,
each wrapped with `scope.scoped` to its own areas.

- `dm` dynamic management (`b_grants`), `el` the error log (`b_error_log`, its files in `b_logs`), `tr` task
  reports (`b_reports`), `dd` the Discord moderation pages (`b_discord`) and `sl` short links (`b_links`); shared
  helpers in `b_common`.
- Rules: `b_rules_common` (the 405 pairs of every area), `b_rules_admin` (`dm`, `tr`, `dd`), `b_rules_logs` (`el`)
  and `b_rules_links` (`sl`).
"""

from . import b_rules_admin, b_rules_common, b_rules_links, b_rules_logs
from .b_discord import dd_read_fixtures, dd_read_requests, dd_rows, dd_write_fixtures, dd_write_requests, setup_dd
from .b_error_log import el_read_fixtures, el_read_requests, el_rows, el_write_fixtures, el_write_requests, setup_el
from .b_grants import dm_read_fixtures, dm_read_requests, dm_rows, dm_write_fixtures, dm_write_requests, setup_dm
from .b_links import setup_sl, sl_read_fixtures, sl_read_requests, sl_rows, sl_write_fixtures, sl_write_requests
from .b_reports import setup_tr, tr_read_fixtures, tr_read_requests, tr_rows, tr_write_fixtures, tr_write_requests
from .scope import scoped


AREAS: dict = {
    "dm": (dm_read_fixtures, dm_read_requests, dm_write_fixtures, setup_dm, dm_write_requests, dm_rows),
    "el": (el_read_fixtures, el_read_requests, el_write_fixtures, setup_el, el_write_requests, el_rows),
    "tr": (tr_read_fixtures, tr_read_requests, tr_write_fixtures, setup_tr, tr_write_requests, tr_rows),
    "dd": (dd_read_fixtures, dd_read_requests, dd_write_fixtures, setup_dd, dd_write_requests, dd_rows),
    "sl": (sl_read_fixtures, sl_read_requests, sl_write_fixtures, setup_sl, sl_write_requests, sl_rows),
}
RULES: tuple = (scoped(("dm:", "el:", "tr:", "sl:"), b_rules_common.RULES)
                + scoped(("dm:", "tr:", "dd:"), b_rules_admin.RULES)
                + scoped(("el:",), b_rules_logs.RULES)
                + scoped(("sl:",), b_rules_links.RULES))
