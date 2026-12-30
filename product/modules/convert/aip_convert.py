"""AIP convert module (RT-06): image thumbnails (PNG, JPEG, GIF, WebP lossless), PDF page count and text extraction, text
normalisation and CSV summaries as bounded managed-job helpers.

Same contract and the same decoded pixels / extracted text as aip-convert.mjs. Copy this file into the worker directory and load it
from a sibling path (the worker runs with -P, so `import aip_convert` does not resolve):

    spec = importlib.util.spec_from_file_location("aip_convert", os.path.join(_here, "lib", "aip_convert.py"))
    aip_convert = importlib.util.module_from_spec(spec); spec.loader.exec_module(aip_convert)
    convert = aip_convert.create_converter(source="uploads", output="thumbnails")

    async def thumbnail(input, ctx):
        return await convert.thumbnail(ctx, input["fileId"], max_side=128)

The job declares `access files.uploads, files.thumbnails`; the module reads and writes only through `ctx.files`, so owner
scoping, quota, bucket file policy and the effect journal apply unchanged. No filesystem, no network, standard library only.
Input size, pixel count and every size derived from a header are checked before any large allocation, so a tiny file that claims
huge dimensions or inflates to gigabytes is refused after its header was read; every decoder loop is bounded by the (already
limited) image size or by the input length. All refusals are `ctx.reject` (a business failure with an appCode).

Image input: PNG (non-interlaced 8-bit, all colour types and filters), JPEG (baseline, extended sequential and progressive
Huffman, 8-bit gray and YCbCr/RGB, restart markers; CMYK, arithmetic, lossless and 12-bit are refused), GIF (first frame,
transparency, interlace) and WebP lossless (VP8L, also inside a VP8X container). WebP lossy (VP8), animated WebP and other formats
are refused as UNSUPPORTED_*. The JPEG decoder follows libjpeg's integer IDCT, "fancy" upsampling and colour conversion, so its
pixels equal libjpeg's. The output is a fresh RGB or RGBA PNG, deflate-compressed (adaptive None/Sub/Up filters) without
ancillary chunks. PDF: page count and text, not rendering. Pure Python is slow: a large image needs a longer job deadline.
"""

import base64
import re
import struct
import zlib

MODULE_ABI = "aip-convert/2"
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
    "max_output_bytes": 1024 * 1024,
    "max_pdf_objects": 100_000,
    "max_pdf_pages": 5000,
    "max_pdf_stream_bytes": 8 * 1024 * 1024,
    "max_pdf_inflated_bytes": 32 * 1024 * 1024,
    "max_pdf_text_chars": 1_000_000,
}
_CONTROL = re.compile("[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]")
_INTEGER = re.compile(r"^-?[0-9]{1,15}\Z")


def _chunk(kind, data):
    body = kind + data
    return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body) & 0xFFFFFFFF)


def _paeth(a, b, c):
    p = a + b - c
    pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
    return a if pa <= pb and pa <= pc else b if pb <= pc else c


def _too_large(raw, ctx, limits):
    if len(raw) > limits["max_input_bytes"]:
        raise ctx.reject("INPUT_TOO_LARGE", "input is larger than the converter accepts")


def decode_png(raw, ctx, limits=DEFAULT_LIMITS):
    """Returns (width, height, rgba bytes, has_alpha)."""
    _too_large(raw, ctx, limits)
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
        if filter_type == 0:
            rows[start:start + stride] = line
            continue
        for i in range(stride):
            left = rows[start + i - channels] if i >= channels else 0
            up = rows[prior + i] if y > 0 else 0
            if filter_type == 1:
                predictor = left
            elif filter_type == 2:
                predictor = up
            elif filter_type == 3:
                predictor = (left + up) >> 1
            else:
                predictor = _paeth(left, up, rows[prior + i - channels] if y > 0 and i >= channels else 0)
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
    """Fresh RGB or RGBA PNG. Each scanline uses the filter (None, Sub or Up) with the smallest sum of absolute signed residuals (ties
    to the lower number) and the data is deflated at level 6. The compressed bytes differ between zlib builds; the decoded pixels do not."""
    channels = 4 if alpha else 3
    stride = width * channels
    scan = bytearray()
    prior = [0] * stride
    for y in range(height):
        row = []
        for x in range(width):
            at = (y * width + x) * 4
            row.extend(pixels[at:at + channels])
        sub = [(row[i] - (row[i - channels] if i >= channels else 0)) & 0xFF for i in range(stride)]
        up = [(row[i] - prior[i]) & 0xFF for i in range(stride)]
        costs = [sum(v if v < 128 else 256 - v for v in line) for line in (row, sub, up)]
        if costs[1] < costs[0] and costs[1] <= costs[2]:
            best, line = 1, sub
        elif costs[2] < costs[0] and costs[2] < costs[1]:
            best, line = 2, up
        else:
            best, line = 0, row
        scan.append(best)
        scan += bytes(line)
        prior = row
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6 if alpha else 2, 0, 0, 0)
    return _SIGNATURE + _chunk(b"IHDR", ihdr) + _chunk(b"IDAT", zlib.compress(bytes(scan), 6)) + _chunk(b"IEND", b"")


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


# --------------------------------------------------------------------------------------------------------------------
# GIF: the first frame, composited on a transparent logical screen. Transparent index -> alpha 0, interlace supported.
# --------------------------------------------------------------------------------------------------------------------
def decode_gif(raw, ctx, limits=DEFAULT_LIMITS):
    _too_large(raw, ctx, limits)

    def bad(why):
        return ctx.reject("CORRUPT_GIF", why)

    head = raw[:6]
    if len(raw) < 14 or head not in (b"GIF87a", b"GIF89a"):
        raise ctx.reject("NOT_AN_IMAGE", "not a GIF")
    screen_w, screen_h, flags = struct.unpack("<HHB", raw[6:11])
    if screen_w == 0 or screen_h == 0 or screen_w * screen_h > limits["max_pixels"]:
        raise ctx.reject("IMAGE_TOO_LARGE", "pixel limit")
    pos = 13
    global_palette = None
    if flags & 0x80:
        size = 3 << ((flags & 7) + 1)
        if pos + size > len(raw):
            raise bad("truncated palette")
        global_palette = raw[pos:pos + size]
        pos += size
    transparent = -1
    blocks = 0

    def sub_blocks():
        nonlocal pos
        parts = []
        while True:
            if pos >= len(raw):
                raise bad("truncated data")
            size = raw[pos]
            pos += 1
            if size == 0:
                return b"".join(parts)
            if pos + size > len(raw):
                raise bad("truncated data")
            parts.append(raw[pos:pos + size])
            pos += size

    while True:
        blocks += 1
        if blocks > limits["max_chunks"]:
            raise bad("too many blocks")
        if pos >= len(raw):
            raise bad("no image")
        block = raw[pos]
        pos += 1
        if block == 0x21:
            if pos >= len(raw):
                raise bad("truncated extension")
            label = raw[pos]
            pos += 1
            data = sub_blocks()
            if label == 0xF9 and len(data) >= 4 and (data[0] & 1):
                transparent = data[3]
        elif block == 0x2C:
            if pos + 9 > len(raw):
                raise bad("truncated image descriptor")
            left, top, w, h, packed = struct.unpack("<HHHHB", raw[pos:pos + 9])
            pos += 9
            if w == 0 or h == 0 or left + w > screen_w or top + h > screen_h:
                raise bad("frame outside the screen")
            palette = global_palette
            if packed & 0x80:
                size = 3 << ((packed & 7) + 1)
                if pos + size > len(raw):
                    raise bad("truncated palette")
                palette = raw[pos:pos + size]
                pos += size
            if palette is None:
                raise bad("no palette")
            if pos >= len(raw):
                raise bad("truncated image data")
            min_code = raw[pos]
            pos += 1
            if not 2 <= min_code <= 8:
                raise bad("LZW code size")
            data = sub_blocks()
            total = w * h
            index = bytearray(total)
            clear = 1 << min_code
            eoi = clear + 1
            prefix = [0] * 4096
            suffix = [0] * 4096
            code_size, nxt, prev, first, op, bit_buf, bit_count, at = min_code + 1, eoi + 1, -1, 0, 0, 0, 0, 0
            while op < total:
                while bit_count < code_size:
                    if at >= len(data):
                        raise bad("truncated image data")
                    bit_buf |= data[at] << bit_count
                    at += 1
                    bit_count += 8
                code = bit_buf & ((1 << code_size) - 1)
                bit_buf >>= code_size
                bit_count -= code_size
                if code == clear:
                    code_size, nxt, prev = min_code + 1, eoi + 1, -1
                    continue
                if code == eoi:
                    break
                if prev == -1:
                    if code >= clear:
                        raise bad("first code after a clear must be a literal")
                    index[op] = code
                    op += 1
                    prev = first = code
                    continue
                stack = []
                if code < nxt:
                    c = code
                elif code == nxt:
                    stack.append(first)
                    c = prev
                else:
                    raise bad("LZW code out of range")
                while c >= clear:
                    stack.append(suffix[c])
                    c = prefix[c]
                stack.append(c)
                first = c
                while stack and op < total:
                    index[op] = stack.pop()
                    op += 1
                if nxt < 4096:
                    prefix[nxt] = prev
                    suffix[nxt] = first
                    nxt += 1
                    if nxt == (1 << code_size) and code_size < 12:
                        code_size += 1
                prev = code
            if op < total:
                raise bad("image data ends before the frame is complete")
            pixels = bytearray(screen_w * screen_h * 4)
            colors = len(palette) // 3
            row_order = []
            if packed & 0x40:
                for start, step in ((0, 8), (4, 8), (2, 4), (1, 2)):
                    row_order.extend(range(start, h, step))
            alpha = screen_w * screen_h != total
            for r in range(h):
                y = row_order[r] if row_order else r
                for x in range(w):
                    value = index[r * w + x]
                    d = ((top + y) * screen_w + left + x) * 4
                    if value == transparent:
                        alpha = True
                        continue
                    if value >= colors:
                        raise bad("palette index")
                    pixels[d:d + 4] = bytes((palette[value * 3], palette[value * 3 + 1], palette[value * 3 + 2], 255))
            return screen_w, screen_h, bytes(pixels), alpha
        else:
            raise bad("unexpected block")


