"""Wave 5 areas of 5b media: the media routes, the file route and covers.

AREAS maps an area prefix (two letters, the request names start with "<area>:") to
(read fixtures, read requests, write fixtures, setup, write requests, rows); RULES lists (code, rule) pairs,
each wrapped with `scope.scoped` to its own areas. Filled by the area's parity work.
"""

AREAS: dict = {}
RULES: tuple = ()
