"""Wave 4b `og:` writes on the rows `setup_og` adds: merge previews and merges, transfers (Admin, the capability
holder, a learner), imports of small workbooks built here, and the uncalled affiliation, organisation and department
aliases. Every write checks the `og` rows; the last removes what the seed made (`forget_og`)."""

from __future__ import annotations

import io
import zipfile

from .b_common import adder, chain, drop_cache, fixed, mark, multipart, workbook
from .orgs_left import D, ROOT, VERSION, event_in, forget_og

XLSX = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
HEAD = ["title", "code", "org_type", "affiliation", "district"]
NS = "http://schemas.openxmlformats.org"


def og_write_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "og:", ROOT + D, fx, seed, check=("og",))
    merges(add, fx, seed)
    transfers(add, fx, seed)
    imports(add, fx, seed)
    aliases(add, fx, seed)
    reqs[-1]["after"] = chain(reqs[-1].get("after"), lambda args: forget_og(args, fx, seed))
    return reqs


def merges(add, fx: dict, seed: int) -> None:
    m, codes, dst = "merge_organizations/", fx["codes"], fx["ids"]["ogdst"]
    src, nope = codes["ogsrc"], fixed(seed, "og", "nowhere")
    # previews of known rows: the source's memberships, college row and event (W3-ORG-3, W4-ORG-5)
    add("w preview", "GET", f"{m}{dst}/?source_org={src}", "admin", check=(), before=event_in(fx, seed))
    add("w preview body", "GET", f"{m}{dst}/", "admin", {"source_org": src}, check=())
    add("w preview other type", "GET", f"{m}{dst}/?source_org={codes['ogco1']}", "admin", check=())  # W4-ORG-8
    add("merge learner", "PATCH", f"{m}{dst}/", "learner", {"source_org": src})
    add("merge no source", "PATCH", f"{m}{dst}/", "admin", {})
    add("merge null source", "PATCH", f"{m}{dst}/", "admin", {"source_org": None})
    add("merge unknown source", "PATCH", f"{m}{dst}/", "admin", {"source_org": f"NOPE{seed}"})
    add("merge unknown destination", "PATCH", f"{m}{nope}/", "admin", {"source_org": src})
    add("merge self", "PATCH", f"{m}{dst}/", "admin", {"source_org": codes["ogdst"]})
    add("merge other type", "PATCH", f"{m}{dst}/", "admin", {"source_org": codes["ogco1"]})  # W4-ORG-8
    add("merge", "PATCH", f"{m}{dst}/", "admin", {"source_org": src})  # W3-ORG-4, -5, -6
    add("merge again", "PATCH", f"{m}{dst}/", "admin", {"source_org": src})


def transfers(add, fx: dict, seed: int) -> None:
    c, t = fx["codes"], "transfer/"
    add("transfer learner", "POST", t, "learner", {"from_id": c["ogtsrc"], "to_id": c["ogtdst"]})
    add("transfer empty", "POST", t, "admin", {})
    add("transfer unknown from", "POST", t, "admin", {"from_id": f"NOPE{seed}", "to_id": c["ogtdst"]})
    add("transfer unknown to", "POST", t, "admin", {"from_id": c["ogtsrc"], "to_id": f"NOPE{seed}"})
    add("transfer self", "POST", t, "admin", {"from_id": c["ogtself"], "to_id": c["ogtself"]})
    add("transfer other type", "POST", t, "admin", {"from_id": c["ogco2"], "to_id": c["ogtdst"]})  # W4-ORG-8
    add("transfer folded", "POST", t, "admin", {"from_id": c["ogtsrc"].lower(), "to_id": c["ogtdst"].lower()})  # W3-ORG-7
    # the capability holder (dynamic_user); the shared version key makes both servers read the grants again
    add("transfer capability", "POST", t, "cap", {"from_id": c["ogcsrc"], "to_id": c["ogcdst"]},
        before=lambda: drop_cache(VERSION))


def sheet(rows: list[list[str]], name: str = "orgs.xlsx") -> dict:
    return multipart({}, {"organisation_list": (name, XLSX, workbook(rows))})


def two_sheets(first: list[list[str]], active: list[list[str]]) -> bytes:
    """W4-ORG-1: a workbook whose active tab is its second sheet (Django reads the active one, Rust the first)."""
    src = zipfile.ZipFile(io.BytesIO(workbook(first)))
    second = zipfile.ZipFile(io.BytesIO(workbook(active))).read("xl/worksheets/sheet1.xml")
    sheet_type = "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"
    edits = {
        "[Content_Types].xml": ("</Types>", f'<Override PartName="/xl/worksheets/sheet2.xml" ContentType="{sheet_type}"/>'
                                            "</Types>"),
        "xl/_rels/workbook.xml.rels": ("</Relationships>", f'<Relationship Id="rId2" Type="{NS}/officeDocument/2006/'
                                       'relationships/worksheet" Target="worksheets/sheet2.xml"/></Relationships>'),
    }
    out = io.BytesIO()
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
        for item in src.namelist():
            data = src.read(item).decode()
            if item in edits:
                data = data.replace(*edits[item])
            if item == "xl/workbook.xml":
                data = data.replace("<sheets>", '<bookViews><workbookView activeTab="1"/></bookViews><sheets>').replace(
                    "</sheets>", '<sheet name="Active" sheetId="2" r:id="rId2"/></sheets>')
            z.writestr(item, data)
        z.writestr("xl/worksheets/sheet2.xml", second)
    return out.getvalue()


