"""Wave 2: the notification feed, its badge and its marks (the feed part of `notify`)."""

from .requests import fixtures, read_requests
from .rules import RULES
from .writes import hook_view, rows_for, setup_writes, write_requests

NAME = "wave2"
# Row checks compare what each write changed (see core.run).
ROWS = "delta"
__all__ = ["NAME", "ROWS", "RULES", "fixtures", "hook_view", "read_requests", "rows_for", "setup_writes", "write_requests"]
