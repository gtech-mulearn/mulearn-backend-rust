#!/usr/bin/env python3
"""Route census of a mulearnbackend checkout: every path and HTTP method its
URL resolver serves, with the view, its source line and its DRF classes.

    python tools/census.py BACKEND_DIR ENV_FILE OUT_JSON

Runs with every database connection refused and every socket connect
refused, so nothing outside the process is touched. ENV_FILE is read into
the process environment (values are never printed); the variables that
`tools/run_django.sh` overrides are overridden the same way. Run it with the
Django venv: ~/.cache/mulearn-rs/django-dev-venv/bin/python.
"""

import inspect
import json
import os
import socket
import sys
from pathlib import Path

METHODS = ("get", "post", "put", "patch", "delete")
OVERRIDES = {
    "DATABASE_NAME": "census_no_db",
    "REDIS_HOST": "127.0.0.1",
    "DEBUG": "False",
    "ALLOWED_HOSTS": "*",
    "SYSTEM_ADMIN_ID": "00000000-0000-4000-8000-000000000001",
    "FROM_MAIL": "census@example.test",
    "MEDIA_GRANT_KEY_ID": "census",
    "MEDIA_GRANT_PRIVATE_KEY": "census",
    "MEDIA_PUBLIC_BASE_URL": "http://media.invalid",
    "MEDIA_SERVICE_SECRET": "census",
    "MEDIA_WORKER_URL": "http://media-worker.invalid",
    "R2_PUBLIC_BASE_URL": "http://r2.invalid",
}


def load_env(path):
    for line in Path(path).read_text().splitlines():
        line = line.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        key, value = line.split("=", 1)
        os.environ.setdefault(key.strip(), value.strip().strip("'\""))
    os.environ.update(OVERRIDES)
    logs = Path(os.environ.get("CENSUS_LOG_DIR", "/tmp/mulearn-census-logs"))
    logs.mkdir(parents=True, exist_ok=True)
    os.environ["LOGGER_DIR_PATH"] = str(logs)


attempts = {"db": 0, "socket": 0}


def refuse_io():
    def no_connect(*_a, **_k):
        attempts["socket"] += 1
        raise ConnectionRefusedError("census: no network")

    socket.socket.connect = no_connect
    socket.create_connection = no_connect

    # Django's MySQL backend calls MySQLdb.connect at connect time.
    import MySQLdb

    def no_db(*_a, **_k):
        attempts["db"] += 1
        raise MySQLdb.OperationalError(2003, "census: no database")

    MySQLdb.connect = MySQLdb.Connect = MySQLdb.Connection = no_db


def source(obj):
    try:
        obj = inspect.unwrap(obj)
        return f"{inspect.getsourcefile(obj)}:{inspect.getsourcelines(obj)[1]}"
    except (TypeError, OSError):
        return None


def names(classes):
    return [c.__name__ for c in classes or []]


def describe(callback):
    """Methods, view class and DRF settings of one URL callback."""
    cls = getattr(callback, "view_class", None) or getattr(callback, "cls", None)
    actions = getattr(callback, "actions", None)
    if cls is None:
        return {"view": f"{callback.__module__}.{callback.__qualname__}", "file": source(callback),
                "methods": ["*"], "kind": "function"}
    if actions:  # a ViewSet route: the mapping decides the methods
        methods = sorted({m for m in actions if m in METHODS})
        handlers = {m: getattr(cls, actions[m], None) for m in methods}
    else:
        allowed = [m for m in METHODS if m in getattr(cls, "http_method_names", METHODS)]
        handlers = {m: getattr(cls, m, None) for m in allowed if callable(getattr(cls, m, None))}
        methods = sorted(handlers)
    per_method = {}
    for m, fn in handlers.items():
        per_method[m] = {
            "file": source(fn),
            "permission_classes": names(getattr(fn, "permission_classes", None)) or None,
        }
    return {
        "view": f"{cls.__module__}.{cls.__qualname__}",
        "file": source(cls),
        "methods": methods,
        "kind": "viewset" if actions else "class",
        "authentication_classes": names(getattr(cls, "authentication_classes", None)),
        "permission_classes": names(getattr(cls, "permission_classes", None)),
        "throttle_classes": names(getattr(cls, "throttle_classes", None)),
        "per_method": per_method,
    }


def walk(patterns, prefix=""):
    from django.urls import URLPattern, URLResolver

    for p in patterns:
        route = prefix + str(p.pattern)
        if isinstance(p, URLResolver):
            yield from walk(p.url_patterns, route)
        elif isinstance(p, URLPattern):
            entry = {"path": route, "name": p.name}
            entry.update(describe(p.callback))
            yield entry


def main():
    backend, env_file, out = sys.argv[1:4]
    backend = str(Path(backend).resolve())
    out = str(Path(out).resolve())
    load_env(env_file)
    os.chdir(backend)
    sys.path.insert(0, backend)
    os.environ.setdefault("DJANGO_SETTINGS_MODULE", "mulearnbackend.settings")
    import django

    refuse_io()
    try:
        django.setup()
    except Exception as e:  # noqa: BLE001 - report and go on, as wave 1 did
        import traceback

        frames = traceback.extract_tb(e.__traceback__)[-4:]
        where = ", ".join(f"{Path(f.filename).name}:{f.lineno}" for f in frames)
        print(f"setup raised {type(e).__name__} at {where}", file=sys.stderr)
        raise SystemExit(2)
    setup_attempts = dict(attempts)
    from django.urls import get_resolver

    routes = list(walk(get_resolver().url_patterns))
    for r in routes:
        for key in ("file",):
            if r.get(key):
                r[key] = r[key].replace(backend + "/", "")
        for pm in r.get("per_method", {}).values():
            if pm.get("file"):
                pm["file"] = pm["file"].replace(backend + "/", "")
    result = {"setup_attempts": setup_attempts, "total_attempts": dict(attempts),
              "paths": len(routes), "operations": sum(len(r["methods"]) for r in routes),
              "routes": routes}
    Path(out).write_text(json.dumps(result, indent=1))
    print(f"{len(routes)} paths, {result['operations']} operations; io attempts {attempts}")


if __name__ == "__main__":
    main()