def import_sheets(fx: dict, seed: int) -> dict[str, tuple[list[list[str]], list[list[str]] | None]]:
    """Each workbook import's sheets by request name: (the first sheet, the active second sheet or None). The
    rules recompute Rust's answer from the first sheet (W4-ORG-1)."""
    t, c, dn = f"{mark(seed)} og imp", f"{mark(seed)}OGI", fx["district"][1]
    affa, codes = f"{mark(seed)} og affa", fx["codes"]
    rows = [HEAD,
            [f"{t} college", f"{c}C", "College", affa, dn],
            [f"{t} company", f"{c}CO", "Company", "", dn],
            [f"{t} community", f"{c}CM", "Community", "", dn],  # Rust tells Discord (W3-ORG-19)
            [f"{t} college", f"{c}C2", "College", affa, dn],  # a title twice in the file
            [f"{t} code twice", f"{c}C", "Company", "", dn],  # a code twice in the file
            [f"{mark(seed).lower()} og ogdst", f"{c}D", "College", affa, dn],  # a stored title, folded (W3-ORG-11)
            [f"{t} stored code", codes["ogdst"], "Company", "", dn],
            ["", f"{c}M", "College", affa, dn],
            [f"{t} no code", "", "College", affa, dn],
            [f"{t} bad district", f"{c}BD", "College", affa, f"Nowhere {mark(seed)}"],
            [f"{t} bad affiliation", f"{c}BA", "College", f"No affiliation {mark(seed)}", dn],
            [f"{t} bad type", f"{c}BT", "Club", "", dn],
            [f"{t} no affiliation", f"{c}NA", "College", "", dn],  # W4-ORG-3
            [f"{t} lower type", f"{c}LT", "college", affa, dn],  # W3-ORG-9
            [f"{t} company affiliation", f"{c}CA", "Company", affa, dn]]  # W4-ORG-3
    # a stored code in other case: Django's serializer refuses the whole file, Rust the row (W3-ORG-11)
    folded = [HEAD, [f"{t} beside", f"{c}B", "Company", "", dn],
              [f"{t} folded code", codes["ogtdst"].lower(), "Company", "", dn]]
    return {"import": (rows, None), "import folded code": (folded, None),
            "import active sheet": ([HEAD, [f"{t} first sheet", f"{c}F", "Company", "", dn]],
                                    [HEAD, [f"{t} active sheet", f"{c}A", "Company", "", dn]]),  # W4-ORG-1
            "import no district header": ([HEAD[:4], [f"{t} headless", f"{c}H", "Company", ""]], None),
            "import empty sheet": ([], None),
            "import learner": ([HEAD, [f"{t} learner", f"{c}L", "Company", "", dn]], None)}


def imports(add, fx: dict, seed: int) -> None:
    i, sheets = "import/", import_sheets(fx, seed)
    for name in ("import", "import folded code"):
        add(name, "POST", i, "admin", **sheet(sheets[name][0]))  # W3-ORG-10, -11
    first, active = sheets["import active sheet"]
    add("import active sheet", "POST", i, "admin",
        **multipart({}, {"organisation_list": ("two.xlsx", XLSX, two_sheets(first, active))}))  # W4-ORG-1
    add("import no file", "POST", i, "admin", **multipart({"note": "none"}, {}))
    add("import not a workbook", "POST", i, "admin",
        **multipart({}, {"organisation_list": ("bad.xlsx", XLSX, b"not a workbook")}))  # W4-ORG-4
    for name in ("import no district header", "import empty sheet"):
        add(name, "POST", i, "admin", **sheet(sheets[name][0]))
    add("import learner", "POST", i, "learner", **sheet(sheets["import learner"][0]))


def aliases(add, fx: dict, seed: int) -> None:
    """The twins no client calls: affiliation `show/` POST, `delete/{id}/` PUT, `edit/{id}/` DELETE; organisation
    `delete/{code}/` PUT and `edit/{code}/` DELETE; department `departments/` POST, `delete/{id}/` PUT,
    `edit/{id}/` DELETE."""
    t, aff, dep, codes = f"{mark(seed)} og", fx["aff"], fx["dep"], fx["codes"]
    a, nope = "institutes/org/affiliation/", fixed(seed, "og", "nowhere")
    add("affiliation create twin", "POST", f"{a}show/", "admin", {"title": f"{t} affnew"})
    add("affiliation create taken", "POST", f"{a}create/", "admin", {"title": f"{t.lower()} AFFNEW"})
    add("affiliation create learner", "POST", f"{a}create/", "learner", {"title": f"{t} afflearner"})
    add("affiliation edit twin", "PUT", f"{a}delete/{aff['affren']}/", "admin", {"title": f"{t} affren2"})
    add("affiliation edit same title", "PUT", f"{a}edit/{aff['affren']}/", "admin", {"title": f"{t} affren2"})  # W3-ORG-14
    add("affiliation edit unknown", "PUT", f"{a}edit/{nope}/", "admin", {"title": f"{t} affnone"})
    add("affiliation delete twin", "DELETE", f"{a}edit/{aff['afffree']}/", "admin")
    add("affiliation delete used", "DELETE", f"{a}delete/{aff['affused']}/", "admin")  # W3-ORG-8
    add("affiliation delete unknown", "DELETE", f"{a}delete/{nope}/", "admin")
    add("org edit twin", "PUT", f"institutes/delete/{codes['ogalpt']}/", "admin",
        {"title": f"{t} alpt renamed", "code": codes["ogalpt"], "org_type": "College", "affiliation": aff["affa"],
         "district": fx["district"][0]})
    add("org delete twin", "DELETE", f"institutes/edit/{codes['ogaled']}/", "admin")  # a community: Discord
    add("department create twin", "POST", "departments/", "admin", {"title": f"{t} dept new"})
    add("department edit twin", "PUT", f"departments/delete/{dep['dep1']}/", "admin", {"title": f"{t} dep1 renamed"})
    add("department delete twin", "DELETE", f"departments/edit/{dep['dep2']}/", "admin")
