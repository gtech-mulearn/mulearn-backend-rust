#!/usr/bin/env python3
"""Tests for tools/bench_wave5b_media.py: python3 -m unittest tools/test_bench_wave5b_media.py"""

from __future__ import annotations

import hashlib
import os
import random
import struct
import sys
import tempfile
import unittest
import zlib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import bench_wave5b_media as media  # noqa: E402

# What the wave 5b benchmarks served: a change here changes what the benchmark measures. For a picture, its pixel
# rows: the compressed bytes differ between zlib builds.
SHA = {
    "bench5b/cover.png": (65395, "1d474bec4acf62aa6addcba6e651785bdcabb9f088592f6634537028ae8c13b3"),
    "bench5b/handbook.pdf": (1048508, "5ccb8be485e4bc144b76e7576d52e357ac5296f161eadebe0424e3dec337f033"),
    "user/cover/x.png": (30100, "ec25f0f5a3d480ba0c9d83e17361ec0f5fa95b2c74a3823abf22eeb41f048fcc"),
}


def chunks(data: bytes):
    """The PNG chunks after the signature, as (kind, payload, crc ok)."""
    at = 8
    while at < len(data):
        (n,) = struct.unpack(">I", data[at:at + 4])
        kind, payload = data[at + 4:at + 8], data[at + 8:at + 8 + n]
        (crc,) = struct.unpack(">I", data[at + 8 + n:at + 12 + n])
        yield kind, payload, crc == zlib.crc32(kind + payload)
        at += 12 + n


def content(data: bytes) -> bytes:
    """What `SHA` is taken of: a picture's pixel rows, any other file whole."""
    if not data.startswith(b"\x89PNG"):
        return data
    return zlib.decompress(next(payload for kind, payload, _ in chunks(data) if kind == b"IDAT"))


class Png(unittest.TestCase):
    def test_is_a_valid_rgb_png_of_the_asked_size(self):
        data = media.png(random.Random(1), 7, 3)
        self.assertEqual(data[:8], b"\x89PNG\r\n\x1a\n")
        got = list(chunks(data))
        self.assertEqual([k for k, _, _ in got], [b"IHDR", b"IDAT", b"IEND"])
        self.assertTrue(all(ok for _, _, ok in got))
        self.assertEqual(struct.unpack(">IIBBBBB", got[0][1]), (7, 3, 8, 2, 0, 0, 0))
        raw = zlib.decompress(got[1][1])
        self.assertEqual(len(raw), 3 * (1 + 7 * 3))
        self.assertEqual(raw[0::22], b"\x00\x00\x00")  # each row starts with filter type 0


class Pdf(unittest.TestCase):
    def test_wraps_a_random_stream_of_the_stated_length(self):
        data = media.pdf(random.Random(1))
        self.assertTrue(data.startswith(b"%PDF-1.4\n") and data.endswith(b"%%EOF\n"))
        self.assertIn(b"/Length %d >>" % (1024 * 1024 - 200), data)
        self.assertEqual(len(data), 1048508)


class Files(unittest.TestCase):
    def test_bytes_match_what_the_benchmarks_served(self):
        out = media.files("/M", "/M/user/cover/x.png")
        self.assertEqual(sorted(out), sorted(f"/M/{k}" for k in SHA))
        for name, (size, sha) in SHA.items():
            data = content(out[f"/M/{name}"])
            self.assertEqual((len(data), hashlib.sha256(data).hexdigest()), (size, sha), name)

    def test_without_a_cover_only_the_two_bench_files(self):
        out = media.files("/M", None)
        self.assertEqual(sorted(out), ["/M/bench5b/cover.png", "/M/bench5b/handbook.pdf"])
        self.assertEqual(hashlib.sha256(out["/M/bench5b/handbook.pdf"]).hexdigest(), SHA["bench5b/handbook.pdf"][1])


class Main(unittest.TestCase):
    def test_writes_each_file_dated_for_the_304_request(self):
        with tempfile.TemporaryDirectory() as root:
            os.makedirs(f"{root}/user/cover")
            cover = f"{root}/user/cover/x.png"
            self.assertEqual(media.main(["x", root, cover]), 0)
            for name, (size, sha) in SHA.items():
                path = f"{root}/{name}"
                with open(path, "rb") as fh:
                    data = content(fh.read())
                self.assertEqual((len(data), hashlib.sha256(data).hexdigest()), (size, sha), name)
                self.assertLess(os.path.getsize(path), size * 1.1, name)
                self.assertEqual(os.path.getmtime(path), media.DATED, name)

    def test_wrong_argument_count_is_refused(self):
        self.assertEqual(media.main(["x"]), 2)
        self.assertEqual(media.main(["x", "a", "b", "c"]), 2)


if __name__ == "__main__":
    unittest.main()
