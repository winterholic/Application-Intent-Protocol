"""AIP convert module (RT-06): PNG thumbnails, text normalisation and CSV summaries as bounded managed-job helpers.

Same contract and the same output bytes as aip-convert.mjs. Copy this file into the worker directory and load it from a
sibling path (the worker runs with -P, so `import aip_convert` does not resolve):

    spec = importlib.util.spec_from_file_location("aip_convert", os.path.join(_here, "lib", "aip_convert.py"))
    aip_convert = importlib.util.module_from_spec(spec); spec.loader.exec_module(aip_convert)
    convert = aip_convert.create_converter(source="uploads", output="thumbnails")

    async def thumbnail(input, ctx):
        return await convert.thumbnail(ctx, input["fileId"], max_side=128)

The job declares `access files.uploads, files.thumbnails`; the module reads and writes only through `ctx.files`, so owner
scoping, quota, bucket file policy and the effect journal apply unchanged. No filesystem, no network, standard library
only. Input size, pixel count and the exact inflated size derived from the header are checked before any large
allocation, so a tiny file that claims huge dimensions or inflates to gigabytes is refused after its header was read. All
refusals are `ctx.reject` (a business failure with an appCode). Supported: non-interlaced 8-bit PNG (gray, RGB, palette,
gray+alpha, RGBA; all five filters); interlaced and 16-bit images are UNSUPPORTED_PNG. The output is a fresh RGB or RGBA
PNG without ancillary chunks.
"""

import base64
import re
import struct
import zlib

MODULE_ABI = "aip-convert/1"
_SIGNATURE = b"\x89PNG\r\n\x1a\n"
_CHANNELS = {0: 1, 2: 3, 3: 1, 4: 2, 6: 4}
DEFAULT_LIMITS = {
    "max_input_bytes": 1024 * 1024,
    "max_pixels": 1_000_000,
    "max_side": 1024,
    "max_chunks": 1000,
    "max_csv_rows": 100_000,
    "max_csv_field_chars": 65_536,
    "max_text_bytes": 1024 * 1024,
}
_CONTROL = re.compile("[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]")
_INTEGER = re.compile(r"^-?[0-9]{1,15}$")


def _zlib_stored(data):
    """A zlib stream of stored (uncompressed) deflate blocks. zlib builds (CPython's system zlib, Node's bundled fork) pick different
    matches for the same input, so compressing would break the byte parity with the Node module; stored blocks are the same everywhere."""
    out = bytearray(b"\x78\x01")
    view = memoryview(data)
    offset = 0
    while True:
        block = view[offset:offset + 65535]
        offset += len(block)
        final = offset >= len(view)
        out += struct.pack("<BHH", 1 if final else 0, len(block), len(block) ^ 0xFFFF) + bytes(block)
        if final:
            break
    return bytes(out) + struct.pack(">I", zlib.adler32(data) & 0xFFFFFFFF)


def _chunk(kind, data):
    body = kind + data
    return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body) & 0xFFFFFFFF)


def _paeth(a, b, c):
    p = a + b - c
    pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
    return a if pa <= pb and pa <= pc else b if pb <= pc else c