# --------------------------------------------------------------------------------------------------------------------
# JPEG: baseline, extended sequential and progressive Huffman, 8-bit, 1 or 3 components. The arithmetic is libjpeg's: jidctint
# (the default "islow" IDCT), fancy h2v1/h2v2/h1v2 upsampling with libjpeg's edge rules and its fixed-point YCbCr conversion.
# --------------------------------------------------------------------------------------------------------------------
_ZIGZAG = (0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63)
_STORE_LIMIT = 1 << 20


def _fix(x):
    return int(x * 65536 + 0.5)


_CR_R = [(_fix(1.402) * (i - 128) + 32768) >> 16 for i in range(256)]
_CB_B = [(_fix(1.772) * (i - 128) + 32768) >> 16 for i in range(256)]
_CR_G = [-_fix(0.71414) * (i - 128) for i in range(256)]
_CB_G = [-_fix(0.34414) * (i - 128) + 32768 for i in range(256)]


def _clamp8(v):
    return 0 if v < 0 else 255 if v > 255 else v


def _idct_pass(i0, i1, i2, i3, i4, i5, i6, i7, shift):
    z1 = (i2 + i6) * 4433
    t2 = z1 + i6 * -15137
    t3 = z1 + i2 * 6270
    t0 = (i0 + i4) * 8192
    t1 = (i0 - i4) * 8192
    t10, t13, t11, t12 = t0 + t3, t0 - t3, t1 + t2, t1 - t2
    a0, a1, a2, a3 = i7, i5, i3, i1
    z1 = a0 + a3
    z2 = a1 + a2
    z3 = a0 + a2
    z4 = a1 + a3
    z5 = (z3 + z4) * 9633
    a0 *= 2446
    a1 *= 16819
    a2 *= 25172
    a3 *= 12299
    z1 *= -7373
    z2 *= -20995
    z3 *= -16069
    z4 *= -3196
    z3 += z5
    z4 += z5
    a0 += z1 + z3
    a1 += z2 + z4
    a2 += z2 + z3
    a3 += z1 + z4
    half = 1 << (shift - 1)
    return (
        (t10 + a3 + half) >> shift, (t11 + a2 + half) >> shift, (t12 + a1 + half) >> shift, (t13 + a0 + half) >> shift,
        (t13 - a0 + half) >> shift, (t12 - a1 + half) >> shift, (t11 - a2 + half) >> shift, (t10 - a3 + half) >> shift,
    )


def _idct(block, base, quant, out, out_offset, out_stride):
    """libjpeg jidctint: dequantised natural-order block in, 8x8 samples (level shifted and clamped) out."""
    ws = [0] * 64
    for c in range(8):
        v = [max(-32768, min(32767, block[base + c + i * 8] * quant[c + i * 8])) for i in range(8)]
        if not any(v[1:]):
            dc = v[0] * 4
            for r in range(8):
                ws[c + r * 8] = dc
            continue
        res = _idct_pass(v[0], v[1], v[2], v[3], v[4], v[5], v[6], v[7], 11)
        for r in range(8):
            ws[c + r * 8] = res[r]
    for r in range(8):
        w = r * 8
        res = _idct_pass(ws[w], ws[w + 1], ws[w + 2], ws[w + 3], ws[w + 4], ws[w + 5], ws[w + 6], ws[w + 7], 18)
        o = out_offset + r * out_stride
        for c in range(8):
            v = res[c] + 128
            out[o + c] = 0 if v < 0 else 255 if v > 255 else v


def _huffman_table(counts, symbols, bad):
    maxcode = [-1] * 18
    mincode = [0] * 17
    valptr = [0] * 17
    code = 0
    k = 0
    for length in range(1, 17):
        valptr[length] = k
        mincode[length] = code
        code += counts[length - 1]
        k += counts[length - 1]
        if counts[length - 1] > 0:
            maxcode[length] = code - 1
        if code > 1 << length:
            raise bad("invalid Huffman table")
        code <<= 1
    return maxcode, mincode, valptr, symbols


