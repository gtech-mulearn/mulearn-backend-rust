"""Wave 5b media, the media file route (`mf:`): `GET` and `HEAD /muback-media/<path>` on both servers.

The setup writes the same files into both servers' media folders (`m_common.roots`), under `w5m<seed>-files/`, all
with the same modification time (WHEN, UTC): a PNG, an HTML page, a PDF, an SVG, a gzip text file, a file of an
unknown type, a file with a non-ASCII name, a folder with a PNG in it, a link to the PNG under another name, and a
link to a file outside both folders (W5-MDA-1). The answers' file headers (type, length, modification time,
disposition, policy, encoding) must match wherever both serve the file; the requests carry no Origin, as an image
load does not. The last request removes the files and the outside file.

No rows change (`mf` has none).
"""

from __future__ import annotations

import calendar
import gzip
import os
import shutil
import tempfile
import time
from pathlib import Path

from .m_common import WHEN, png, roots

KEEP = ("content-type", "content-length", "last-modified", "content-disposition", "content-security-policy",
        "content-encoding")
# A 304 has no body: its Content-Length (0 from Django's middleware, none from Rust) is not compared.
NOT_MODIFIED = tuple(h for h in KEEP if h != "content-length")
FILES = {"a.png": png(4, 3), "page.html": b"<html><script>alert(1)</script></html>", "pic.svg":
         b'<svg xmlns="http://www.w3.org/2000/svg"/>', "doc.pdf": b"%PDF-1.4\n%parity\n",
         "notes.txt.gz": gzip.compress(b"parity notes\n", mtime=0), "data.weird": b"\x00\x01parity",
         "caf\u00e9.png": png(2, 2), "sub/b.png": png(1, 1)}
STAMP = calendar.timegm(time.strptime(WHEN, "%Y-%m-%d %H:%M:%S"))


def folder(seed: int) -> str:
    return f"w5m{seed}-files"


def http_date(stamp: int, form: str = "%a, %d %b %Y %H:%M:%S GMT") -> str:
    return time.strftime(form, time.gmtime(stamp))


def mf_fixtures(db: str, seed: int) -> dict:
    return {"folder": folder(seed)}


def mf_setup(args, fx: dict, seed: int) -> None:
    outside = Path(tempfile.mkdtemp(prefix="w5m-outside-"))
    (outside / "secret.png").write_bytes(png(5, 5))
    fx["outside"] = outside
    for root in roots().values():
        base = root / folder(seed)
        shutil.rmtree(base, ignore_errors=True)
        (base / "sub").mkdir(parents=True)
        for name, data in FILES.items():
            (base / name).write_bytes(data)
            os.utime(base / name, (STAMP, STAMP))
        os.utime(base / "sub", (STAMP, STAMP))
        (base / "alias.html").symlink_to("a.png")
        (base / "out.png").symlink_to(outside / "secret.png")
    os.utime(outside / "secret.png", (STAMP, STAMP))


def forget_mf(fx: dict, seed: int) -> None:
    for root in roots().values():
        shutil.rmtree(root / folder(seed), ignore_errors=True)
    if fx.get("outside"):
        shutil.rmtree(fx["outside"], ignore_errors=True)


def mf_write_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    base = f"/muback-media/{folder(seed)}/"

    def get(name, path, method="GET", served=True, headers=None, prefix=base, keep=KEEP):
        req = {"name": f"mf:{name}", "method": method, "path": prefix + path, "no_origin": True,
               "meta": {"seed": seed, "user": None, "fx": fx}}
        if served:
            req["keep_headers"] = keep
        if headers:
            req["headers"] = headers
        reqs.append(req)
        return req

    for name in ("a.png", "page.html", "pic.svg", "doc.pdf", "notes.txt.gz", "data.weird", "sub/b.png"):
        get(name, name)
    get("non-ascii name", "caf\u00e9.png")
    get("HEAD a.png", "a.png", "HEAD")
    get("HEAD page.html", "page.html", "HEAD")
    since = http_date(STAMP)

    def cached(name, path, method="GET", when=since):
        get(name, path, method, headers={"If-Modified-Since": when}, keep=NOT_MODIFIED)

    cached("not modified", "a.png")
    cached("not modified page", "page.html")
    cached("not modified pdf", "doc.pdf")
    cached("not modified gzip", "notes.txt.gz")
    cached("not modified HEAD", "a.png", "HEAD")
    cached("not modified RFC 850", "a.png", when=http_date(STAMP, "%A, %d-%b-%y %H:%M:%S GMT"))
    cached("not modified asctime", "a.png", when=http_date(STAMP, "%a %b %d %H:%M:%S %Y"))
    get("modified since", "a.png", headers={"If-Modified-Since": http_date(STAMP - 60)})
    get("bad If-Modified-Since", "a.png", headers={"If-Modified-Since": "yesterday"})
    get("link inside", "alias.html")
    get("missing", "missing.png", served=False)
    get("HEAD missing", "missing.png", "HEAD", served=False)
    get("folder", "sub", served=False)
    get("folder slash", "sub/", served=False)
    get("dot dot inside", "sub/../a.png", served=False)
    get("dot dot out", "../../etc/hostname", served=False)
    get("encoded dot dot", "%2e%2e/%2e%2e/etc/hostname", served=False)
    get("absolute", "/etc/hostname", served=False, prefix="/muback-media/")
    get("nul", "a.png%00.html", served=False)
    get("link outside", "out.png", served=False)
    reqs[-1]["after"] = lambda args: forget_mf(fx, seed)
    return reqs