def decode_png(raw, ctx, limits=DEFAULT_LIMITS):
    """Returns (width, height, rgba bytes, has_alpha)."""
    if len(raw) > limits["max_input_bytes"]:
        raise ctx.reject("INPUT_TOO_LARGE", "input is larger than the converter accepts")
    if len(raw) < 33 or raw[:8] != _SIGNATURE:
        raise ctx.reject("NOT_A_PNG", "not a PNG")
    offset, header, palette, ended, count, parts = 8, None, None, False, 0, []
    while offset + 12 <= len(raw) and not ended:
        count += 1
        if count > limits["max_chunks"]:
            raise ctx.reject("CORRUPT_PNG", "too many chunks")
        (length,) = struct.unpack(">I", raw[offset:offset + 4])
        if length > len(raw) - offset - 12:
            raise ctx.reject("CORRUPT_PNG", "chunk exceeds the file")
        kind = raw[offset + 4:offset + 8]
        body = raw[offset + 8:offset + 8 + length]
        (crc,) = struct.unpack(">I", raw[offset + 8 + length:offset + 12 + length])
        if crc != (zlib.crc32(raw[offset + 4:offset + 8 + length]) & 0xFFFFFFFF):
            raise ctx.reject("CORRUPT_PNG", "chunk checksum")
        if kind == b"IHDR":
            if header is not None or length != 13 or count != 1:
                raise ctx.reject("CORRUPT_PNG", "header")
            width, height, depth, color, compression, filt, interlace = struct.unpack(">IIBBBBB", body)
            header = (width, height, depth, color, compression, filt, interlace)
        elif header is None:
            raise ctx.reject("CORRUPT_PNG", "IHDR must come first")
        elif kind == b"PLTE":
            if length == 0 or length % 3 or length > 768:
                raise ctx.reject("CORRUPT_PNG", "palette")
            palette = body
        elif kind == b"IDAT":
            parts.append(body)
        elif kind == b"IEND":
            ended = True
        elif not (kind[0] & 0x20):
            raise ctx.reject("UNSUPPORTED_PNG", "unknown critical chunk")
        offset += 12 + length
    if header is None or not ended or not parts:
        raise ctx.reject("CORRUPT_PNG", "incomplete PNG")
    width, height, depth, color, compression, filt, interlace = header
    if color not in _CHANNELS or depth != 8 or interlace != 0 or compression != 0 or filt != 0:
        raise ctx.reject("UNSUPPORTED_PNG", "only non-interlaced 8-bit PNG is supported")
    if color == 3 and palette is None:
        raise ctx.reject("CORRUPT_PNG", "missing palette")
    if width == 0 or height == 0 or width > 0x7FFFFFFF or height > 0x7FFFFFFF or width * height > limits["max_pixels"]:
        raise ctx.reject("IMAGE_TOO_LARGE", "pixel limit")
    channels = _CHANNELS[color]
    stride = width * channels
    expected = height * (stride + 1)
    try:
        inflater = zlib.decompressobj()
        scan = inflater.decompress(b"".join(parts), expected + 1)
    except zlib.error:
        raise ctx.reject("CORRUPT_PNG", "image data does not inflate to the size its header declares")
    if len(scan) != expected or inflater.unconsumed_tail:
        raise ctx.reject("CORRUPT_PNG", "image data length")
    rows = bytearray(stride * height)
    for y in range(height):
        base = y * (stride + 1)
        filter_type = scan[base]
        if filter_type > 4:
            raise ctx.reject("CORRUPT_PNG", "scanline filter")
        line = scan[base + 1:base + 1 + stride]
        start = y * stride
        prior = start - stride
        for i in range(stride):
            left = rows[start + i - channels] if i >= channels else 0
            up = rows[prior + i] if y > 0 else 0
            up_left = rows[prior + i - channels] if y > 0 and i >= channels else 0
            if filter_type == 0:
                predictor = 0
            elif filter_type == 1:
                predictor = left
            elif filter_type == 2:
                predictor = up
            elif filter_type == 3:
                predictor = (left + up) >> 1
            else:
                predictor = _paeth(left, up, up_left)
            rows[start + i] = (line[i] + predictor) & 0xFF
    pixels = bytearray(width * height * 4)
    for p in range(width * height):
        s, d = p * channels, p * 4
        if color == 0:
            pixels[d:d + 4] = bytes((rows[s], rows[s], rows[s], 255))
        elif color == 2:
            pixels[d:d + 4] = bytes((rows[s], rows[s + 1], rows[s + 2], 255))
        elif color == 3:
            index = rows[s]
            if index * 3 + 2 >= len(palette):
                raise ctx.reject("CORRUPT_PNG", "palette index")
            pixels[d:d + 4] = bytes((palette[index * 3], palette[index * 3 + 1], palette[index * 3 + 2], 255))
        elif color == 4:
            pixels[d:d + 4] = bytes((rows[s], rows[s], rows[s], rows[s + 1]))
        else:
            pixels[d:d + 4] = rows[s:s + 4]
    return width, height, bytes(pixels), color in (4, 6)


def encode_png(width, height, pixels, alpha):
    channels = 4 if alpha else 3
    scan = bytearray()
    for y in range(height):
        scan.append(0)
        for x in range(width):
            at = (y * width + x) * 4
            scan += pixels[at:at + channels]
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6 if alpha else 2, 0, 0, 0)
    return _SIGNATURE + _chunk(b"IHDR", ihdr) + _chunk(b"IDAT", _zlib_stored(bytes(scan))) + _chunk(b"IEND", b"")


