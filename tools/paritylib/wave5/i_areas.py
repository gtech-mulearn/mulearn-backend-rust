"""Wave 5 areas of 5b integrations: kkem (`kk`) and qseverse (`qs`).

AREAS maps an area prefix (two letters, the request names start with "<area>:") to
(read fixtures, read requests, write fixtures, setup, write requests, rows); RULES lists (code, rule) pairs,
each wrapped with `scope.scoped` to its own areas. Filled by the area's parity work.
"""

AREAS: dict = {}
RULES: tuple = ()
