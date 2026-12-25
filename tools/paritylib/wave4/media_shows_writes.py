"""Wave 4c, media content (`md:`), the write phase on `media_shows.setup_md`'s rows: creates of every show by the
Admin (announced: Office Hours to the learners of its groups, the campus shows in one broadcast), by the
Associate (not announced, with the note) and by the IG Lead (announced only to a group they lead), edits, soft
deletes, the Office Hours poster (a multipart upload, which both servers store on local disk, and a poster URL on
the local fake upstream, handed to the poster worker), the CSV import and the export after the writes.

Numbered cases sent: W4-MED-4 (repeated interest group ids, links replaced or kept by an edit), -5 (a poster URL),
-6 (an upload that is not an image), -7 (a short CSV row, a `file` field that is not a file), -8 (a group name
with an accent left off), -9 (list order). No poster URL leaves the machine: they name the parity fake upstream.
After a write only one server takes or makes differently (`MD_KEEP`), `comics_even.mirror` copies Rust's rows of
the seed over Django's, so later requests start alike. Every request checks `md`; the last one removes what the
seed made.
"""

from __future__ import annotations

from ..core import UPSTREAM_PORT
from .c_common import NEW, adder, chain, csv_bytes, day, dmy, mark, multipart, nth, png
from .comics_even import mirror
from .media_shows import D, forget_md, md_tables

POSTER = f"http://127.0.0.1:{UPSTREAM_PORT}/w4c/poster.png"  # the parity fake upstream answers it
MASK = NEW + (r"\.response(.*\.)?(poster_thumbnail|poster|poster_url)",)
MD_KEEP = ("w oh create repeated group", "w oh create poster ftp", "w oh edit poster url", "w oh edit other poster key",
           "w import")


