"""`scoped`: each rule of an area runs only on that area's requests.

Kept apart from the package's `__init__` so that the area tables (`b_areas`, `c_areas`), which `__init__` imports
first, can use it at import time.
"""


def scoped(prefixes: tuple[str, ...], rules) -> tuple:
    """Each rule of an area runs only on that area's requests, so no rule reads another area's body."""
    def guard(rule):
        return lambda req, *rest: rule(req, *rest) if req["name"].startswith(prefixes) else None
    return tuple((code, guard(rule)) for code, rule in rules)
