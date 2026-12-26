"""The log files the `el:` area writes into `$PARITY_APP_LOGS` (the run's `LOGGER_DIR_PATH`, which both servers
read), and what a reader of them should list.

An entry is written as Django's `log_request_exception` writes one (`mulearnbackend/middlewares.py`): a
`<asctime> ERROR EXCEPTION INFO:` line, then `ID`, `TYPE`, `MESSAGE`, `METHOD`, `PATH`, `AUTH` and `BODY` (JSON
dumped with an indent of 4) and `TRACEBACK`. The files are written in place (truncated, never replaced), so
Django's own handlers, which hold them open for appending, keep writing to the same files.

`grouped` is the list both servers build from entries that parse cleanly: newest first, grouped by id, each field
its distinct values, newest first, an entry older than a patch of its id left out. The rules compare an answer
against it, after `masked` where secret values are concerned (W5-ERR-1). All times are long past, so every patch
line a server writes during the run is newer than every entry.
"""

from __future__ import annotations

import hashlib
import json
import os
from datetime import datetime
from pathlib import Path

# Entry ids as Django makes them: 64 lower-case hex characters (a sha256).
IDS = {k: hashlib.sha256(f"parity-w5b-{k}".encode()).hexdigest()
       for k in ("user", "ig", "report", "secret", "forged", "plain", "slash")}
MASK = "********"
SECRET_WORDS = ("password", "otp", "token", "secret", "code", "key")
TRACE = 'Traceback (most recent call last):\n  File "/app/api/views.py", line 10, in get\n    raise {0}\n{0}'


def folder() -> Path:
    """The run's log folder (`scripts/parity_run.sh` exports it to both servers and to this harness)."""
    return Path(os.environ["PARITY_APP_LOGS"])


def entry(ts: str, key: str, kind: str, message: str, method: str, path: str, auth, body) -> dict:
    return {"ts": ts, "id": IDS[key], "type": kind, "message": message, "method": method, "path": path,
            "auth": auth, "body": body, "trace": TRACE.format(f"{kind}({message!r})")}


def dumped(v) -> str:
    return json.dumps(v, indent=4) if isinstance(v, (dict, list)) else v


def text(entries: list[dict], tail: str = "") -> str:
    out = []
    for e in entries:
        out.append(f"{e['ts']} ERROR EXCEPTION INFO:\nID: {e['id']}\nTYPE: {e['type']}\nMESSAGE: {e['message']}\n"
                   f"METHOD: {e['method']}\nPATH: {e['path']}\nAUTH: \n{dumped(e['auth'])}\nBODY: \n{dumped(e['body'])}\n"
                   f"TRACEBACK: {e['trace']}\n")
    return "".join(out) + tail


def auth(muid: str, **extra) -> dict:
    return {"id": f"id-of-{muid}", "muid": muid, "roles": ["Student"], "expiry": "2026-12-31 00:00:00", **extra}


def base(muids: list[str]) -> list[dict]:
    """Three entries, two of one id, on three real routes (one with a path parameter)."""
    return [entry("2026-12-01 09:00:00,100", "user", "KeyError", "'page'", "GET", "/api/v1/dashboard/user/",
                  auth(muids[0]), {"page": 1}),
            entry("2026-12-02 10:30:00,250", "ig", "ValueError", "bad name", "POST", "/api/v1/dashboard/ig/",
                  auth(muids[1]), {"name": "x", "tags": ["a", "b"]}),
            entry("2026-12-03 11:00:00,300", "user", "KeyError", "'perPage'", "GET", "/api/v1/dashboard/user/",
                  auth(muids[0]), {"perPage": 5}),
            entry("2026-12-03 12:15:00,450", "report", "DoesNotExist", "no report", "PUT",
                  "/api/v1/dashboard/task-report/abc/", auth(muids[1]), {"status": "RESOLVED"})]


