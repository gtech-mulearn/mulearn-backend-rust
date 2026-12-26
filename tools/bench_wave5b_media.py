#!/usr/bin/env python3
"""Writes the three media files bench/scenarios/wave5b_get.json reads, under a media root.

    tools/bench_wave5b_media.py MEDIA_ROOT [COVER]

- MEDIA_ROOT/bench5b/cover.png, a 150x145 picture (about 64 KiB, so read whole);
- MEDIA_ROOT/bench5b/handbook.pdf, 1 MiB (streamed);
- COVER, when given: the scenario profile user's Django cover, user/cover/<id>.png (100x100). The caller passes it
  only when that file does not exist yet, so an existing cover is left alone.

The bytes come from a fixed seed and every file is dated 2026-12-20 10:00 UTC, the If-Modified-Since date the
scenario's 304 request sends, so each run serves the same files as the wave 5b benchmarks. The caller removes what it
asked for (MEDIA_ROOT/bench5b and COVER) when the run ends. scripts/pgo_build.sh uses this for its wave 5 training run.
"""

from __future__ import annotations

import os
import random
import struct
import sys
import zlib
from datetime import datetime, timezone

DATED = datetime(2026, 12, 20, 10, 0, tzinfo=timezone.utc).timestamp()


def png(rng: random.Random, width: int, height: int) -> bytes:
    """An RGB PNG of random pixels, compressed at level 1 (so about width * height * 3 bytes)."""
    raw = b"".join(b"\x00" + rng.randbytes(width * 3) for _ in range(height))

    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(raw, 1))
            + chunk(b"IEND", b""))


def pdf(rng: random.Random) -> bytes:
    """A one-object PDF of about 1 MiB (1,048,508 bytes) around a random stream."""
    body = rng.randbytes(1024 * 1024 - 200)
    return (b"%PDF-1.4\n1 0 obj << /Type /Catalog >> endobj\n2 0 obj << /Length " + str(len(body)).encode()
            + b" >>\nstream\n" + body + b"\nendstream\nendobj\ntrailer << /Root 1 0 R >>\n%%EOF\n")


def files(media: str, cover: str | None) -> dict[str, bytes]:
    """The files to write, path -> bytes. The draw order (PDF, picture, cover) fixes the bytes: keep it."""
    rng = random.Random(5)
    handbook = pdf(rng)
    out = {f"{media}/bench5b/cover.png": png(rng, 150, 145), f"{media}/bench5b/handbook.pdf": handbook}
    if cover:
        out[cover] = png(rng, 100, 100)
    return out


def main(argv: list[str]) -> int:
    if len(argv) not in (2, 3):
        print(__doc__.strip().splitlines()[2].strip(), file=sys.stderr)
        return 2
    media, cover = argv[1], argv[2] if len(argv) == 3 else None
    os.makedirs(f"{media}/bench5b", exist_ok=True)  # COVER's folder must exist: the caller removes only the file
    for path, data in files(media, cover).items():
        with open(path, "wb") as fh:
            fh.write(data)
        os.utime(path, (DATED, DATED))
        print(f"wrote {os.path.relpath(path, media)} ({len(data)} bytes)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
