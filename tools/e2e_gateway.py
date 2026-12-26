#!/usr/bin/env python3
"""The end-to-end run's stand-in for nginx: one origin for the dashboard, two servers behind it.

    tools/e2e_gateway.py --listen 127.0.0.1:8080 --api http://127.0.0.1:8200 --auth http://127.0.0.1:8001

The dashboard reaches the authserver's own routes (one-time codes, refresh, logout, token checks, Google
and Apple web sign-in) through the backend's base URL, as production's nginx routes them; everything else
goes to mulearn-api. The gateway adds no CORS headers (both servers send their own), passes the client's
address in X-Forwarded-For (mulearn-api trusts one proxy, MULEARN_RS_TRUSTED_PROXIES=1) and listens on
127.0.0.1 only. It is a test tool: one thread per connection, whole bodies in memory.
"""

from __future__ import annotations

import argparse
import http.client
import re
import urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

# The authserver's routes under /api/v1/auth/ that mulearn-api does not serve itself (mulearn-api proxies
# user-authentication, google-mobile, apple-mobile and refresh-token to the authserver on its own).
AUTH_ROUTES = re.compile(r"^/api/v1/auth/(request-otp|get-access-token|logout|token-verification|"
                         r"signin-with-google|google/|signin-with-apple|apple/)")
HOP_BY_HOP = {"connection", "keep-alive", "proxy-authenticate", "proxy-authorization", "te", "trailer",
              "transfer-encoding", "upgrade", "content-length"}


def upstream_for(path: str, api: str, auth: str) -> str:
    """The server a path goes to.

    >>> upstream_for("/api/v1/auth/request-otp/", "A", "B"), upstream_for("/api/v1/auth/user-authentication/", "A", "B")
    ('B', 'A')
    >>> upstream_for("/api/v1/auth/google/login/callback/?code=x", "A", "B"), upstream_for("/muback-media/x.png", "A", "B")
    ('B', 'A')
    """
    return auth if AUTH_ROUTES.match(path) else api


def forwarded_headers(headers: list[tuple[str, str]], client: str) -> dict[str, str]:
    """The request headers sent upstream: hop-by-hop ones dropped, the client appended to X-Forwarded-For.

    >>> forwarded_headers([("Host", "g"), ("Connection", "keep-alive"), ("X-Forwarded-For", "10.0.0.1")], "127.0.0.1")
    {'Host': 'g', 'X-Forwarded-For': '10.0.0.1, 127.0.0.1'}
    """
    out = {k: v for k, v in headers if k.lower() not in HOP_BY_HOP and k.lower() != "x-forwarded-for"}
    seen = [v for k, v in headers if k.lower() == "x-forwarded-for"]
    out["X-Forwarded-For"] = ", ".join([*seen, client])
    return out


class Gateway(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    api = auth = ""

    def proxy(self) -> None:
        target = urllib.parse.urlsplit(upstream_for(self.path, self.api, self.auth))
        length = int(self.headers.get("Content-Length") or 0)
        body = self.rfile.read(length) if length else None
        conn = http.client.HTTPConnection(target.hostname, target.port, timeout=120)
        try:
            conn.request(self.command, self.path, body=body,
                         headers=forwarded_headers(list(self.headers.items()), self.client_address[0]))
            resp = conn.getresponse()
            data = resp.read()
        except OSError as err:
            self.send_error(502, f"upstream {target.netloc}: {err}")
            return
        finally:
            conn.close()
        self.send_response_only(resp.status, resp.reason)
        for k, v in resp.getheaders():
            if k.lower() not in HOP_BY_HOP:
                self.send_header(k, v)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(data)

    do_GET = do_POST = do_PUT = do_PATCH = do_DELETE = do_OPTIONS = do_HEAD = proxy

    def log_message(self, fmt: str, *args) -> None:  # one line per request, no headers or bodies
        print(f"{self.command} {self.path.split('?')[0]} -> {args[1] if len(args) > 1 else '?'}", flush=True)


def serve(listen: str, api: str, auth: str) -> ThreadingHTTPServer:
    host, port = listen.rsplit(":", 1)
    if host not in ("127.0.0.1", "localhost"):
        raise SystemExit("the gateway listens on 127.0.0.1 only")
    handler = type("BoundGateway", (Gateway,), {"api": api, "auth": auth})
    return ThreadingHTTPServer((host, int(port)), handler)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--listen", default="127.0.0.1:8080")
    ap.add_argument("--api", default="http://127.0.0.1:8200")
    ap.add_argument("--auth", default="http://127.0.0.1:8001")
    a = ap.parse_args()
    server = serve(a.listen, a.api, a.auth)
    print(f"gateway on {a.listen}: auth routes -> {a.auth}, the rest -> {a.api}", flush=True)
    server.serve_forever()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
