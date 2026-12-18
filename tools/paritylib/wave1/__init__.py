"""Wave 1: public site reads, events, calendars, the catalog and community partners."""

from .requests import fixtures, read_requests
from .rules import RULES
from .writes import hook_view, rows_for, setup_writes, write_requests

NAME = "wave1"
# Row checks compare what each write changed (see core.run).
ROWS = "delta"
__all__ = ["NAME", "ROWS", "RULES", "fixtures", "hook_view", "read_requests", "rows_for", "setup_writes", "write_requests"]
