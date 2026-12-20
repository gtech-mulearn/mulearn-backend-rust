"""Wave 2: the notification feed, its badge and marks, and the team announcement tools (`notify`)."""

from .requests import fixtures, read_requests
from . import rules, rules_team
from .writes import hook_view, rows_for, setup_writes, write_requests

NAME = "wave2"
RULES = rules.RULES + rules_team.RULES
# Row checks compare what each write changed (see core.run).
ROWS = "delta"
__all__ = ["NAME", "ROWS", "RULES", "fixtures", "hook_view", "read_requests", "rows_for", "setup_writes", "write_requests"]