def decode_jpeg(raw, ctx, limits=DEFAULT_LIMITS):
    _too_large(raw, ctx, limits)

    def bad(why):
        return ctx.reject("CORRUPT_JPEG", why)

    def unsupported(why):
        return ctx.reject("UNSUPPORTED_JPEG", why)

    if len(raw) < 4 or raw[0] != 0xFF or raw[1] != 0xD8:
        raise ctx.reject("NOT_AN_IMAGE", "not a JPEG")
    n = len(raw)
    quant = [None] * 4
    dc_tables = [None] * 4
    ac_tables = [None] * 4
    state = {"frame": None, "restart": 0, "adobe": -1, "jfif": False, "scans": 0}
    pos = 2
    ended = False
    while pos < n and not ended:
        if raw[pos] != 0xFF:
            raise bad("marker expected")
        while pos < n and raw[pos] == 0xFF:
            pos += 1
        if pos >= n:
            raise bad("bad marker")
        marker = raw[pos]
        pos += 1
        if marker == 0:
            raise bad("bad marker")
        if marker == 0xD9:
            ended = True
            break
        if 0xD0 <= marker <= 0xD7 or marker == 0x01:
            continue
        if marker == 0xD8:
            raise bad("second SOI")
        if pos + 2 > n:
            raise bad("truncated segment")
        seg_len = (raw[pos] << 8) | raw[pos + 1]
        if seg_len < 2 or pos + seg_len > n:
            raise bad("truncated segment")
        seg = raw[pos + 2:pos + seg_len]
        pos += seg_len
        if marker == 0xDB:
            at = 0
            while at < len(seg):
                pq, tq = seg[at] >> 4, seg[at] & 15
                at += 1
                if pq > 1 or tq > 3:
                    raise bad("quantisation table")
                size = 128 if pq else 64
                if at + size > len(seg):
                    raise bad("quantisation table")
                table = [0] * 64
                for i in range(64):
                    table[_ZIGZAG[i]] = ((seg[at + 2 * i] << 8) | seg[at + 2 * i + 1]) if pq else seg[at + i]
                quant[tq] = table
                at += size
        elif marker == 0xC4:
            at = 0
            while at < len(seg):
                tc, th = seg[at] >> 4, seg[at] & 15
                at += 1
                if tc > 1 or th > 3 or at + 16 > len(seg):
                    raise bad("Huffman table")
                counts = list(seg[at:at + 16])
                at += 16
                total = sum(counts)
                if total == 0 or total > 256 or at + total > len(seg):
                    raise bad("Huffman table")
                table = _huffman_table(counts, seg[at:at + total], bad)
                at += total
                (ac_tables if tc else dc_tables)[th] = table
        elif marker == 0xDD:
            if len(seg) != 2:
                raise bad("restart interval")
            state["restart"] = (seg[0] << 8) | seg[1]
        elif marker == 0xE0:
            if len(seg) >= 5 and seg[:5] == b"JFIF\0":
                state["jfif"] = True
        elif marker == 0xEE:
            if len(seg) >= 12 and seg[:5] == b"Adobe":
                state["adobe"] = seg[11]
        elif marker in (0xC0, 0xC1, 0xC2):
            if state["frame"] is not None:
                raise bad("second frame header")
            if len(seg) < 6:
                raise bad("frame header")
            if seg[0] != 8:
                raise unsupported("only 8-bit JPEG is supported")
            height, width, count = (seg[1] << 8) | seg[2], (seg[3] << 8) | seg[4], seg[5]
            if width == 0 or height == 0:
                raise bad("image size")
            if count == 4:
                raise unsupported("CMYK JPEG is not supported")
            if count not in (1, 3):
                raise unsupported("component count")
            if len(seg) != 6 + 3 * count:
                raise bad("frame header")
            if width * height > limits["max_pixels"]:
                raise ctx.reject("IMAGE_TOO_LARGE", "pixel limit")
            components = []
            for i in range(count):
                cid, h, v, tq = seg[6 + 3 * i], seg[7 + 3 * i] >> 4, seg[7 + 3 * i] & 15, seg[8 + 3 * i]
                if h < 1 or h > 4 or v < 1 or v > 4 or tq > 3 or any(c["id"] == cid for c in components):
                    raise bad("component")
                components.append({"id": cid, "h": h, "v": v, "tq": tq, "pred": 0, "td": 0, "ta": 0})
            hmax = max(c["h"] for c in components)
            vmax = max(c["v"] for c in components)
            mcus_x = -(-width // (8 * hmax))
            mcus_y = -(-height // (8 * vmax))
            samples = 0
            for c in components:
                if hmax % c["h"] or vmax % c["v"]:
                    raise unsupported("sampling factors")
                c["width"] = -(-(width * c["h"]) // hmax)
                c["height"] = -(-(height * c["v"]) // vmax)
                c["blocks_x"] = mcus_x * c["h"]
                c["blocks_y"] = mcus_y * c["v"]
                samples += c["blocks_x"] * c["blocks_y"] * 64
            if samples > 8 * limits["max_pixels"] + 100_000:
                raise ctx.reject("IMAGE_TOO_LARGE", "pixel limit")
            for c in components:
                c["coeffs"] = [0] * (c["blocks_x"] * c["blocks_y"] * 64)
            state["frame"] = {"width": width, "height": height, "progressive": marker == 0xC2, "components": components, "hmax": hmax, "vmax": vmax, "mcus_x": mcus_x, "mcus_y": mcus_y}
        elif 0xC3 <= marker <= 0xCF and marker not in (0xC4, 0xC8, 0xCC):
            raise unsupported("only Huffman-coded sequential and progressive JPEG is supported")
        elif marker == 0xDA:
            if state["frame"] is None:
                raise bad("scan before frame header")
            state["scans"] += 1
            if state["scans"] > 32:
                raise bad("too many scans")
            pos = _jpeg_scan(raw, seg, pos, state, dc_tables, ac_tables, bad)
    if not ended or state["frame"] is None or state["scans"] == 0:
        raise bad("incomplete JPEG")
    return _jpeg_reconstruct(state, quant, bad)


def _jpeg_scan(raw, seg, start, state, dc_tables, ac_tables, bad):
    frame = state["frame"]
    n = len(raw)
    ns = seg[0] if seg else 0
    if not (1 <= ns <= len(frame["components"])) or len(seg) != 4 + 2 * ns:
        raise bad("scan header")
    used = []
    for i in range(ns):
        comp = next((c for c in frame["components"] if c["id"] == seg[1 + 2 * i]), None)
        td, ta = seg[2 + 2 * i] >> 4, seg[2 + 2 * i] & 15
        if comp is None or any(comp is u for u in used) or td > 3 or ta > 3:
            raise bad("scan component")
        used.append(comp)
        comp["td"], comp["ta"] = td, ta
    ss, se, ah, al = seg[1 + 2 * ns], seg[2 + 2 * ns], seg[3 + 2 * ns] >> 4, seg[3 + 2 * ns] & 15
    progressive = frame["progressive"]
    if not progressive:
        if ss != 0 or se != 63 or ah != 0 or al != 0:
            raise bad("sequential scan parameters")
    elif ss == 0:
        if se != 0 or al > 13 or (ah != 0 and ah != al + 1):
            raise bad("progressive DC scan parameters")
    elif ns != 1 or ss > se or se > 63 or al > 13 or (ah != 0 and ah != al + 1):
        raise bad("progressive AC scan parameters")
    if ns > 1 and sum(c["h"] * c["v"] for c in used) > 10:
        raise bad("too many blocks per MCU")
    need_dc = ss == 0 and ah == 0
    need_ac = ss > 0 or not progressive
    for c in used:
        if (need_dc and dc_tables[c["td"]] is None) or (need_ac and ac_tables[c["ta"]] is None):
            raise bad("missing Huffman table")
    s = {"at": start, "buf": 0, "cnt": 0, "eobrun": 0}

    def read_bit():
        if s["cnt"] == 0:
            at = s["at"]
            if at >= n:
                raise bad("truncated scan")
            byte = raw[at]
            at += 1
            if byte == 0xFF:
                if at < n and raw[at] == 0:
                    at += 1
                else:
                    raise bad("marker inside entropy-coded data")
            s["at"] = at
            s["buf"] = byte
            s["cnt"] = 8
        s["cnt"] -= 1
        return (s["buf"] >> s["cnt"]) & 1

    def receive(count):
        v = 0
        for _ in range(count):
            v = (v << 1) | read_bit()
        return v

    def extend(v, count):
        return v - (1 << count) + 1 if v < 1 << (count - 1) else v

    def store(v):
        return -_STORE_LIMIT if v < -_STORE_LIMIT else _STORE_LIMIT if v > _STORE_LIMIT else v

    def decode_huffman(table):
        maxcode, mincode, valptr, symbols = table
        code = 0
        for length in range(1, 17):
            code = (code << 1) | read_bit()
            if maxcode[length] >= 0 and code <= maxcode[length] and code >= mincode[length]:
                return symbols[valptr[length] + code - mincode[length]]
        raise bad("invalid Huffman code")

    natural = _ZIGZAG
    p1 = 1 << al
    m1 = -1 << al

    def block(comp, offset):
        coeffs = comp["coeffs"]
        if not progressive:
            t = decode_huffman(dc_tables[comp["td"]])
            if t > 16:
                raise bad("DC category")
            comp["pred"] += 0 if t == 0 else extend(receive(t), t)
            coeffs[offset] = store(comp["pred"])
            k = 1
            ac = ac_tables[comp["ta"]]
            while k < 64:
                rs = decode_huffman(ac)
                sz, r = rs & 15, rs >> 4
                if sz == 0:
                    if r < 15:
                        break
                    k += 16
                    continue
                k += r
                if k > 63:
                    raise bad("coefficient index")
                coeffs[offset + natural[k]] = store(extend(receive(sz), sz))
                k += 1
        elif ss == 0:
            if ah == 0:
                t = decode_huffman(dc_tables[comp["td"]])
                if t > 16:
                    raise bad("DC category")
                comp["pred"] += 0 if t == 0 else extend(receive(t), t)
                coeffs[offset] = store(comp["pred"] * (1 << al))
            elif read_bit():
                coeffs[offset] |= p1
        elif ah == 0:
            if s["eobrun"] > 0:
                s["eobrun"] -= 1
                return
            ac = ac_tables[comp["ta"]]
            k = ss
            while k <= se:
                rs = decode_huffman(ac)
                sz, r = rs & 15, rs >> 4
                if sz:
                    k += r
                    if k > 63:
                        raise bad("coefficient index")
                    coeffs[offset + natural[k]] = store(extend(receive(sz), sz) * (1 << al))
                elif r == 15:
                    k += 15
                else:
                    s["eobrun"] = (1 << r) + (receive(r) if r else 0) - 1
                    break
                k += 1
        else:
            ac = ac_tables[comp["ta"]]
            k = ss
            if s["eobrun"] == 0:
                while k <= se:
                    rs = decode_huffman(ac)
                    r, sz = rs >> 4, rs & 15
                    if sz:
                        if sz != 1:
                            raise bad("refinement magnitude")
                        sz = p1 if read_bit() else m1
                    elif r != 15:
                        s["eobrun"] = 1 << r
                        if r:
                            s["eobrun"] += receive(r)
                        break
                    while k <= se:
                        idx = offset + natural[k]
                        value = coeffs[idx]
                        if value != 0:
                            if read_bit() and (value & p1) == 0:
                                coeffs[idx] = store(value + (p1 if value >= 0 else m1))
                        else:
                            r -= 1
                            if r < 0:
                                break
                        k += 1
                    if sz:
                        if k > se:
                            raise bad("coefficient index")
                        coeffs[offset + natural[k]] = sz
                    k += 1
            if s["eobrun"] > 0:
                while k <= se:
                    idx = offset + natural[k]
                    value = coeffs[idx]
                    if value != 0 and read_bit() and (value & p1) == 0:
                        coeffs[idx] = store(value + (p1 if value >= 0 else m1))
                    k += 1
                s["eobrun"] -= 1

    if ns == 1:
        only = used[0]
        per_line = -(-only["width"] // 8)
        per_column = -(-only["height"] // 8)
        units = per_line * per_column

        def unit(u):
            block(only, ((u // per_line) * only["blocks_x"] + (u % per_line)) * 64)
    else:
        units = frame["mcus_x"] * frame["mcus_y"]

        def unit(u):
            row, col = divmod(u, frame["mcus_x"])
            for comp in used:
                for v in range(comp["v"]):
                    for h in range(comp["h"]):
                        block(comp, ((row * comp["v"] + v) * comp["blocks_x"] + col * comp["h"] + h) * 64)

    for c in frame["components"]:
        c["pred"] = 0
    restart = state["restart"]
    restarts = 0
    for u in range(units):
        if restart and u > 0 and u % restart == 0:
            s["cnt"] = 0
            s["eobrun"] = 0
            at = s["at"]
            if at + 1 >= n or raw[at] != 0xFF or raw[at + 1] != 0xD0 + (restarts & 7):
                raise bad("restart marker expected")
            s["at"] = at + 2
            restarts += 1
            for c in frame["components"]:
                c["pred"] = 0
        unit(u)
    nxt = s["at"]
    while nxt + 1 < n and not (raw[nxt] == 0xFF and raw[nxt + 1] != 0 and raw[nxt + 1] != 0xFF and not (0xD0 <= raw[nxt + 1] <= 0xD7)):
        nxt += 1
    if nxt + 1 >= n:
        raise bad("missing end of image")
    return nxt


def _jpeg_reconstruct(state, quant, bad):
    frame = state["frame"]
    width, height, components = frame["width"], frame["height"], frame["components"]
    planes = []
    for c in components:
        table = quant[c["tq"]]
        if table is None:
            raise bad("missing quantisation table")
        stride = c["blocks_x"] * 8
        plane = bytearray(stride * c["blocks_y"] * 8)
        for by in range(c["blocks_y"]):
            for bx in range(c["blocks_x"]):
                _idct(c["coeffs"], (by * c["blocks_x"] + bx) * 64, table, plane, by * 8 * stride + bx * 8, stride)
        planes.append(_jpeg_upsample(plane, stride, c, frame))
    pixels = bytearray(width * height * 4)
    adobe, jfif = state["adobe"], state["jfif"]
    rgb_model = len(components) == 3 and (adobe == 0 or (adobe < 0 and not jfif and [c["id"] for c in components] == [82, 71, 66]))
    count = len(components)
    for i in range(width * height):
        d = i * 4
        if count == 1:
            v = planes[0][i]
            pixels[d:d + 4] = bytes((v, v, v, 255))
        elif rgb_model:
            pixels[d:d + 4] = bytes((planes[0][i], planes[1][i], planes[2][i], 255))
        else:
            y, cb, cr = planes[0][i], planes[1][i], planes[2][i]
            pixels[d:d + 4] = bytes((_clamp8(y + _CR_R[cr]), _clamp8(y + ((_CB_G[cb] + _CR_G[cr]) >> 16)), _clamp8(y + _CB_B[cb]), 255))
    return width, height, bytes(pixels), False


def _jpeg_upsample(plane, stride, c, frame):
    width, height, hmax, vmax = frame["width"], frame["height"], frame["hmax"], frame["vmax"]
    fx, fy = hmax // c["h"], vmax // c["v"]
    out = bytearray(width * height)
    comp_h = c["height"]

    def row_at(y):
        return 0 if y < 0 else comp_h - 1 if y >= comp_h else y

    if fx == 1 and fy == 1:
        for y in range(height):
            out[y * width:(y + 1) * width] = plane[y * stride:y * stride + width]
    elif fx == 2 and fy == 1 and c["width"] > 2:
        dw = c["width"]
        for y in range(height):
            o, base = y * width, y * stride
            line = [0] * (2 * dw)
            line[0] = plane[base]
            line[1] = (plane[base] * 3 + plane[base + 1] + 2) >> 2
            for i in range(1, dw - 1):
                v = plane[base + i] * 3
                line[2 * i] = (v + plane[base + i - 1] + 1) >> 2
                line[2 * i + 1] = (v + plane[base + i + 1] + 2) >> 2
            line[2 * (dw - 1)] = (plane[base + dw - 1] * 3 + plane[base + dw - 2] + 1) >> 2
            line[2 * (dw - 1) + 1] = plane[base + dw - 1]
            out[o:o + width] = bytes(line[:width])
    elif fx == 2 and fy == 2 and c["width"] > 2:
        dw = c["width"]
        for y in range(height):
            in_row = y >> 1
            other = row_at(in_row - 1 if (y & 1) == 0 else in_row + 1)
            r0, r1 = in_row * stride, other * stride
            sums = [plane[r0 + i] * 3 + plane[r1 + i] for i in range(dw)]
            line = [0] * (2 * dw)
            line[0] = (sums[0] * 4 + 8) >> 4
            line[1] = (sums[0] * 3 + sums[1] + 7) >> 4
            for i in range(1, dw - 1):
                line[2 * i] = (sums[i] * 3 + sums[i - 1] + 8) >> 4
                line[2 * i + 1] = (sums[i] * 3 + sums[i + 1] + 7) >> 4
            line[2 * (dw - 1)] = (sums[dw - 1] * 3 + sums[dw - 2] + 8) >> 4
            line[2 * (dw - 1) + 1] = (sums[dw - 1] * 4 + 7) >> 4
            out[y * width:(y + 1) * width] = bytes(line[:width])
    elif fx == 1 and fy == 2:
        for y in range(height):
            in_row = y >> 1
            other = row_at(in_row - 1 if (y & 1) == 0 else in_row + 1)
            bias = 1 if (y & 1) == 0 else 2
            for x in range(width):
                out[y * width + x] = (plane[in_row * stride + x] * 3 + plane[other * stride + x] + bias) >> 2
    else:
        for y in range(height):
            for x in range(width):
                out[y * width + x] = plane[(y // fy) * stride + x // fx]
    return out


# --------------------------------------------------------------------------------------------------------------------
# WebP lossless (VP8L), also inside a VP8X container. Lossy (VP8) and animated files are refused.
# --------------------------------------------------------------------------------------------------------------------
_DISTANCE_MAP = (
    (0, 1), (1, 0), (1, 1), (-1, 1), (0, 2), (2, 0), (1, 2), (-1, 2), (2, 1), (-2, 1), (2, 2), (-2, 2), (0, 3), (3, 0), (1, 3), (-1, 3),
    (3, 1), (-3, 1), (2, 3), (-2, 3), (3, 2), (-3, 2), (0, 4), (4, 0), (1, 4), (-1, 4), (4, 1), (-4, 1), (3, 3), (-3, 3), (2, 4), (-2, 4),
    (4, 2), (-4, 2), (0, 5), (3, 4), (-3, 4), (4, 3), (-4, 3), (5, 0), (1, 5), (-1, 5), (5, 1), (-5, 1), (2, 5), (-2, 5), (5, 2), (-5, 2),
    (4, 4), (-4, 4), (3, 5), (-3, 5), (5, 3), (-5, 3), (0, 6), (6, 0), (1, 6), (-1, 6), (6, 1), (-6, 1), (2, 6), (-2, 6), (6, 2), (-6, 2),
    (4, 5), (-4, 5), (5, 4), (-5, 4), (3, 6), (-3, 6), (6, 3), (-6, 3), (0, 7), (7, 0), (1, 7), (-1, 7), (5, 5), (-5, 5), (7, 1), (-7, 1),
    (4, 6), (-4, 6), (6, 4), (-6, 4), (2, 7), (-2, 7), (7, 2), (-7, 2), (3, 7), (-3, 7), (7, 3), (-7, 3), (5, 6), (-5, 6), (6, 5), (-6, 5),
    (8, 0), (4, 7), (-4, 7), (7, 4), (-7, 4), (8, 1), (8, 2), (6, 6), (-6, 6), (8, 3), (5, 7), (-5, 7), (7, 5), (-7, 5), (8, 4), (6, 7),
    (-6, 7), (7, 6), (-7, 6), (8, 5), (7, 7), (-7, 7), (8, 6), (8, 7),
)
_CODE_LENGTH_ORDER = (17, 18, 0, 1, 2, 3, 4, 5, 16, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15)
_M32 = 0xFFFFFFFF


def _px_add(a, b):
    return (((a & 0xFF00FF00) + (b & 0xFF00FF00)) & 0xFF00FF00) | (((a & 0x00FF00FF) + (b & 0x00FF00FF)) & 0x00FF00FF)


def _px_avg(a, b):
    return (((a ^ b) & 0xFEFEFEFE) >> 1) + (a & b)


def _sat(v):
    return 0 if v < 0 else 255 if v > 255 else v


def _select(left, top, top_left):
    pl = pt = 0
    for s in (24, 16, 8, 0):
        pl += abs(((top >> s) & 255) - ((top_left >> s) & 255))
        pt += abs(((left >> s) & 255) - ((top_left >> s) & 255))
    return left if pl < pt else top


def _clamp_add_sub_full(a, b, c):
    out = 0
    for s in (24, 16, 8, 0):
        out |= _sat(((a >> s) & 255) + ((b >> s) & 255) - ((c >> s) & 255)) << s
    return out


def _clamp_add_sub_half(a, b):
    out = 0
    for s in (24, 16, 8, 0):
        d = ((a >> s) & 255) - ((b >> s) & 255)
        out |= _sat(((a >> s) & 255) + (d // 2 if d >= 0 else -((-d) // 2))) << s
    return out


def _delta8(t, c):
    t = t - 256 if t > 127 else t
    c = c - 256 if c > 127 else c
    return (t * c) >> 5


def decode_webp(raw, ctx, limits=DEFAULT_LIMITS):
    _too_large(raw, ctx, limits)

    def bad(why):
        return ctx.reject("CORRUPT_WEBP", why)

    if len(raw) < 20 or raw[:4] != b"RIFF" or raw[8:12] != b"WEBP":
        raise ctx.reject("NOT_AN_IMAGE", "not a WebP")
    end = struct.unpack("<I", raw[4:8])[0] + 8
    if end > len(raw) or end < 20:
        raise bad("RIFF length")
    pos, image, canvas, chunks = 12, None, None, 0
    while pos + 8 <= end:
        chunks += 1
        if chunks > limits["max_chunks"]:
            raise bad("too many chunks")
        tag = raw[pos:pos + 4]
        (size,) = struct.unpack("<I", raw[pos + 4:pos + 8])
        if pos + 8 + size > end:
            raise bad("chunk exceeds the file")
        data = raw[pos + 8:pos + 8 + size]
        if tag == b"VP8X":
            if size < 10:
                raise bad("VP8X")
            if data[0] & 0x02:
                raise ctx.reject("UNSUPPORTED_WEBP", "animated WebP is not supported")
            canvas = (1 + (data[4] | (data[5] << 8) | (data[6] << 16)), 1 + (data[7] | (data[8] << 8) | (data[9] << 16)))
        elif tag in (b"ANIM", b"ANMF"):
            raise ctx.reject("UNSUPPORTED_WEBP", "animated WebP is not supported")
        elif tag == b"VP8 ":
            raise ctx.reject("UNSUPPORTED_WEBP", "lossy WebP (VP8) is not supported")
        elif tag == b"VP8L":
            if image is not None:
                raise bad("second image chunk")
            image = data
        pos += 8 + size + (size & 1)
    if image is None:
        raise bad("no image data")
    result = _decode_lossless(image, ctx, limits, bad)
    if canvas is not None and (canvas[0] != result[0] or canvas[1] != result[1]):
        raise bad("canvas size")
    return result


def _decode_lossless(data, ctx, limits, bad):
    st = {"acc": 0, "bits": 0, "at": 0}
    n = len(data)

    def read_bits(count):
        if count == 0:
            return 0
        while st["bits"] < count:
            if st["at"] >= n:
                raise bad("truncated image data")
            st["acc"] |= data[st["at"]] << st["bits"]
            st["at"] += 1
            st["bits"] += 8
        value = st["acc"] & ((1 << count) - 1)
        st["acc"] >>= count
        st["bits"] -= count
        return value

    if n < 5 or data[0] != 0x2F:
        raise bad("VP8L signature")
    read_bits(8)
    width = read_bits(14) + 1
    height = read_bits(14) + 1
    alpha_hint = read_bits(1)
    if read_bits(3) != 0:
        raise bad("VP8L version")
    if width * height > limits["max_pixels"]:
        raise ctx.reject("IMAGE_TOO_LARGE", "pixel limit")

    def build_code(lengths):
        count = [0] * 16
        nonzero = 0
        only = 0
        for sym, ln in enumerate(lengths):
            if ln:
                count[ln] += 1
                nonzero += 1
                only = sym
        if nonzero == 0:
            raise bad("empty prefix code")
        if nonzero == 1:
            return (only, None, None)
        left = 1
        for length in range(1, 16):
            left = (left << 1) - count[length]
            if left < 0:
                raise bad("over-subscribed prefix code")
        if left != 0:
            raise bad("incomplete prefix code")
        offsets = [0] * 17
        for length in range(1, 16):
            offsets[length + 1] = offsets[length] + count[length]
        symbols = [0] * nonzero
        for sym, ln in enumerate(lengths):
            if ln:
                symbols[offsets[ln]] = sym
                offsets[ln] += 1
        return (None, count, symbols)

    def read_symbol(code):
        single, count, symbols = code
        if single is not None:
            return single
        value = first = index = 0
        for length in range(1, 16):
            value |= read_bits(1)
            c = count[length]
            if value - c < first:
                return symbols[index + (value - first)]
            index += c
            first = (first + c) << 1
            value <<= 1
        raise bad("invalid prefix code")

    def read_code(alphabet):
        lengths = [0] * alphabet
        if read_bits(1):
            two = read_bits(1)
            wide = read_bits(1)
            first = read_bits(8 if wide else 1)
            if first >= alphabet:
                raise bad("symbol out of range")
            lengths[first] = 1
            if two:
                second = read_bits(8)
                if second >= alphabet:
                    raise bad("symbol out of range")
                lengths[second] = 1
            return build_code(lengths)
        order = read_bits(4) + 4
        if order > 19:
            raise bad("code length code")
        meta = [0] * 19
        for i in range(order):
            meta[_CODE_LENGTH_ORDER[i]] = read_bits(3)
        meta_code = build_code(meta)
        max_symbol = alphabet
        if read_bits(1):
            max_symbol = 2 + read_bits(2 + 2 * read_bits(3))
            if max_symbol > alphabet:
                raise bad("max_symbol")
        symbol = 0
        previous = 8
        while symbol < alphabet:
            if max_symbol == 0:
                break
            max_symbol -= 1
            value = read_symbol(meta_code)
            if value < 16:
                lengths[symbol] = value
                symbol += 1
                if value != 0:
                    previous = value
                continue
            repeat = 3 + read_bits(2) if value == 16 else 3 + read_bits(3) if value == 17 else 11 + read_bits(7)
            if symbol + repeat > alphabet:
                raise bad("code length repeat")
            fill = previous if value == 16 else 0
            for _ in range(repeat):
                lengths[symbol] = fill
                symbol += 1
        return build_code(lengths)

    def prefix_value(prefix):
        if prefix < 4:
            return prefix + 1
        extra = (prefix - 2) >> 1
        offset = (2 + (prefix & 1)) << extra
        return offset + read_bits(extra) + 1

    def read_image(xsize, ysize, main):
        cache_bits = 0
        if read_bits(1):
            cache_bits = read_bits(4)
            if cache_bits < 1 or cache_bits > 11:
                raise bad("color cache size")
        meta_bits = 0
        entropy = None
        entropy_width = 0
        groups = 1
        if main and read_bits(1):
            meta_bits = read_bits(3) + 2
            entropy_width = -(-xsize // (1 << meta_bits))
            entropy = read_image(entropy_width, -(-ysize // (1 << meta_bits)), False)
            groups = max(((v >> 8) & 0xFFFF) for v in entropy) + 1
            if groups > 4096:
                raise bad("too many prefix groups")
        cache_size = (1 << cache_bits) if cache_bits else 0
        codes = []
        for _ in range(groups):
            codes.append((read_code(256 + 24 + cache_size), read_code(256), read_code(256), read_code(256), read_code(40)))
        total = xsize * ysize
        out = [0] * total
        cache = [0] * cache_size if cache_bits else None
        shift = 32 - cache_bits
        i = 0
        while i < total:
            x = i % xsize
            y = i // xsize
            group = ((entropy[(y >> meta_bits) * entropy_width + (x >> meta_bits)] >> 8) & 0xFFFF) if entropy is not None else 0
            code = codes[group]
            sym = read_symbol(code[0])
            if sym < 256:
                r = read_symbol(code[1])
                b = read_symbol(code[2])
                a = read_symbol(code[3])
                argb = (a << 24) | (r << 16) | (sym << 8) | b
                out[i] = argb
                i += 1
                if cache is not None:
                    cache[((0x1E35A7BD * argb) & _M32) >> shift] = argb
            elif sym < 280:
                length = prefix_value(sym - 256)
                dist_code = prefix_value(read_symbol(code[4]))
                if dist_code > 120:
                    dist = dist_code - 120
                else:
                    dx, dy = _DISTANCE_MAP[dist_code - 1]
                    dist = max(1, dx + dy * xsize)
                if dist > i or i + length > total:
                    raise bad("backward reference out of range")
                for _ in range(length):
                    argb = out[i - dist]
                    out[i] = argb
                    i += 1
                    if cache is not None:
                        cache[((0x1E35A7BD * argb) & _M32) >> shift] = argb
            else:
                if sym - 280 >= cache_size:
                    raise bad("color cache index")
                argb = cache[sym - 280]
                out[i] = argb
                i += 1
                cache[((0x1E35A7BD * argb) & _M32) >> shift] = argb
        return out

    transforms = []
    xsize = width
    seen = set()
    while read_bits(1):
        kind = read_bits(2)
        if kind in seen:
            raise bad("transform used twice")
        seen.add(kind)
        t = {"type": kind, "width": xsize}
        if kind in (0, 1):
            t["bits"] = read_bits(3) + 2
            t["blocks"] = -(-xsize // (1 << t["bits"]))
            t["data"] = read_image(t["blocks"], -(-height // (1 << t["bits"])), False)
        elif kind == 3:
            count = read_bits(8) + 1
            table = read_image(count, 1, False)
            for k in range(1, count):
                table[k] = _px_add(table[k], table[k - 1])
            t["table"] = table
            t["width_bits"] = 0 if count > 16 else 1 if count > 4 else 2 if count > 2 else 3
            xsize = -(-xsize // (1 << t["width_bits"]))
        transforms.append(t)
    pixels = read_image(xsize, height, True)
    for t in reversed(transforms):
        w = t["width"]
        if t["type"] == 2:
            for k, p in enumerate(pixels):
                g = (p >> 8) & 0xFF
                pixels[k] = (p & 0xFF00FF00) | (((((p >> 16) & 0xFF) + g) & 0xFF) << 16) | (((p & 0xFF) + g) & 0xFF)
        elif t["type"] == 1:
            for y in range(height):
                for x in range(w):
                    m = t["data"][(y >> t["bits"]) * t["blocks"] + (x >> t["bits"])]
                    k = y * w + x
                    p = pixels[k]
                    g2r, g2b, r2b, g = m & 0xFF, (m >> 8) & 0xFF, (m >> 16) & 0xFF, (p >> 8) & 0xFF
                    r = (((p >> 16) & 0xFF) + _delta8(g2r, g)) & 0xFF
                    b = ((p & 0xFF) + _delta8(g2b, g) + _delta8(r2b, r)) & 0xFF
                    pixels[k] = (p & 0xFF000000) | (r << 16) | (g << 8) | b
        elif t["type"] == 0:
            out = pixels
            out[0] = _px_add(out[0], 0xFF000000)
            for x in range(1, w):
                out[x] = _px_add(out[x], out[x - 1])
            data_t, bits, blocks = t["data"], t["bits"], t["blocks"]
            for y in range(1, height):
                out[y * w] = _px_add(out[y * w], out[(y - 1) * w])
                for x in range(1, w):
                    k = y * w + x
                    mode = (data_t[(y >> bits) * blocks + (x >> bits)] >> 8) & 0xF
                    left, top, top_left, top_right = out[k - 1], out[k - w], out[k - w - 1], out[k - w + 1]
                    if mode == 1:
                        p = left
                    elif mode == 2:
                        p = top
                    elif mode == 3:
                        p = top_right
                    elif mode == 4:
                        p = top_left
                    elif mode == 5:
                        p = _px_avg(_px_avg(left, top_right), top)
                    elif mode == 6:
                        p = _px_avg(left, top_left)
                    elif mode == 7:
                        p = _px_avg(left, top)
                    elif mode == 8:
                        p = _px_avg(top_left, top)
                    elif mode == 9:
                        p = _px_avg(top, top_right)
                    elif mode == 10:
                        p = _px_avg(_px_avg(left, top_left), _px_avg(top, top_right))
                    elif mode == 11:
                        p = _select(left, top, top_left)
                    elif mode == 12:
                        p = _clamp_add_sub_full(left, top, top_left)
                    elif mode == 13:
                        p = _clamp_add_sub_half(_px_avg(left, top), top_left)
                    else:
                        p = 0xFF000000
                    out[k] = _px_add(out[k], p)
        else:
            bits = t["width_bits"]
            packed_width = -(-w // (1 << bits))
            table = t["table"]
            size = len(table)
            per_pixel = 8 >> bits
            mask = (1 << per_pixel) - 1
            out = [0] * (w * height)
            for y in range(height):
                for x in range(w):
                    packed = (pixels[y * packed_width + ((x >> bits) if bits else x)] >> 8) & 0xFF
                    index = ((packed >> (per_pixel * (x & ((1 << bits) - 1)))) & mask) if bits else packed
                    out[y * w + x] = table[index] if index < size else 0
            pixels = out
    rgba = bytearray(width * height * 4)
    for k in range(width * height):
        p = pixels[k]
        rgba[k * 4:k * 4 + 4] = bytes(((p >> 16) & 0xFF, (p >> 8) & 0xFF, p & 0xFF, p >> 24))
    return width, height, bytes(rgba), alpha_hint == 1


def decode_image(raw, ctx, limits=DEFAULT_LIMITS):
    """Sniffs the format from the bytes (never from the file name or media type) and decodes to RGBA: (w, h, rgba, alpha, format)."""
    _too_large(raw, ctx, limits)
    if raw[:8] == _SIGNATURE:
        return decode_png(raw, ctx, limits) + ("png",)
    if raw[:3] == b"\xff\xd8\xff":
        return decode_jpeg(raw, ctx, limits) + ("jpeg",)
    if raw[:4] == b"GIF8" and len(raw) >= 6:
        return decode_gif(raw, ctx, limits) + ("gif",)
    if len(raw) >= 12 and raw[:4] == b"RIFF" and raw[8:12] == b"WEBP":
        return decode_webp(raw, ctx, limits) + ("webp",)
    raise ctx.reject("NOT_AN_IMAGE", "not a PNG, JPEG, GIF or WebP image")


# --------------------------------------------------------------------------------------------------------------------
# PDF: page count and text. Not rendering. Objects are found by scanning for `N G obj` (a broken cross-reference table does not
# matter, the last definition of an object wins), object streams and Flate/ASCIIHex streams are read, every size is bounded.
# Encrypted files are refused. Text: Tj, TJ, ', " with the font's /ToUnicode CMap, or Latin-1/Windows-1252 for single-byte fonts
# without one; a composite font without /ToUnicode yields no text for its strings. Line breaks follow Td/TD/T*/Tm/'/".
# --------------------------------------------------------------------------------------------------------------------
class _Name:
    __slots__ = ("v",)

    def __init__(self, v):
        self.v = v


class _Str:
    __slots__ = ("v",)

    def __init__(self, v):
        self.v = v


class _Ref:
    __slots__ = ("n",)

    def __init__(self, n):
        self.n = n


class _Op:
    __slots__ = ("op",)

    def __init__(self, op):
        self.op = op


_WHITESPACE = frozenset((0, 9, 10, 12, 13, 32))
_DELIMITERS = frozenset((0x28, 0x29, 0x3C, 0x3E, 0x5B, 0x5D, 0x7B, 0x7D, 0x2F, 0x25))
_HEX = frozenset(b"0123456789abcdefABCDEF")
_CP1252 = {0x80: 0x20AC, 0x82: 0x201A, 0x83: 0x192, 0x84: 0x201E, 0x85: 0x2026, 0x86: 0x2020, 0x87: 0x2021, 0x88: 0x2C6, 0x89: 0x2030, 0x8A: 0x160, 0x8B: 0x2039, 0x8C: 0x152, 0x8E: 0x17D, 0x91: 0x2018, 0x92: 0x2019, 0x93: 0x201C, 0x94: 0x201D, 0x95: 0x2022, 0x96: 0x2013, 0x97: 0x2014, 0x98: 0x2DC, 0x99: 0x2122, 0x9A: 0x161, 0x9B: 0x203A, 0x9C: 0x153, 0x9E: 0x17E, 0x9F: 0x178}
_NUMBER = re.compile(rb"^[+-]?([0-9]+\.?[0-9]*|\.[0-9]+)$")
_OBJECT = re.compile(rb"(?<![0-9])([0-9]{1,10})[ \t\r\n\f\0]+([0-9]{1,5})[ \t\r\n\f\0]+obj(?![a-zA-Z0-9])")
_ENDSTREAM = re.compile(rb"^[\r\n \t]*endstream")
_INLINE_EI = re.compile(rb"[ \t\r\n\f\0]EI([ \t\r\n\f\0]|$)")


class _PdfParser:
    def __init__(self, data, fail):
        self.b = data
        self.fail = fail
        self.pos = 0

    def skip(self):
        b = self.b
        n = len(b)
        while True:
            while self.pos < n and b[self.pos] in _WHITESPACE:
                self.pos += 1
            if self.pos < n and b[self.pos] == 0x25:
                while self.pos < n and b[self.pos] != 10 and b[self.pos] != 13:
                    self.pos += 1
            else:
                return

    def next(self, depth=0):
        """One value, an `_Op` for a keyword or operator, or None at the end."""
        if depth > 40:
            raise self.fail("nesting too deep")
        self.skip()
        b = self.b
        n = len(b)
        if self.pos >= n:
            return None
        c = b[self.pos]
        if c == 0x2F:
            self.pos += 1
            v = []
            while self.pos < n and b[self.pos] not in _WHITESPACE and b[self.pos] not in _DELIMITERS:
                ch = b[self.pos]
                self.pos += 1
                if ch == 0x23 and self.pos + 1 < n and b[self.pos] in _HEX and b[self.pos + 1] in _HEX:
                    ch = int(b[self.pos:self.pos + 2], 16)
                    self.pos += 2
                v.append(chr(ch))
            return _Name("".join(v))
        if c == 0x28:
            return self.literal()
        if c == 0x3C and self.pos + 1 < n and b[self.pos + 1] == 0x3C:
            self.pos += 2
            d = {}
            while True:
                self.skip()
                if self.pos >= n:
                    raise self.fail("unterminated dictionary")
                if b[self.pos] == 0x3E and self.pos + 1 < n and b[self.pos + 1] == 0x3E:
                    self.pos += 2
                    return d
                key = self.next(depth + 1)
                if not isinstance(key, _Name):
                    raise self.fail("dictionary key")
                value = self.next(depth + 1)
                if value is None or isinstance(value, _Op):
                    raise self.fail("dictionary value")
                d[key.v] = self.maybe_ref(value)
        if c == 0x3C:
            self.pos += 1
            hex_digits = []
            while self.pos < n and b[self.pos] != 0x3E:
                ch = b[self.pos]
                self.pos += 1
                if ch in _HEX:
                    hex_digits.append(chr(ch))
            if self.pos >= n:
                raise self.fail("unterminated hex string")
            self.pos += 1
            h = "".join(hex_digits)
            if len(h) % 2:
                h += "0"
            return _Str("".join(chr(int(h[i:i + 2], 16)) for i in range(0, len(h), 2)))
        if c == 0x5B:
            self.pos += 1
            items = []
            while True:
                self.skip()
                if self.pos >= n:
                    raise self.fail("unterminated array")
                if b[self.pos] == 0x5D:
                    self.pos += 1
                    return items
                value = self.next(depth + 1)
                if value is None or isinstance(value, _Op):
                    raise self.fail("array element")
                items.append(self.maybe_ref(value))
                if len(items) > 1_000_000:
                    raise self.fail("array too long")
        if c in (0x5D, 0x3E, 0x29, 0x7B, 0x7D):
            self.pos += 1
            return _Op(chr(c))
        start = self.pos
        while self.pos < n and b[self.pos] not in _WHITESPACE and b[self.pos] not in _DELIMITERS:
            self.pos += 1
        word = bytes(b[start:self.pos])
        if _NUMBER.match(word):
            value = float(word)
            return int(value) if value.is_integer() else value
        if word == b"true":
            return True
        if word == b"false":
            return False
        if word == b"null":
            return _NULL
        return _Op(word.decode("latin1"))

    def maybe_ref(self, value):
        if isinstance(value, bool) or not isinstance(value, int) or value < 0:
            return value
        save = self.pos
        self.skip()
        b = self.b
        n = len(b)
        g_start = self.pos
        while self.pos < n and 0x30 <= b[self.pos] <= 0x39:
            self.pos += 1
        if self.pos > g_start and self.pos - g_start <= 5:
            self.skip()
            if self.pos < n and b[self.pos] == 0x52 and (self.pos + 1 >= n or b[self.pos + 1] in _WHITESPACE or b[self.pos + 1] in _DELIMITERS):
                self.pos += 1
                return _Ref(value)
        self.pos = save
        return value

    def literal(self):
        b = self.b
        n = len(b)
        self.pos += 1
        depth = 1
        v = []
        while self.pos < n:
            ch = b[self.pos]
            self.pos += 1
            if ch == 0x5C:
                if self.pos >= n:
                    break
                e = b[self.pos]
                self.pos += 1
                if 0x30 <= e <= 0x37:
                    o = e - 0x30
                    for _ in range(2):
                        if self.pos < n and 0x30 <= b[self.pos] <= 0x37:
                            o = o * 8 + b[self.pos] - 0x30
                            self.pos += 1
                        else:
                            break
                    v.append(chr(o & 0xFF))
                elif e == 0x6E:
                    v.append("\n")
                elif e == 0x72:
                    v.append("\r")
                elif e == 0x74:
                    v.append("\t")
                elif e == 0x62:
                    v.append("\b")
                elif e == 0x66:
                    v.append("\f")
                elif e == 13:
                    if self.pos < n and b[self.pos] == 10:
                        self.pos += 1
                elif e == 10:
                    pass
                else:
                    v.append(chr(e))
            elif ch == 0x28:
                depth += 1
                v.append("(")
            elif ch == 0x29:
                depth -= 1
                if depth == 0:
                    return _Str("".join(v))
                v.append(")")
            else:
                v.append(chr(ch))
        raise self.fail("unterminated string")


class _Null:
    pass


_NULL = _Null()


def _inflate_bounded(raw, cap, ctx):
    try:
        inflater = zlib.decompressobj()
        out = inflater.decompress(raw, cap + 1)
    except zlib.error:
        return None
    if len(out) > cap or inflater.unconsumed_tail:
        raise ctx.reject("PDF_TOO_LARGE", "a stream inflates beyond the limit")
    if not inflater.eof:
        return None
    return out


class _PdfDocument:
    def __init__(self, raw, ctx, limits):
        self.bytes = raw
        self.ctx = ctx
        self.limits = limits
        self.text = raw.decode("latin1")
        self.offsets = {}
        self.cache = {}
        self.compressed = {}
        self.inflated = 0
        self.unreadable = 0

        def fail(why):
            return ctx.reject("CORRUPT_PDF", why)

        self.fail = fail
        count = 0
        for m in _OBJECT.finditer(raw):
            count += 1
            if count > limits["max_pdf_objects"]:
                raise ctx.reject("PDF_TOO_LARGE", "too many objects")
            self.offsets[int(m.group(1))] = m.end()
        if count == 0:
            raise fail("no objects")
        if self.has_encrypt():
            raise ctx.reject("UNSUPPORTED_PDF", "encrypted PDF is not supported")
        self.index_object_streams()

    def has_encrypt(self):
        for offset in self.offsets.values():
            peek = self.text[offset:offset + 300]
            if "/XRef" in peek and re.search(r"/Encrypt(?![A-Za-z0-9_])", peek):
                return True
        t = self.text.rfind("trailer")
        return t >= 0 and re.search(r"/Encrypt(?![A-Za-z0-9_])", self.text[t:t + 2048]) is not None

    def parse_at(self, offset):
        parser = _PdfParser(self.bytes, self.fail)
        parser.pos = offset
        value = parser.next()
        if value is None or isinstance(value, _Op):
            raise self.fail("object")
        stream = None
        if isinstance(value, dict):
            parser.skip()
            if self.text.startswith("stream", parser.pos):
                start = parser.pos + 6
                b = self.bytes
                if start + 1 < len(b) and b[start] == 13 and b[start + 1] == 10:
                    start += 2
                elif start < len(b) and b[start] in (10, 13):
                    start += 1
                length = value.get("Length")
                if isinstance(length, _Ref):
                    length = self.resolve(length)
                end = -1
                if isinstance(length, int) and not isinstance(length, bool) and length >= 0 and start + length <= len(b) and _ENDSTREAM.match(b[start + length:start + length + 16]):
                    end = start + length
                else:
                    at = self.text.find("endstream", start)
                    if at >= 0:
                        end = at
                        if end > 0 and b[end - 1] == 10:
                            end -= 1
                        if end > 0 and b[end - 1] == 13:
                            end -= 1
                if end < 0:
                    raise self.fail("unterminated stream")
                if end - start > self.limits["max_pdf_stream_bytes"]:
                    raise self.ctx.reject("PDF_TOO_LARGE", "a stream is larger than the limit")
                stream = b[start:end]
        return (value, stream)

    def stream_data(self, obj):
        """The decoded data of a stream object, or None when its filter is not supported or its data is damaged."""
        if obj is None or obj[1] is None:
            return None
        filters = self.resolve(obj[0].get("Filter"))
        if filters is None or isinstance(filters, _Null):
            filters = []
        elif isinstance(filters, list):
            filters = [self.resolve(f) for f in filters]
        else:
            filters = [filters]
        data = obj[1]
        for f in filters:
            name = f.v if isinstance(f, _Name) else ""
            if name in ("FlateDecode", "Fl"):
                budget = self.limits["max_pdf_inflated_bytes"] - self.inflated
                if budget <= 0:
                    raise self.ctx.reject("PDF_TOO_LARGE", "the streams inflate beyond the limit")
                out = _inflate_bounded(data, min(self.limits["max_pdf_stream_bytes"], budget), self.ctx)
                if out is None:
                    self.unreadable += 1
                    return None
                self.inflated += len(out)
                data = out
            elif name in ("ASCIIHexDecode", "AHx"):
                digits = "".join(ch for ch in data.decode("latin1").split(">")[0] if ch in "0123456789abcdefABCDEF")
                if len(digits) % 2:
                    digits += "0"
                data = bytes.fromhex(digits)
            else:
                self.unreadable += 1
                return None
        return data

    def index_object_streams(self):
        for number, offset in list(self.offsets.items()):
            if "/ObjStm" not in self.text[offset:offset + 400]:
                continue
            try:
                obj = self.object(number)
            except Exception as error:
                if getattr(error, "app_code", None):
                    raise
                continue
            if obj is None or not isinstance(obj[0], dict):
                continue
            kind = self.resolve(obj[0].get("Type"))
            if not isinstance(kind, _Name) or kind.v != "ObjStm":
                continue
            n, first = self.resolve(obj[0].get("N")), self.resolve(obj[0].get("First"))
            data = self.stream_data(obj)
            if data is None or not isinstance(n, int) or not isinstance(first, int) or isinstance(n, bool) or isinstance(first, bool) or n < 0 or n > self.limits["max_pdf_objects"]:
                continue
            head = _PdfParser(data, self.fail)
            for _ in range(n):
                num, off = head.next(), head.next()
                if not isinstance(num, int) or not isinstance(off, int) or isinstance(num, bool) or isinstance(off, bool):
                    break
                if num not in self.compressed and num not in self.offsets:
                    self.compressed[num] = (data, first + off)
                if len(self.compressed) + len(self.offsets) > self.limits["max_pdf_objects"]:
                    raise self.ctx.reject("PDF_TOO_LARGE", "too many objects")

    def object(self, number):
        if number in self.cache:
            return self.cache[number]
        result = None
        if number in self.offsets:
            result = self.parse_at(self.offsets[number])
        elif number in self.compressed:
            data, at = self.compressed[number]
            parser = _PdfParser(data, self.fail)
            parser.pos = at
            value = parser.next()
            result = None if value is None or isinstance(value, _Op) else (parser.maybe_ref(value), None)
        self.cache[number] = result
        return result

    def resolve(self, value):
        for _ in range(16):
            if not isinstance(value, _Ref):
                break
            obj = self.object(value.n)
            value = obj[0] if obj else None
        return None if isinstance(value, _Ref) else value

    def catalog(self):
        root = None
        at = self.text.find("trailer")
        count = 0
        while at >= 0 and count < 1000:
            count += 1
            try:
                p = _PdfParser(self.bytes, self.fail)
                p.pos = at + 7
                d = p.next()
                if isinstance(d, dict) and isinstance(d.get("Root"), _Ref):
                    root = d["Root"]
            except Exception as error:
                if getattr(error, "app_code", None) and error.app_code != "CORRUPT_PDF":
                    raise
            at = self.text.find("trailer", at + 7)
        for number, offset in list(self.offsets.items()):
            if "/XRef" not in self.text[offset:offset + 400]:
                continue
            try:
                obj = self.object(number)
                if obj is not None and isinstance(obj[0], dict) and isinstance(obj[0].get("Root"), _Ref):
                    root = obj[0]["Root"]
            except Exception as error:
                if getattr(error, "app_code", None) and error.app_code != "CORRUPT_PDF":
                    raise
        catalog = self.resolve(root) if root is not None else None
        if not isinstance(catalog, dict):
            catalog = None
            for number in list(self.offsets):
                obj = self.object(number)
                kind = self.resolve(obj[0].get("Type")) if obj is not None and isinstance(obj[0], dict) else None
                if isinstance(kind, _Name) and kind.v == "Catalog":
                    catalog = obj[0]
        if catalog is None:
            raise self.fail("no document catalog")
        return catalog

    def pages(self):
        out = []
        seen = set()
        catalog = self.catalog()

        def walk(ref, resources, depth):
            if depth > 64:
                raise self.fail("page tree too deep")
            if isinstance(ref, _Ref):
                if ref.n in seen:
                    return
                seen.add(ref.n)
                if len(seen) > self.limits["max_pdf_objects"]:
                    raise self.ctx.reject("PDF_TOO_LARGE", "page tree too large")
            node = self.resolve(ref)
            if not isinstance(node, dict):
                return
            own = node["Resources"] if "Resources" in node else resources
            kids = self.resolve(node.get("Kids"))
            kind = self.resolve(node.get("Type"))
            if isinstance(kids, list) and not (isinstance(kind, _Name) and kind.v == "Page"):
                for kid in kids:
                    walk(kid, own, depth + 1)
                return
            if len(out) >= self.limits["max_pdf_pages"]:
                raise self.ctx.reject("PDF_TOO_LARGE", "more pages than the converter accepts")
            out.append((node, own))

        walk(catalog.get("Pages"), None, 0)
        return out


_WS = "[ \\t\\r\\n\\f\\0]"


def _units_of(hex_text):
    if len(hex_text) <= 2:
        return [int(hex_text or "0", 16)]
    padded = hex_text.ljust(-(-len(hex_text) // 4) * 4, "0")
    return [int(padded[i:i + 4], 16) for i in range(0, len(padded), 4)]


def _text_of(units):
    out = []
    i = 0
    while i < len(units):
        u = units[i]
        if 0xD800 <= u < 0xDC00 and i + 1 < len(units) and 0xDC00 <= units[i + 1] < 0xE000:
            out.append(chr(0x10000 + ((u - 0xD800) << 10) + (units[i + 1] - 0xDC00)))
            i += 1
        elif 0xD800 <= u < 0xE000:
            out.append("\ufffd")
        else:
            out.append(chr(u))
        i += 1
    return "".join(out)


def _parse_cmap(text, limits):
    mapping = {}
    width = 1
    pair = re.compile("<([0-9a-fA-F]+)>" + _WS + "*<([0-9a-fA-F]+)>")
    for section in text.split("begincodespacerange")[1:]:
        for m in pair.finditer(section.split("endcodespacerange")[0]):
            if len(m.group(1)) > 2:
                width = 2
    chars = re.compile("<([0-9a-fA-F]+)>" + _WS + "*<([0-9a-fA-F]*)>")
    for section in text.split("beginbfchar")[1:]:
        for m in chars.finditer(section.split("endbfchar")[0]):
            if len(mapping) < limits["max_pdf_objects"]:
                mapping[int(m.group(1), 16)] = _text_of(_units_of(m.group(2)))
    ranges = re.compile("<([0-9a-fA-F]+)>" + _WS + "*<([0-9a-fA-F]+)>" + _WS + r"*(<[0-9a-fA-F]*>|\[[^\]]*\])")
    for section in text.split("beginbfrange")[1:]:
        for m in ranges.finditer(section.split("endbfrange")[0]):
            lo = int(m.group(1), 16)
            hi = min(int(m.group(2), 16), lo + 65535)
            dst = m.group(3)
            if dst[0] == "[":
                items = re.findall("<([0-9a-fA-F]*)>", dst)
                c = lo
                while c <= hi and c - lo < len(items) and len(mapping) < limits["max_pdf_objects"]:
                    mapping[c] = _text_of(_units_of(items[c - lo]))
                    c += 1
            else:
                base = _units_of(dst[1:-1])
                c = lo
                while c <= hi and len(mapping) < limits["max_pdf_objects"]:
                    units = list(base)
                    units[-1] = min(units[-1] + (c - lo), 0xFFFF)
                    mapping[c] = _text_of(units)
                    c += 1
    return mapping, width


def _page_text(doc, page, budget):
    node, page_resources = page
    resources = doc.resolve(page_resources)
    fonts = doc.resolve(resources.get("Font")) if isinstance(resources, dict) else None
    font_cache = {}

    def font_for(name):
        if name in font_cache:
            return font_cache[name]
        font = {"cmap": None, "composite": False}
        d = doc.resolve(fonts.get(name)) if isinstance(fonts, dict) else None
        if isinstance(d, dict):
            subtype = doc.resolve(d.get("Subtype"))
            font["composite"] = isinstance(subtype, _Name) and subtype.v == "Type0"
            ref = d.get("ToUnicode")
            if isinstance(ref, _Ref):
                data = doc.stream_data(doc.object(ref.n))
                if data is not None:
                    font["cmap"] = _parse_cmap(data.decode("latin1"), doc.limits)
        font_cache[name] = font
        return font

    raw = node.get("Contents")
    refs = []
    if isinstance(raw, _Ref):
        target = doc.resolve(raw)
        refs = target if isinstance(target, list) else [raw]
    elif isinstance(raw, list):
        refs = raw
    chunks = []
    for entry in refs:
        if not isinstance(entry, _Ref):
            continue
        data = doc.stream_data(doc.object(entry.n))
        if data is not None:
            chunks.append(data)
    state = {"out": [], "last": "", "pending": False, "y": 0}
    font = {"cmap": None, "composite": False}

    def emit(text):
        if budget["done"] or text == "":
            return
        piece = []
        for ch in text:
            cp = ord(ch)
            if (cp < 0x20 and cp not in (10, 9)) or cp == 0x7F or cp == 0:
                continue
            piece.append(ch)
        piece = "".join(piece)
        if piece == "":
            return
        if state["pending"] and state["last"] != "" and state["last"] != "\n":
            piece = "\n" + piece
        state["pending"] = False
        for ch in piece:
            size = len(ch.encode("utf-8"))
            if budget["chars"] >= doc.limits["max_pdf_text_chars"] or budget["bytes"] + size > doc.limits["max_output_bytes"]:
                budget["done"] = True
                budget["truncated"] = True
                return
            state["out"].append(ch)
            state["last"] = ch
            budget["chars"] += 1
            budget["bytes"] += size

    def decode(s):
        out = []
        if font["cmap"] is not None:
            mapping, cwidth = font["cmap"]
            width = cwidth if font["composite"] else 1
            i = 0
            while i + width <= len(s):
                code = 0
                for k in range(width):
                    code = code * 256 + ord(s[i + k])
                t = mapping.get(code)
                if t is not None:
                    out.append(t)
                i += width
        elif not font["composite"]:
            for ch in s:
                c = ord(ch)
                out.append(chr(_CP1252.get(c, c)))
        return "".join(out)

    for data in chunks:
        parser = _PdfParser(data, doc.fail)
        stack = []
        while True:
            if budget["done"]:
                break
            try:
                token = parser.next()
            except Exception as error:
                if getattr(error, "app_code", None) == "CORRUPT_PDF":
                    break
                raise
            if token is None:
                break
            if not isinstance(token, _Op):
                stack.append(token)
                if len(stack) > 500:
                    stack.pop(0)
                continue
            op = token.op
            top = stack[-1] if stack else None
            if op == "BI":
                m = _INLINE_EI.search(data, parser.pos)
                parser.pos = len(data) if m is None else m.start() + 3
            elif op == "Tf":
                name = stack[-2] if len(stack) >= 2 else None
                if isinstance(name, _Name):
                    font = font_for(name.v)
            elif op == "Tj":
                if isinstance(top, _Str):
                    emit(decode(top.v))
            elif op == "TJ":
                if isinstance(top, list):
                    for item in top:
                        if isinstance(item, _Str):
                            emit(decode(item.v))
                        elif isinstance(item, (int, float)) and not isinstance(item, bool) and item < -250 and state["last"] not in ("", " ", "\n"):
                            emit(" ")
            elif op in ("'", '"'):
                state["pending"] = True
                if isinstance(top, _Str):
                    emit(decode(top.v))
            elif op == "T*":
                state["pending"] = True
            elif op in ("Td", "TD"):
                if isinstance(top, (int, float)) and not isinstance(top, bool) and top != 0:
                    state["pending"] = True
            elif op == "Tm":
                if isinstance(top, (int, float)) and not isinstance(top, bool):
                    if top != state["y"]:
                        state["pending"] = True
                    state["y"] = top
            stack.clear()
    return "".join(state["out"])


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


def _open_pdf(raw, ctx, limits):
    if len(raw) > limits["max_input_bytes"]:
        raise ctx.reject("INPUT_TOO_LARGE", "input is larger than the converter accepts")
    if len(raw) < 16 or raw[:1024].find(b"%PDF-") < 0:
        raise ctx.reject("NOT_A_PDF", "not a PDF")
    return _PdfDocument(raw, ctx, limits)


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
        width, height, pixels, alpha, fmt = decode_image(await self._read(ctx, file_id), ctx, self._limits)
        small_w, small_h, small = resize(width, height, pixels, max_side)
        png = encode_png(small_w, small_h, small, alpha)
        if len(png) > self._limits["max_output_bytes"]:
            raise ctx.reject("OUTPUT_TOO_LARGE", "the thumbnail does not fit the output limit; use a smaller maxSide")
        file = await self._store(ctx, name, "image/png", png, key)
        return {"fileId": file["id"], "width": small_w, "height": small_h, "sourceWidth": width, "sourceHeight": height, "sourceFormat": fmt, "bytes": len(png)}

    async def pdf_info(self, ctx, file_id):
        doc = _open_pdf(await self._read(ctx, file_id), ctx, self._limits)
        return {"pages": len(doc.pages())}

    async def extract_pdf_text(self, ctx, file_id, name="extracted.txt", key="pdf-text-v1", max_pages=50):
        if not isinstance(max_pages, int) or isinstance(max_pages, bool) or max_pages < 1 or max_pages > self._limits["max_pdf_pages"]:
            raise ctx.reject("BAD_OPTION", "maxPages is out of range")
        doc = _open_pdf(await self._read(ctx, file_id), ctx, self._limits)
        pages = doc.pages()
        budget = {"chars": 0, "bytes": 0, "done": False, "truncated": False}
        parts = []
        extracted = 0
        for page in pages[:max_pages]:
            if budget["done"]:
                break
            parts.append(_page_text(doc, page, budget))
            extracted += 1
        if len(pages) > max_pages:
            budget["truncated"] = True
        text = "\n\n".join(parts)
        data = text.encode("utf-8")
        file = await self._store(ctx, name, "text/plain", data, key)
        return {"fileId": file["id"], "pages": len(pages), "extractedPages": extracted, "chars": len(text), "bytes": len(data), "truncated": budget["truncated"], "unreadableStreams": doc.unreadable}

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