def resize(width, height, pixels, max_side):
    """Box filter to fit `max_side`; integer arithmetic with round-half-up, pixel-identical to the Node module."""
    longest = max(width, height)
    if longest <= max_side:
        target_w, target_h = width, height
    else:
        target_w, target_h = max(1, width * max_side // longest), max(1, height * max_side // longest)
    out = bytearray(target_w * target_h * 4)
    for ty in range(target_h):
        y0 = ty * height // target_h
        y1 = max(y0 + 1, (ty + 1) * height // target_h)
        for tx in range(target_w):
            x0 = tx * width // target_w
            x1 = max(x0 + 1, (tx + 1) * width // target_w)
            sums = [0, 0, 0, 0]
            n = (y1 - y0) * (x1 - x0)
            for y in range(y0, y1):
                for x in range(x0, x1):
                    at = (y * width + x) * 4
                    for c in range(4):
                        sums[c] += pixels[at + c]
            for c in range(4):
                out[(ty * target_w + tx) * 4 + c] = (sums[c] + (n >> 1)) // n
    return target_w, target_h, bytes(out)


def _parse_csv(text, ctx, limits):
    rows, row, field = [], [], []
    quoted = after_quote = any_content = False

    def end_field():
        nonlocal field, after_quote
        row.append("".join(field))
        field = []
        after_quote = False

    def end_row():
        nonlocal row, any_content
        end_field()
        if not (len(row) == 1 and row[0] == "" and not any_content):
            rows.append(row)
        if len(rows) > limits["max_csv_rows"] + 1:
            raise ctx.reject("INPUT_TOO_LARGE", "too many rows")
        row = []
        any_content = False

    i, n = 0, len(text)
    while i < n:
        ch = text[i]
        if len(field) > limits["max_csv_field_chars"]:
            raise ctx.reject("INPUT_TOO_LARGE", "field too long")
        if quoted:
            if ch == '"':
                if i + 1 < n and text[i + 1] == '"':
                    field.append('"')
                    i += 1
                else:
                    quoted, after_quote = False, True
            else:
                field.append(ch)
        elif ch == '"':
            if field or after_quote:
                raise ctx.reject("MALFORMED_CSV", "quote inside an unquoted field")
            quoted = any_content = True
        elif ch == ",":
            end_field()
            any_content = True
        elif ch in "\r\n":
            if ch == "\r" and i + 1 < n and text[i + 1] == "\n":
                i += 1
            end_row()
        elif after_quote:
            raise ctx.reject("MALFORMED_CSV", "text after a closing quote")
        else:
            field.append(ch)
            any_content = True
        i += 1
    if quoted:
        raise ctx.reject("MALFORMED_CSV", "unbalanced quote")
    if field or row or any_content:
        end_row()
    return rows


def _decode_utf8(raw, ctx, limits):
    if len(raw) > limits["max_text_bytes"]:
        raise ctx.reject("INPUT_TOO_LARGE", "input is larger than the converter accepts")
    try:
        text = raw.decode("utf-8")
    except UnicodeDecodeError:
        raise ctx.reject("NOT_UTF8_TEXT", "not UTF-8 text")
    return text[1:] if text.startswith("\ufeff") else text


class Converter:
    def __init__(self, source, output, limits):
        self._source, self._output, self._limits = source, output, limits

    async def _read(self, ctx, file_id):
        return base64.b64decode((await ctx.files.get(self._source, file_id))["base64"])

    async def _store(self, ctx, name, media_type, data, key):
        return await ctx.files.put(self._output, {"name": name, "mediaType": media_type, "base64": base64.b64encode(data).decode("ascii")}, key)

    async def thumbnail(self, ctx, file_id, max_side=128, name="thumb.png", key="thumb-v1"):
        if not isinstance(max_side, int) or isinstance(max_side, bool) or max_side < 1 or max_side > self._limits["max_side"]:
            raise ctx.reject("BAD_OPTION", "maxSide is out of range")
        width, height, pixels, alpha = decode_png(await self._read(ctx, file_id), ctx, self._limits)
        small_w, small_h, small = resize(width, height, pixels, max_side)
        png = encode_png(small_w, small_h, small, alpha)
        file = await self._store(ctx, name, "image/png", png, key)
        return {"fileId": file["id"], "width": small_w, "height": small_h, "sourceWidth": width, "sourceHeight": height, "bytes": len(png)}

    async def normalize_text(self, ctx, file_id, name="normalized.txt", key="text-v1"):
        text = _decode_utf8(await self._read(ctx, file_id), ctx, self._limits).replace("\r\n", "\n").replace("\r", "\n")
        if _CONTROL.search(text):
            raise ctx.reject("NOT_UTF8_TEXT", "control characters")
        data = text.encode("utf-8")
        file = await self._store(ctx, name, "text/plain", data, key)
        lines = 0 if text == "" else len(text.split("\n")) - (1 if text.endswith("\n") else 0)
        return {"fileId": file["id"], "bytes": len(data), "lines": lines}

    async def summarize_csv(self, ctx, file_id, sum_column=None):
        rows = _parse_csv(_decode_utf8(await self._read(ctx, file_id), ctx, self._limits), ctx, self._limits)
        if not rows:
            raise ctx.reject("MALFORMED_CSV", "empty file")
        columns = len(rows[0])
        if any(len(row) != columns for row in rows):
            raise ctx.reject("MALFORMED_CSV", "ragged row")
        if sum_column is not None and not (isinstance(sum_column, int) and not isinstance(sum_column, bool) and 0 <= sum_column < columns):
            raise ctx.reject("BAD_OPTION", "sumColumn is out of range")
        total = 0
        if sum_column is not None:
            for row in rows[1:]:
                if _INTEGER.match(row[sum_column]):
                    total += int(row[sum_column])
        return {"rows": len(rows) - 1, "columns": columns, "total": total}


def create_converter(source="uploads", output="converted", **limits):
    bound = dict(DEFAULT_LIMITS)
    for key, value in limits.items():
        if key not in bound:
            raise ValueError("unknown converter limit: " + key)
        bound[key] = value
    if any(not isinstance(value, int) or isinstance(value, bool) or value <= 0 for value in bound.values()):
        raise ValueError("converter limits must be positive integers")
    return Converter(source, output, bound)
