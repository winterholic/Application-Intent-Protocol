"""RT-06 convert module (Python): refusal codes and bounds with a recording ctx, independent PNG fixtures.

The Node suite (convert.test.mjs) proves byte parity between the two modules; this one asserts the Python refusals.
"""

import asyncio
import base64
import importlib.util
import os
import struct
import unittest
import zlib

_here = os.path.dirname(os.path.abspath(__file__))
_spec = importlib.util.spec_from_file_location("aip_convert", os.path.join(_here, "../convert/aip_convert.py"))
aip_convert = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(aip_convert)

SIG = b"\x89PNG\r\n\x1a\n"


class Rejected(Exception):
    def __init__(self, code, message):
        super().__init__(message)
        self.app_code = code


class Files:
    def __init__(self, files):
        self.files, self.puts = files, []

    async def get(self, bucket, file_id):
        assert bucket == "uploads"
        return {"base64": base64.b64encode(self.files[file_id]).decode()}

    async def put(self, bucket, file, key):
        self.puts.append((bucket, key, file))
        return {"id": "out-%d" % len(self.puts)}


class Ctx:
    def __init__(self, files):
        self.files = Files(files)

    def reject(self, code, message):
        return Rejected(code, message)


def chunk(kind, data, bad_crc=False):
    body = kind + data
    return struct.pack(">I", len(data)) + body + struct.pack(">I", (zlib.crc32(body) ^ (1 if bad_crc else 0)) & 0xFFFFFFFF)


def png(w, h, pixel, color=2, channels=3, filters=(0, 1, 2, 3, 4), ihdr_override=None):
    stride = w * channels
    rows = [bytes(pixel(i // channels, y)[i % channels] for i in range(stride)) for y in range(h)]
    scan = bytearray()
    for y in range(h):
        f = filters[y % len(filters)]
        scan.append(f)
        for i in range(stride):
            left = rows[y][i - channels] if i >= channels else 0
            up = rows[y - 1][i] if y else 0
            ul = rows[y - 1][i - channels] if y and i >= channels else 0
            p = left + up - ul
            pa, pb, pc = abs(p - left), abs(p - up), abs(p - ul)
            paeth = left if pa <= pb and pa <= pc else up if pb <= pc else ul
            scan.append((rows[y][i] - [0, left, up, (left + up) >> 1, paeth][f]) & 255)
    header = ihdr_override or struct.pack(">IIBBBBB", w, h, 8, color, 0, 0, 0)
    return SIG + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(bytes(scan))) + chunk(b"IEND", b"")


def run(coro):
    return asyncio.run(coro)


class ConvertModuleTest(unittest.TestCase):
    def setUp(self):
        self.convert = aip_convert.create_converter("uploads", "thumbs")

    def refused(self, call, code):
        with self.assertRaises(Rejected) as caught:
            run(call)
        self.assertEqual(caught.exception.app_code, code)

    def test_thumbnail_decodes_every_filter_and_averages_quadrants(self):
        def quadrants(x, y):
            return (255 if x < 8 and y < 4 else 0, 255 if x >= 8 and y < 4 else 0, 255 if x < 8 and y >= 4 else 0)

        ctx = Ctx({"a": png(16, 8, quadrants)})
        out = run(self.convert.thumbnail(ctx, "a", max_side=4))
        self.assertEqual((out["width"], out["height"], out["sourceWidth"], out["sourceHeight"]), (4, 2, 16, 8))
        bucket, key, file = ctx.files.puts[0]
        self.assertEqual((bucket, key, file["mediaType"]), ("thumbs", "thumb-v1", "image/png"))
        raw = base64.b64decode(file["base64"])
        idat = raw[raw.index(b"IDAT") + 4:raw.index(b"IEND") - 8]
        scan = zlib.decompress(idat)
        self.assertEqual(scan[0], 0)
        self.assertEqual(tuple(scan[1:4]), (255, 0, 0))
        self.assertEqual(tuple(scan[10:13]), (0, 255, 0))

    def test_hostile_images_are_refused_before_a_large_allocation(self):
        good = png(4, 4, lambda x, y: (1, 2, 3))
        huge = SIG + chunk(b"IHDR", struct.pack(">IIBBBBB", 40000, 40000, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(b"\0" * 10)) + chunk(b"IEND", b"")
        bomb = SIG + chunk(b"IHDR", struct.pack(">IIBBBBB", 1000, 1000, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(bytes(60 * 1024 * 1024))) + chunk(b"IEND", b"")
        bad_crc = SIG + chunk(b"IHDR", struct.pack(">IIBBBBB", 4, 4, 8, 2, 0, 0, 0), True) + chunk(b"IEND", b"")
        interlaced = png(4, 4, lambda x, y: (1, 2, 3), ihdr_override=struct.pack(">IIBBBBB", 4, 4, 8, 2, 0, 0, 1))
        sixteen = SIG + chunk(b"IHDR", struct.pack(">IIBBBBB", 2, 2, 16, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(bytes(26))) + chunk(b"IEND", b"")
        cases = [
            (b"GIF89a" + b"." * 40, "NOT_A_PNG"), (huge, "IMAGE_TOO_LARGE"), (bomb, "CORRUPT_PNG"), (bad_crc, "CORRUPT_PNG"),
            (good[:-20], "CORRUPT_PNG"), (interlaced, "UNSUPPORTED_PNG"), (sixteen, "UNSUPPORTED_PNG"), (bytes(1024 * 1024 + 1), "INPUT_TOO_LARGE"),
        ]
        for data, code in cases:
            ctx = Ctx({"a": data})
            self.refused(self.convert.thumbnail(ctx, "a"), code)
            self.assertEqual(ctx.files.puts, [], code)
        for bad in (0, 5000, True, "8"):
            self.refused(self.convert.thumbnail(Ctx({"a": good}), "a", max_side=bad), "BAD_OPTION")

    def test_text_and_csv(self):
        ctx = Ctx({"t": "\ufeffone\r\ntwo\rthree\n".encode(), "bad": b"a\xffb", "ctl": b"a\x00b",
                   "csv": b'n,q\r\n"a,b",2\r\n"x ""y""",5\r\n', "ragged": b"a,b\n1\n", "open": b'a\n"x\n', "junk": b'a,b\n"x"y,1\n'})
        out = run(self.convert.normalize_text(ctx, "t"))
        self.assertEqual(base64.b64decode(ctx.files.puts[0][2]["base64"]), b"one\ntwo\nthree\n")
        self.assertEqual(out["lines"], 3)
        self.refused(self.convert.normalize_text(ctx, "bad"), "NOT_UTF8_TEXT")
        self.refused(self.convert.normalize_text(ctx, "ctl"), "NOT_UTF8_TEXT")
        self.assertEqual(run(self.convert.summarize_csv(ctx, "csv", sum_column=1)), {"rows": 2, "columns": 2, "total": 7})
        for name in ("ragged", "open", "junk"):
            self.refused(self.convert.summarize_csv(ctx, name), "MALFORMED_CSV")
        self.refused(self.convert.summarize_csv(ctx, "csv", sum_column=9), "BAD_OPTION")

    def test_limits_are_validated(self):
        with self.assertRaises(ValueError):
            aip_convert.create_converter(max_pixels=0)
        with self.assertRaises(ValueError):
            aip_convert.create_converter(max_pixel=10)


if __name__ == "__main__":
    unittest.main()
