"""Wave 5a karma voucher writes (`kv:w ...`), on the rows `c_vouchers.kv_setup` adds.

In order: the list (a page, a search, two sorts), the export and the template over the setup's four vouchers;
creates (by muid, by email, by an Associate) and the creates both servers refuse alike; the creates only Django
takes (a voucher to the caller, a deleted task, a karma past INT); edits and deletes, of an unclaimed, a claimed and
a missing voucher; imports (valid rows, failed rows beside a valid one, a negative karma, a row repeated in the
file, no file, a file that is no workbook, a missing header); the list again; then the voucher with today's first
code is deleted and one more created, which each server numbers its own way (W5-KV-2).

Codes: the setup holds `P<today>0001`, so both servers number the creates and imports 0002 on alike; a voucher
only Django made is removed from its copy right after (an `after` hook), so the next code is the same again.
"""

from __future__ import annotations

from .c_common import NEW, adder, chain, multipart, upload
from .c_vouchers import BASE, HEADERS, drop_dj, forget_kv, missing


def kv_write_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "kv:", BASE, fx, seed, check=("kv",))
    live, gone, h1, h2, h3 = fx["live"], fx["gone"], fx["h1"], fx["h2"], fx["h3"]
    v1, v2, v3, v4 = fx["v"]
    tag = f"W5C{seed}"

    def create(name, who, user, month, week, karma=5, task=None, **kw):
        body = {"user": user, "task": task or live, "karma": karma, "month": month, "week": week}
        return add(name, "POST", "create/" if len(reqs) % 2 else "", who, body, mask=NEW, **kw)

    add("w list", "GET", "", "admin")
    add("w list search", "GET", "?search=meetup", "admin")
    add("w list sort karma", "GET", "?sortBy=-karma", "admin")
    add("w list sort code page", "GET", "?sortBy=code&perPage=2&pageIndex=2", "admin")
    add("w export", "GET", "export/", "admin")
    add("w template", "GET", "base-template/", "admin")

    create("w create", "admin", h1[1], "April", "W3", karma=50)
    create("w create by email", "admin", h2[2], "May", "W1")
    create("w create by associate", "assoc", h3[1], "June", "W2", karma=6)
    create("w create repeat", "admin", h1[1], "April", "W3", karma=50)
    create("w create karma 0", "admin", h2[1], "July", "W1", karma=0)
    create("w create bad month week", "admin", h2[1], "Smarch", "W9")
    create("w create unknown user", "admin", f"nobody-{tag.lower()}@parity.invalid", "July", "W1")
    create("w create unknown task", "admin", h2[1], "July", "W1", task=f"#w5c{seed}-none")
    create("w create learner", "learner", h2[1], "July", "W1")
    create("w create karma past int", "admin", h2[1], "July", "W2", karma=3_000_000_000)
    create("w create self", "admin", fx["admin"][1], "July", "W3",
           after=drop_dj(f"user_id = '{fx['admin'][0]}'"))
    create("w create deleted task", "admin", h2[1], "July", "W4", task=gone,
           after=drop_dj(f"task_id = '{fx['task_gone']}'"))

    add("w edit", "PATCH", f"update/{v1}/", "admin", {"new_karma": 15, "new_week": "W2"}, mask=NEW)
    add("w edit holder and task", "PATCH", f"delete/{v1}/", "assoc", {"new_user": h3[1], "hashtag": live}, mask=NEW)
    add("w edit claimed", "PATCH", f"update/{v2}/", "admin", {"new_karma": 25})
    add("w edit missing", "PATCH", f"update/{missing(seed)}/", "admin", {"new_karma": 25})
    add("w edit karma 0", "PATCH", f"update/{v1}/", "admin", {"new_karma": 0})
    add("w edit bad week", "PATCH", f"update/{v1}/", "admin", {"new_week": "W0"})
    add("w edit learner", "PATCH", f"update/{v1}/", "learner", {"new_karma": 3})
    add("w delete", "DELETE", f"delete/{v3}/", "admin")
    add("w delete claimed", "DELETE", f"update/{v2}/", "admin")
    add("w delete missing", "DELETE", f"delete/{missing(seed)}/", "admin")

    def imp(name, rows=None, **kw):
        return add(name, "POST", "import/", "admin", **(upload(rows) if rows else {}), **kw)

    imp("w import", [HEADERS, [h1[1], 7, live, "July", "W1", f"{tag} imp", None],
                     [h2[1], 8, live, "August", None, None, f"{tag} ev"]])
    imp("w import failed rows", [HEADERS, [f"nobody-{tag.lower()}", 9, live, "September", "W1", None, None],
                                 [h1[1], 0, live, "September", "W1", None, None],
                                 [h1[1], 9, f"#w5c{seed}-none", "September", "W1", None, None],
                                 [h1[1], 9, live, "Smarch", "W1", None, None],
                                 [h2[1], 9, live, "September", "W7", None, None],
                                 [h3[1], 9, live, "October", "W1", f"{tag} ok", None]])
    imp("w import negative karma", [HEADERS, [h3[1], -4, live, "November", "W2", None, None]],
        after=drop_dj("karma < 0"))
    imp("w import repeated row", [HEADERS, [h1[1], 3, live, "December", "W1", None, None],
                                  [h1[1], 3, live, "December", "W1", None, None]],
        after=drop_dj(f"user_id = '{h1[0]}' AND month = 'December' AND week = 'W1'"))
    imp("w import no file", **multipart({"note": "no file"}, {}))
    add("w import not a workbook", "POST", "import/", "admin", **upload(raw=b"muid,karma\nnot,a workbook\n"))
    imp("w import missing header", [HEADERS[:-1], [h1[1], 2, live, "May", "W5", None]])
    imp("w import empty sheet", [[]])
    add("w list after", "GET", "?sortBy=code&perPage=20", "admin", mask=NEW)

    add("w delete coded", "DELETE", f"delete/{v4}/", "admin")
    create("w create after delete", "admin", h2[1], "December", "W5", karma=11)
    reqs[-1]["after"] = chain(reqs[-1].get("after"), lambda args: forget_kv(args, fx, seed))
    return reqs
