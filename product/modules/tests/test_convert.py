"""RT-06 convert module (Python): refusal codes and bounds with a recording ctx, independent PNG fixtures.

The Node suite (convert.test.mjs) proves byte parity between the two modules; this one asserts the Python refusals.
"""

import asyncio
import base64
import hashlib
import importlib.util
import json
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


def unfilter(raw):
    """Independent decoder of the module's output (RGB or RGBA, filters None/Sub/Up)."""
    off, idat, header = 8, b"", None
    while off < len(raw):
        n = struct.unpack(">I", raw[off:off + 4])[0]
        kind, body = raw[off + 4:off + 8], raw[off + 8:off + 8 + n]
        if kind == b"IHDR":
            header = struct.unpack(">IIBB", body[:10])
        if kind == b"IDAT":
            idat += body
        off += 12 + n
    w, h, _, color = header
    ch = 4 if color == 6 else 3
    scan, stride, rows = zlib.decompress(idat), w * ch, []
    assert len(scan) == (stride + 1) * h
    for y in range(h):
        f, line = scan[y * (stride + 1)], bytearray(scan[y * (stride + 1) + 1:(y + 1) * (stride + 1)])
        assert f <= 2, f
        for i in range(stride):
            left = line[i - ch] if i >= ch else 0
            up = rows[y - 1][i] if y else 0
            line[i] = (line[i] + [0, left, up][f]) & 255
        rows.append(bytes(line))
    return rows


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
        self.assertLessEqual(scan[0], 2)
        rows = unfilter(raw)
        self.assertEqual(tuple(rows[0][0:3]), (255, 0, 0))
        self.assertEqual(tuple(rows[0][9:12]), (0, 255, 0))

    def test_hostile_images_are_refused_before_a_large_allocation(self):
        good = png(4, 4, lambda x, y: (1, 2, 3))
        huge = SIG + chunk(b"IHDR", struct.pack(">IIBBBBB", 40000, 40000, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(b"\0" * 10)) + chunk(b"IEND", b"")
        bomb = SIG + chunk(b"IHDR", struct.pack(">IIBBBBB", 1000, 1000, 8, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(bytes(60 * 1024 * 1024))) + chunk(b"IEND", b"")
        bad_crc = SIG + chunk(b"IHDR", struct.pack(">IIBBBBB", 4, 4, 8, 2, 0, 0, 0), True) + chunk(b"IEND", b"")
        interlaced = png(4, 4, lambda x, y: (1, 2, 3), ihdr_override=struct.pack(">IIBBBBB", 4, 4, 8, 2, 0, 0, 1))
        sixteen = SIG + chunk(b"IHDR", struct.pack(">IIBBBBB", 2, 2, 16, 2, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(bytes(26))) + chunk(b"IEND", b"")
        cases = [
            (b"not an image at all " * 3, "NOT_AN_IMAGE"), (b"GIF89a" + bytes([10, 0, 10, 0, 0, 0, 0, 0x3B]), "CORRUPT_GIF"), (huge, "IMAGE_TOO_LARGE"), (bomb, "CORRUPT_PNG"), (bad_crc, "CORRUPT_PNG"),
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


FIXTURES = os.path.join(_here, "fixtures", "convert")
EXPECTED = json.load(open(os.path.join(FIXTURES, "expected.json"), encoding="utf-8"))


def fixture(name):
    with open(os.path.join(FIXTURES, name), "rb") as handle:
        return handle.read()


class FormatsTest(unittest.TestCase):
    """JPEG, GIF, lossless WebP and PDF against references the module did not produce (libjpeg, libwebp, the fixture writer)."""

    def setUp(self):
        self.convert = aip_convert.create_converter("uploads", "thumbs")

    def refused(self, call, code):
        with self.assertRaises(Rejected) as caught:
            run(call)
        self.assertEqual(caught.exception.app_code, code)

    def test_every_image_fixture_decodes_to_the_reference_pixels(self):
        count = 0
        for name, want in EXPECTED.items():
            if name.endswith(".pdf") or name == "webp-lossy.webp":
                continue
            width, height, rgba, alpha, kind = aip_convert.decode_image(fixture(name), Ctx({}))
            self.assertEqual((width, height, alpha, kind), (want["width"], want["height"], want["alpha"], want["format"]), name)
            self.assertEqual(hashlib.sha256(rgba).hexdigest(), want["rgbaSha256"], name)
            count += 1
        self.assertGreaterEqual(count, 24)

    def test_thumbnail_reports_the_source_format_and_drops_metadata(self):
        ctx = Ctx({"a": fixture("jpeg-37-exif.jpg")})
        out = run(self.convert.thumbnail(ctx, "a", max_side=16))
        self.assertEqual(out["sourceFormat"], "jpeg")
        self.assertNotIn(b"secret-location", base64.b64decode(ctx.files.puts[0][2]["base64"]))

    def test_lossy_webp_and_hostile_images_are_refused(self):
        self.refused(self.convert.thumbnail(Ctx({"a": fixture("webp-lossy.webp")}), "a"), "UNSUPPORTED_WEBP")
        jpeg = fixture("jpeg-37-420.jpg")
        self.refused(self.convert.thumbnail(Ctx({"a": jpeg[:-40]}), "a"), "CORRUPT_JPEG")
        gif = fixture("gif-basic.gif")
        self.refused(self.convert.thumbnail(Ctx({"a": gif[:-30]}), "a"), "CORRUPT_GIF")
        webp = fixture("webp-64-lossless.webp")
        self.refused(self.convert.thumbnail(Ctx({"a": webp[:-100]}), "a"), "CORRUPT_WEBP")
        self.refused(self.convert.thumbnail(Ctx({"a": fixture("jpeg-noise-640.jpg")}), "a", max_side=1024), "OUTPUT_TOO_LARGE")

    def test_pdf_page_count_and_text(self):
        for name, want in EXPECTED.items():
            if not name.endswith(".pdf"):
                continue
            ctx = Ctx({"a": fixture(name)})
            self.assertEqual(run(self.convert.pdf_info(ctx, "a")), {"pages": want["pages"]}, name)
            out = run(self.convert.extract_pdf_text(ctx, "a"))
            self.assertEqual(base64.b64decode(ctx.files.puts[0][2]["base64"]).decode("utf-8"), want["text"], name)
            self.assertEqual((out["pages"], out["truncated"]), (want["pages"], False), name)
            self.assertEqual(ctx.files.puts[0][:2], ("thumbs", "pdf-text-v1"), name)

    def test_hostile_pdfs(self):
        self.refused(self.convert.extract_pdf_text(Ctx({"a": fixture("pdf-bomb.pdf")}), "a"), "PDF_TOO_LARGE")
        self.refused(self.convert.pdf_info(Ctx({"a": fixture("pdf-encrypted.pdf")}), "a"), "UNSUPPORTED_PDF")
        self.refused(self.convert.pdf_info(Ctx({"a": fixture("pdf-truncated.pdf")}), "a"), "CORRUPT_PDF")
        self.refused(self.convert.pdf_info(Ctx({"a": b"plain text, not a pdf at all......"}), "a"), "NOT_A_PDF")
        self.refused(self.convert.extract_pdf_text(Ctx({"a": fixture("pdf-text.pdf")}), "a", max_pages=0), "BAD_OPTION")
        self.assertEqual(run(self.convert.pdf_info(Ctx({"a": fixture("pdf-loop.pdf")}), "a")), {"pages": 1})
        ctx = Ctx({"a": fixture("pdf-text.pdf")})
        out = run(self.convert.extract_pdf_text(ctx, "a", max_pages=1))
        self.assertEqual((out["extractedPages"], out["pages"], out["truncated"]), (1, 2, True))


if __name__ == "__main__":
    unittest.main()
