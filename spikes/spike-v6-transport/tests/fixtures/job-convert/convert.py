"""Dependency-free converters for the managed-job conversion tests: a PNG thumbnail (2x box filter) and a CSV summary."""
import base64
import struct
import zlib

SIGNATURE = b"\x89PNG\r\n\x1a\n"


def _chunk(kind, data):
    body = kind + data
    return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body) & 0xFFFFFFFF)


def _decode_png(raw, ctx):
    if len(raw) < 33 or raw[:8] != SIGNATURE:
        raise ctx.reject("NOT_A_PNG", "not a PNG")
    offset, header, parts = 8, None, []
    while offset + 12 <= len(raw):
        length = struct.unpack(">I", raw[offset:offset + 4])[0]
        kind, data = raw[offset + 4:offset + 8], raw[offset + 8:offset + 8 + length]
        if kind == b"IHDR":
            header = struct.unpack(">IIBBBBB", data)
        elif kind == b"IDAT":
            parts.append(data)
        elif kind == b"IEND":
            break
        offset += 12 + length
    if header is None or header[2] != 8 or header[3] != 2 or header[6] != 0:
        raise ctx.reject("UNSUPPORTED_PNG", "8-bit RGB only")
    width, height = header[0], header[1]
    if width * height > 16384:
        raise ctx.reject("IMAGE_TOO_LARGE", "pixel limit")
    inflater = zlib.decompressobj()
    scan = inflater.decompress(b"".join(parts), 1 << 20)
    stride = width * 3
    pixels = bytearray()
    for y in range(height):
        row = scan[y * (stride + 1):(y + 1) * (stride + 1)]
        if row[0] != 0:
            raise ctx.reject("UNSUPPORTED_PNG", "filter")
        pixels += row[1:]
    return width, height, bytes(pixels)


def _encode_png(width, height, pixels):
    scan = b"".join(b"\x00" + pixels[y * width * 3:(y + 1) * width * 3] for y in range(height))
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return SIGNATURE + _chunk(b"IHDR", ihdr) + _chunk(b"IDAT", zlib.compress(scan)) + _chunk(b"IEND", b"")


async def _source(ctx, file_id):
    file = await ctx.files.get("uploads", file_id)
    return base64.b64decode(file["base64"])


async def thumbnail(input, ctx):
    width, height, pixels = _decode_png(await _source(ctx, input["fileId"]), ctx)
    out_w, out_h = width >> 1, height >> 1
    out = bytearray()
    for y in range(out_h):
        for x in range(out_w):
            for c in range(3):
                def at(dx, dy):
                    return pixels[((2 * y + dy) * width + 2 * x + dx) * 3 + c]
                out.append((at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1) + 2) >> 2)
    png = _encode_png(out_w, out_h, bytes(out))
    file = await ctx.files.put("thumbnails", {"name": "thumb.png", "mediaType": "image/png", "base64": base64.b64encode(png).decode("ascii")}, "thumb-v1")
    return {"fileId": file["id"], "width": out_w, "height": out_h, "bytes": len(png)}


async def summarizeCsv(input, ctx):
    text = (await _source(ctx, input["fileId"])).decode("utf-8")
    if text.count('"') % 2 == 1:
        raise ctx.reject("MALFORMED_CSV", "unbalanced quote")
    lines = [line for line in text.replace("\r\n", "\n").split("\n") if line]
    columns = len(lines[0].split(","))
    total = 0
    for line in lines[1:]:
        cells = line.split(",")
        if len(cells) != columns:
            raise ctx.reject("MALFORMED_CSV", "ragged row")
        try:
            total += int(cells[-1])
        except ValueError:
            pass
    return {"rows": len(lines) - 1, "columns": columns, "total": total}


async def spin(input, ctx):
    await _source(ctx, input["fileId"])
    while True:
        pass


async def oversize(input, ctx):
    await _source(ctx, input["fileId"])
    big = base64.b64encode(b"\x01" * (900 * 1024)).decode("ascii")
    file = await ctx.files.put("thumbnails", {"name": "huge.bin", "mediaType": "application/octet-stream", "base64": big}, "huge-v1")
    return {"fileId": file["id"]}