def secrets(muid: str) -> list[dict]:
    """An entry whose AUTH and BODY carry secret values (W5-ERR-1), after a clean one."""
    return [entry("2026-12-04 08:00:00,500", "plain", "KeyError", "'x'", "GET", "/api/v1/dashboard/ig/",
                  auth(muid), {"x": 1}),
            entry("2026-12-04 09:00:00,600", "secret", "ValueError", "bad otp", "POST", "/api/v1/dashboard/user/",
                  auth(muid, refresh_token="rt-parity-secret"),
                  {"email": "a@b.c", "password": "pw-parity-secret", "otp": "991100", "nested": {"api_key": "k-parity"}})]


def forged(muid: str) -> list[dict]:
    """An entry whose MESSAGE holds a record marker in the middle of its line (W5-ERR-2)."""
    return [entry("2026-12-05 08:00:00,700", "forged", "ValueError",
                  "see 2026-12-05 09:00:00,000 ERROR EXCEPTION INFO: inside", "POST", "/api/v1/dashboard/ig/",
                  auth(muid), {"q": "z"})]


def not_json(muid: str) -> list[dict]:
    """An entry whose AUTH is not JSON (W5-ERR-6)."""
    return [entry("2026-12-06 08:00:00,800", "plain", "KeyError", "'y'", "GET", "/api/v1/dashboard/ig/",
                  "Bearer not-a-json-value", {"y": 2})]


REQUEST_LOG = ("2026-12-01 09:00:00,100 WARNING Not Found: /api/v1/nothing/\n"
               "2026-12-01 09:05:00,200 WARNING Bad Request: /api/v1/dashboard/ig/\n")
ROOT_LOG = ("2026-12-01 09:00:00,100 WARNING Not Found: /api/v1/nothing/\n"
            '2026-12-01 09:10:00,300 ERROR login failed {"email": "a@b.c", "password": "pw-root-secret"}\n')
SQL_LOG = "2026-12-01 09:00:00,100 DEBUG (0.001) SELECT 1; args=()\n"
ROOT_SECRETS = ("pw-root-secret",)


def write(name: str, content: str) -> None:
    """Writes `<name>.log` in place (the file keeps its inode, so Django's open handlers keep appending to it)."""
    path = folder() / f"{name}.log"
    with open(path, "a+", encoding="utf-8") as f:
        f.seek(0)
        f.truncate()
        f.write(content)


def writer(files: dict[str, str]):
    """A `before` hook that writes these files before each server's call, so both read the same content."""
    return lambda: [write(n, c) for n, c in files.items()]


def read(name: str) -> str:
    return (folder() / f"{name}.log").read_text(encoding="utf-8")


def iso(ts: str) -> str:
    return datetime.strptime(ts.replace(",", "."), "%Y-%m-%d %H:%M:%S.%f").isoformat()


def is_secret(key: str) -> bool:
    return any(w in key.lower() for w in SECRET_WORDS)


def masked(v, secret: bool = False):
    """`v` with every value under a secret key replaced, as Rust's `mask_json` does."""
    if isinstance(v, dict):
        return {k: masked(x, secret or is_secret(k)) for k, x in v.items()}
    if isinstance(v, list):
        return [masked(x, secret) for x in v]
    return MASK if secret else v


def grouped(entries: list[dict], text_auth: bool = False) -> list[dict]:
    """The entries as both servers list them (newest first, grouped by id); `text_auth`: an AUTH that is not JSON
    is listed as its text (W5-ERR-6)."""
    out: dict[str, dict] = {}
    keys = ("timestamp", "type", "message", "method", "path", "auth", "body", "traceback")
    for e in reversed(entries):
        values = {"timestamp": iso(e["ts"]), "type": e["type"], "message": e["message"], "method": e["method"],
                  "path": e["path"], "auth": e["auth"] if isinstance(e["auth"], dict) or text_auth else None,
                  "body": e["body"], "traceback": e["trace"] + "\n"}
        row = out.setdefault(e["id"], {"id": e["id"], **{k: [] for k in keys}})
        for k in keys:
            if values[k] and values[k] not in row[k]:
                row[k].append(values[k])
    return list(out.values())
