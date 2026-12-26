"""Wave 5b media, the worker's calls (`mw:`): `POST media/internal/uploads/<upload_id>/complete/` and
`GET media/internal/<media_id>/resolve/`, with the run's `X-Media-Service-Key` (a test value), on both servers.

The setup writes the media rows of one learner (`w`) with fixed ids, identically in both copies, one per case:
unexpired `PENDING` uploads to complete (`ok`, `again`, `bad`, `big`), an expired one (`old`, W5-MDA-3), `READY`,
`ATTACHED` (public and private), `DELETING` and `FAILED` ones. Each request names its row by key.

Rows (`mw`): the area's media rows (`m_common.asset_rows`). The last request removes them from both copies.
"""

from __future__ import annotations

from .m_common import adder, asset, asset_rows, drop_assets, insert, media_id, people, service_key

BASE = "/api/v1/media/internal/"
CHECK = ("mw",)
LATER, PAST = "2099-01-01 00:00:00", "2020-01-01 00:00:00"
CASES = {"ok": ("PENDING", LATER), "again": ("PENDING", LATER), "bad": ("PENDING", LATER), "big": ("PENDING", LATER),
         "old": ("PENDING", PAST), "ready": ("READY", LATER), "shown": ("ATTACHED", None),
         "hidden": ("ATTACHED", None), "gone": ("DELETING", None), "failed": ("FAILED", None)}


def mw_fixtures(db: str, seed: int) -> dict:
    fx = {"w": people(db, seed, 4, 1)[0]}
    fx["rows"] = {k: asset(seed, "mw", k, fx["w"][0], status, expires) for k, (status, expires) in CASES.items()}
    for k in ("ready", "shown", "hidden"):
        fx["rows"][k].update(mime_type="image/webp", size_bytes=2048, width=64, height=32, etag="w5m-etag")
    fx["rows"]["hidden"]["visibility"] = "PRIVATE"
    return fx


def mw_setup(args, fx: dict, seed: int) -> None:
    for row in fx["rows"].values():
        insert(args, "media_asset", row)


def mw_rows(db: str, check: str, meta: dict) -> list[list[str]]:
    return asset_rows(db, {meta["fx"]["w"][0]: "w"})


def report(row: dict, **over) -> dict:
    """What the worker reports for a stored upload of `row`."""
    body = {"media_id": row["id"], "storage_key": row["storage_key"], "mime_type": "image/webp",
            "size_bytes": 1234, "width": 640, "height": 320, "etag": "w5m-stored"}
    body.update(over)
    return {k: v for k, v in body.items() if v is not None}


def mw_write_requests(fx: dict, seed: int) -> list[dict]:
    reqs: list[dict] = []
    add = adder(reqs, "mw:", BASE, fx, seed, CHECK)
    rows, key = fx["rows"], service_key()

    def done(name, case, body, headers=None, **extra):
        upload = rows[case]["upload_id"] if case in rows else case
        return add(name, "POST", f"uploads/{upload}/complete/", None, body,
                   headers=key if headers is None else headers, **extra)

    bad = rows["bad"]
    done("complete no key", "ok", report(rows["ok"]), headers={})
    done("complete wrong key", "ok", report(rows["ok"]), headers={"X-Media-Service-Key": "not-the-key"})
    done("complete", "ok", report(rows["ok"]))
    done("complete repeated", "ok", report(rows["ok"], size_bytes=99))
    done("complete without etag", "again", report(rows["again"], etag=None, width=70000))
    done("complete unknown", media_id(seed, "mw", "nobody", "upl_"), report(bad))
    done("complete other media", "bad", report(bad, media_id=rows["ok"]["id"]))
    done("complete other key", "bad", report(bad, storage_key="interest_group/cover/other.webp"))
    done("complete png", "bad", report(bad, mime_type="image/png"))
    done("complete no mime", "bad", report(bad, mime_type=None))
    for name, field, value in (("zero width", "width", 0), ("text height", "height", "32"),
                               ("bool size", "size_bytes", True), ("float size", "size_bytes", 1.5),
                               ("negative size", "size_bytes", -5), ("no size", "size_bytes", None)):
        done(f"complete {name}", "bad", report(bad, **{field: value}))
    done("complete long etag", "bad", report(bad, etag="e" * 129))
    done("complete number etag", "bad", report(bad, etag=5))
    done("complete form body", "bad", {k: str(v) for k, v in report(bad).items()}, form=True)
    done("complete array body", "bad", [report(bad)])
    done("complete size beyond column", "big", report(rows["big"], size_bytes=2 ** 32))
    done("complete expired", "old", report(rows["old"]))
    done("complete ready", "ready", report(rows["ready"]))
    done("complete ready other media", "ready", report(rows["ready"], media_id=bad["id"]))
    done("complete attached", "shown", report(rows["shown"]))
    done("complete deleting", "gone", report(rows["gone"]))
    done("complete failed", "failed", report(rows["failed"]))

    def resolve(name, mid, headers=None):
        return add(name, "GET", f"{mid}/resolve/", None, headers=key if headers is None else headers)

    resolve("resolve", rows["shown"]["id"])
    resolve("resolve no key", rows["shown"]["id"], {})
    resolve("resolve wrong key", rows["shown"]["id"], {"X-Media-Service-Key": key["X-Media-Service-Key"] + "x"})
    resolve("resolve private", rows["hidden"]["id"])
    resolve("resolve ready", rows["ready"]["id"])
    resolve("resolve deleting", rows["gone"]["id"])
    resolve("resolve unknown", media_id(seed, "mw", "nothing"))
    resolve("resolve short id", "med_short")
    resolve("resolve upload id", rows["shown"]["upload_id"])
    reqs[-1]["after"] = lambda args: drop_assets(args, [fx["w"][0]])
    return reqs
