"""Wave 5b media, profile covers with the media worker on (`cv:`): `GET`, `POST` (multipart field `cover`) and
`DELETE /api/v1/dashboard/profile/cover-pic/` on both servers.

ADR 0015 (an owner decision): with the five `MEDIA_*` settings Rust sends a new cover to R2 through the media worker
(a `user_cover` upload and grant, the bytes sent to the worker, which reports them stored, then the image attached
to the user), while Django writes `user/cover/<id>.png` into its media folder. User `c1` uploads, replaces, sends a
GIF and deletes; `c2` sends the refused bodies. Neither has a cover before the seed.

Rows (`cv`): the users' media rows (`m_common.asset_rows`), their `user`/`cover` attachments, the cover file in
the server's own media folder (size and SHA-256), and the uploads the media-worker fake took from that server, as
the worker read their grants. The last request removes the rows and the cover files.
"""

from __future__ import annotations

import hashlib
import re

from ..core import sql
from ..upstream import MEDIA_CALLBACK, MEDIA_PUTS, PARTNER_LOCK
from .m_common import UUID4, adder, asset_rows, drop_assets, multipart, people, png, roots, side

BASE = "/api/v1/dashboard/profile/"
CHECK = ("cv",)
MiB = 1024 * 1024
GIF = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff!\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00" \
      b"\x01\x00\x01\x00\x00\x02\x02D\x01\x00;"


def cv_fixtures(db: str, seed: int) -> dict:
    fx = {}
    fx["c1"], fx["c2"] = people(db, seed, 5, 2)
    fx["first"], fx["second"] = png(30, 10), png(12, 40)
    return fx


def cv_setup(args, fx: dict, seed: int) -> None:
    fx["args"] = args
    MEDIA_CALLBACK.update({"dj": args.django, "rs": args.rust})


def cover_file(path) -> list[str]:
    data = path.read_bytes()
    return [str(len(data)), hashlib.sha256(data).hexdigest()[:16]]


def cv_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    fx = meta["fx"]
    who = {fx[k][0]: k for k in ("c1", "c2")}
    me = side(fx["args"], db)
    ids = ", ".join("'" + i + "'" for i in who)
    out = asset_rows(db, who)
    out += [["attached", who[t], purpose, status] for t, purpose, status in sql(db, f"""
        SELECT a.target_id, m.purpose, CAST(m.status AS CHAR) FROM media_attachment a JOIN media_asset m
        ON m.id = a.media_id WHERE a.target_type = 'user' AND a.role = 'cover' AND a.target_id IN ({ids})""")]
    for uid, key in who.items():
        path = roots()[me] / "user" / "cover" / f"{uid}.png"
        if path.exists():
            out.append(["file", key, *cover_file(path)])
    with PARTNER_LOCK:
        puts = [p for p in MEDIA_PUTS if p["side"] == me and (p["grant"].get("claims") or {}).get("sub") in who]
    for p in puts:
        claims = p["grant"]["claims"]
        out.append(["put", who[claims["sub"]], str(p["status"]), claims["purpose"], str(claims["max_bytes"]),
                    str(claims["max_dim"]), re.sub(UUID4, "<uuid4>", p["grant"]["storage_key"]), p["ctype"] or "-",
                    str(p["size"]), p["sha"]])
    return out


def forget_cv(args, fx: dict, seed: int) -> None:
    drop_assets(args, [fx[k][0] for k in ("c1", "c2")])
    for root in roots().values():
        for k in ("c1", "c2"):
            (root / "user" / "cover" / f"{fx[k][0]}.png").unlink(missing_ok=True)


def form(parts) -> dict:
    body, ctype = multipart(parts)
    return {"body": body, "ctype": ctype}


def cv_write_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "cv:", BASE, fx, seed, CHECK)

    def send(name, who, parts):
        sent = form(parts)
        return add(name, "POST", "cover-pic/", who, sent["body"], ctype=sent["ctype"])

    add("get none", "GET", "cover-pic/", "c1")
    add("get anonymous", "GET", "cover-pic/", None)
    send("upload", "c1", [("cover", "first.png", "image/png", fx["first"])])
    add("get after upload", "GET", "cover-pic/", "c1")
    send("replace", "c1", [("cover", "second.png", "image/png", fx["second"])])
    send("gif", "c1", [("cover", "c.gif", "image/gif", GIF)])
    send("no file", "c2", [("other", None, None, b"x")])
    send("text file", "c2", [("cover", "c.txt", "text/plain", b"plain text")])
    send("too big", "c2", [("cover", "big.png", "image/png", png(2, 2, 5 * MiB))])
    add("delete", "DELETE", "cover-pic/", "c1")
    add("delete again", "DELETE", "cover-pic/", "c1")
    add("get after delete", "GET", "cover-pic/", "c1")
    reqs[-1]["after"] = lambda args: forget_cv(args, fx, seed)
    return reqs