def md_write_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "md:", D, fx, seed, check=("md",))
    m, ig, rec = mark(seed), fx["ig"], fx["rec"]
    oh = {"title": f"{m} md office hours", "date": dmy(10), "time": "18:30", "performer": f"{m} Asha",
          "designation": "Engineer", "description": f"{m} ask anything", "link": "https://meet.parity.example/oh",
          "interest_groups": [ig["HW"]]}
    # Office Hours creates
    add("w oh create", "POST", "office-hours/", "admin", oh, mask=MASK)
    add("w oh create iso date", "POST", "office-hours/", "admin", {**oh, "date": day(10)})
    add("w oh create no time", "POST", "office-hours/", "admin", {k: v for k, v in oh.items() if k != "time"})
    add("w oh create bad time", "POST", "office-hours/", "admin", {**oh, "time": "25:61"})
    add("w oh create unknown group", "POST", "office-hours/", "admin", {**oh, "interest_groups": [fx["nope"]]})
    add("w oh create repeated group", "POST", "office-hours/", "assoc",
        {**oh, "title": f"{m} md oh twice", "interest_groups": [ig["HW"], ig["HW"]]}, mask=MASK)
    add("w oh create unknown field", "POST", "office-hours/", "admin", {**oh, "venue": "hall"})
    add("w oh create poster url", "POST", "office-hours/", "assoc",
        {**oh, "title": f"{m} md oh poster", "poster_thumbnail": POSTER, "interest_groups": []}, mask=MASK)
    add("w oh create poster ftp", "POST", "office-hours/", "assoc", {**oh, "poster_thumbnail": "ftp://x.example/p.png"})
    form = {k: v for k, v in oh.items() if k != "interest_groups"}
    add("w oh create upload", "POST", "office-hours/", "admin", mask=MASK,
        **multipart({**form, "title": f"{m} md oh upload"}, {"poster_thumbnail": ("poster.png", "image/png", png(seed))}))
    add("w oh create upload not image", "POST", "office-hours/", "admin",
        **multipart({**form, "title": f"{m} md oh text"}, {"poster_thumbnail": ("poster.png", "image/png", b"<html>")}))
    add("w oh create by iglead", "POST", "office-hours/", "iglead",
        {**oh, "title": f"{m} md oh lead", "interest_groups": [ig["AI"]]}, mask=MASK)
    add("w oh create by iglead other group", "POST", "office-hours/", "iglead",
        {**oh, "title": f"{m} md oh lead two", "interest_groups": [ig["AI"], ig["HW"]]}, mask=MASK)
    add("w oh create by plain", "POST", "office-hours/", "plain", oh)
    add("w oh create anon", "POST", "office-hours/", None, oh)
    # the campus shows
    smt = {"topic": f"{m} md salt mango", "campus": f"{m} College", "zone": nth(("NORTH", "SOUTH"), seed),
           "date": day(12), "time": "17:00", "description": f"{m} stories", "link": "https://meet.parity.example/smt"}
    add("w smt create", "POST", "salt-mango-tree/", "admin", smt, mask=MASK)
    add("w smt create by assoc", "POST", "salt-mango-tree/", "assoc", {**smt, "topic": f"{m} md smt assoc"}, mask=MASK)
    add("w smt create no campus", "POST", "salt-mango-tree/", "admin", {k: v for k, v in smt.items() if k != "campus"})
    add("w smt create bad zone", "POST", "salt-mango-tree/", "admin", {**smt, "zone": "EAST"})
    add("w smt create title field", "POST", "salt-mango-tree/", "admin", {**smt, "title": f"{m} md smt title"})
    add("w is create", "POST", "inspiration-station/", "admin",
        {**smt, "topic": f"{m} md inspiration", "zone": "CENTRAL"}, mask=MASK)
    gys = {"title": f"{m} md superpowers", "date": day(9), "time": "16:00:00", "description": f"{m} skills",
           "performer": f"{m} Ravi", "designation": "Designer", "campus": f"{m} College",
           "link": "https://meet.parity.example/gys"}
    add("w gys create", "POST", "grab-your-superpowers/", "admin", gys, mask=MASK)
    add("w gys create dmy date", "POST", "grab-your-superpowers/", "admin", {**gys, "date": dmy(9)})
    add("w gys create by iglead", "POST", "grab-your-superpowers/", "iglead",
        {**gys, "title": f"{m} md gys lead"}, mask=MASK)
    # edits and deletes
    add("w oh edit", "PATCH", f"office-hours/{rec['oh']}/", "assoc",
        {"title": f"{m} md oh edited", "interest_groups": [ig["HW"], ig["CRE"]]}, mask=MASK)
    add("w oh edit keep links", "PATCH", f"office-hours/{rec['oh']}/", "assoc", {"description": f"{m} new text"},
        mask=MASK)
    add("w oh edit own poster", "PATCH", f"office-hours/{rec['oh']}/", "admin",
        {"poster_thumbnail": f"media_content/posters/w4c{seed}-oh.png"}, mask=MASK)
    add("w oh edit poster url", "PATCH", f"office-hours/{rec['oh']}/", "admin", {"poster_thumbnail": POSTER},
        mask=MASK)
    add("w oh edit clear poster", "PATCH", f"office-hours/{rec['oh']}/", "admin", {"poster_thumbnail": None},
        mask=MASK)
    add("w oh edit other poster key", "PATCH", f"office-hours/{rec['oh']}/", "admin",
        {"poster_thumbnail": "media/poster/4.webp"})
    add("w oh edit iso date", "PATCH", f"office-hours/{rec['oh']}/", "admin", {"date": day(11)})
    add("w smt edit zone", "PATCH", f"salt-mango-tree/{rec['smt']}/", "assoc", {"zone": "CENTRAL"}, mask=MASK)
    add("w smt edit wrong show", "PATCH", f"office-hours/{rec['smt']}/", "admin", {"title": f"{m} md x"})
    add("w oh edit deleted", "PATCH", f"office-hours/{rec['del']}/", "admin", {"title": f"{m} md y"})
    add("w oh edit by plain", "PATCH", f"office-hours/{rec['oh']}/", "plain", {"title": f"{m} md z"})
    add("w is edit time", "PATCH", f"inspiration-station/{rec['is']}/", "admin", {"time": "19:00:00"}, mask=MASK)
    add("w gys delete by plain", "DELETE", f"grab-your-superpowers/{rec['gys']}/", "plain")
    add("w gys delete", "DELETE", f"grab-your-superpowers/{rec['gys']}/", "iglead")
    add("w gys delete again", "DELETE", f"grab-your-superpowers/{rec['gys']}/", "admin")
    add("w smt delete wrong show", "DELETE", f"inspiration-station/{rec['smt']}/", "admin")
    # reads of the new state
    add("w oh list", "GET", f"office-hours/?search={m}%20md", None, mask=MASK)
    add("w oh detail", "GET", f"office-hours/{rec['oh']}/", None, mask=MASK)
    add("w smt list zone", "GET", f"salt-mango-tree/?zone=CENTRAL&search={m}%20md", None, mask=MASK)
    add("w gys detail deleted", "GET", f"grab-your-superpowers/{rec['gys']}/", None)
    # the CSV import
    head = ["content_type", "title", "topic", "date", "time", "performer", "designation", "description", "link",
            "interest_groups", "campus", "zone", "poster_thumbnail"]
    t = lambda k: f"{m} md csv {k}"  # noqa: E731
    rows = [["office_hours", t("oh"), "", dmy(14), "18:00", "Asha", "Engineer", f"{m} csv", "https://x.example/1",
             "Hardware Hacking", "", "", ""],
            ["office_hours", t("oh accent"), "", dmy(15), "18:00", "Asha", "Engineer", "", "", "Creative Design",
             "", "", ""],
            ["office_hours", t("oh poster"), "", dmy(16), "18:00", "", "", "", "", "", "", "", POSTER],
            ["office_hours", t("oh bad date"), "", day(16), "18:00", "", "", "", "", "", "", "", ""],
            ["salt_mango_tree", "", t("smt"), day(17), "17:00", "", "", "", "", "", f"{m} College", "NORTH", ""],
            ["inspiration_station", "", t("is"), day(18), "17:00", "", "", "", "", "", f"{m} College", "SOUTH", ""],
            ["grab_your_superpowers", t("gys"), "", day(19), "16:00", "Ravi", "Designer", "", "", "",
             f"{m} College", "", ""],
            ["radio", t("radio"), "", day(20), "16:00"],
            ["grab_your_superpowers", t("gys short"), "", day(21)]]
    sheet = lambda data, ctype="text/csv": multipart({}, {"file": ("shows.csv", ctype, data)})  # noqa: E731
    add("w import", "POST", "bulk/import/", "admin", mask=MASK, **sheet(csv_bytes([head, *rows])))
    add("w import by assoc", "POST", "bulk/import/", "assoc", mask=MASK,
        **sheet(csv_bytes([head, ["salt_mango_tree", "", t("smt assoc"), day(22), "17:00", "", "", "", "", "",
                                  f"{m} College", "CENTRAL", ""]])))
    add("w import wrong type", "POST", "bulk/import/", "admin", **sheet(csv_bytes([head, rows[0]]), "application/json"))
    add("w import no file", "POST", "bulk/import/", "admin", **multipart({"note": "none"}, {}))
    add("w import file as text", "POST", "bulk/import/", "admin", **multipart({"file": "content_type,title"}, {}))
    add("w import by plain", "POST", "bulk/import/", "plain", **sheet(csv_bytes([head, rows[0]])))
    add("w export after", "GET", "bulk/export/office_hours/", "assoc", mask=MASK)
    add("w export by plain", "GET", "bulk/export/office_hours/", "plain")
    tables = md_tables(seed)
    for req in reqs:
        if req["name"].removeprefix("md:") in MD_KEEP:
            req["after"] = chain(req.get("after"), lambda args: mirror(args, "rs", tables))
    reqs[-1]["after"] = chain(reqs[-1].get("after"), lambda args: forget_md(args, fx, seed))
    return reqs
