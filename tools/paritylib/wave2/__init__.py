"""Wave 2: the notification feed, its badge and marks, the team announcement tools and push (`notify`), the
task pages (`tasks`), the interest-group pages (`groups`), achievements (`achievements`), the user pages
with the password reset (`users`), the signup form's lists and onboarding (`accounts`), signup itself
(`signup`) and the account's own erasure (`erase`)."""

from .requests import fixtures, read_requests
from . import rules, rules_accounts, rules_achievements, rules_carried, rules_groups, rules_ig_projects, rules_ig_writes, \
    rules_erase, rules_push, rules_requests, rules_signup, rules_tasks, rules_team, rules_users
from .writes import hook_view, rows_for, setup_writes, write_requests

NAME = "wave2"
RULES = rules.RULES + rules_team.RULES + rules_push.RULES + rules_tasks.RULES + rules_groups.RULES \
    + rules_requests.RULES + rules_ig_writes.RULES + rules_ig_projects.RULES + rules_achievements.RULES \
    + rules_users.RULES + rules_accounts.RULES + rules_signup.RULES + rules_erase.RULES
# Last: rows an earlier write left in one copy only, then the rules above on what is left.
RULES = RULES + [("carried", rules_carried.make(RULES))]
assert all(isinstance(r, tuple) and len(r) == 2 for r in RULES), "every rule is (code, rule)"
# Row checks compare what each write changed (see core.run).
ROWS = "delta"
__all__ = ["NAME", "ROWS", "RULES", "fixtures", "hook_view", "read_requests", "rows_for", "setup_writes", "write_requests"]
