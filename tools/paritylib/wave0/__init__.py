"""Wave 0: auth proxies, profile and leaderboards (30 paths, 34 operations)."""

from .requests import fixtures, hook_view, read_requests, rows_for, setup_writes, write_requests
from .rules import RULES

NAME = "wave0"
__all__ = ["NAME", "RULES", "fixtures", "hook_view", "read_requests", "rows_for", "setup_writes", "write_requests"]
