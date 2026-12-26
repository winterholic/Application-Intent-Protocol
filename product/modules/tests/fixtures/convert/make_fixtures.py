#!/usr/bin/env python3
"""Writes the committed fixtures of the RT-06 convert tests and `expected.json`.

Everything here is produced WITHOUT the module under test:
  * JPEG and WebP inputs come from libjpeg-turbo `cjpeg` and libwebp `cwebp`; the expected pixels are what libjpeg's `djpeg` and
    libwebp's `dwebp` decode them to (their sha256 over RGBA), so a decoder that differs by one level in one pixel fails.
  * GIF inputs are written by an LZW encoder in this file; the expected pixels come from the pixel arrays it encodes (and, when
    macOS `sips` is present, are cross-checked against its decoder).
  * PDF inputs are assembled byte by byte by the writer below; the expected page count and text are known by construction.
Run from this directory: `python3 make_fixtures.py` (needs cjpeg, djpeg, cwebp, dwebp; the GIF and PDF parts need nothing).
"""
import hashlib, json, math, os, random, re, shutil, struct, subprocess, sys, tempfile, zlib

HERE = os.path.dirname(os.path.abspath(__file__))
expected = {}


def sha(rgba):
    return hashlib.sha256(rgba).hexdigest()


# ---------------------------------------------------------------------------------------------------- JPEG and WebP
def scene(w, h, alpha=False, seed=7):
    random.seed(seed)
    px = []
    for y in range(h):
        for x in range(w):
            r, g, b = int(255 * x / max(1, w - 1)), int(255 * y / max(1, h - 1)), int(128 + 100 * math.sin(x / 5.0) * math.cos(y / 7.0))
            if (x - w // 2) ** 2 + (y - h // 2) ** 2 < (min(w, h) // 3) ** 2:
                r, g, b = 220, 40, 40
            if (x // 6 + y // 6) % 2 == 0 and x > w * 2 // 3:
                r, g, b = 10, 10, 10
            if y == h // 4:
                r, g, b = 255, 255, 255
            n = random.randint(-6, 6)
            a = 255 if not alpha else ((255 if (x + y) % 11 else 0) if x < w // 2 else int(255 * y / h))
            px.append((max(0, min(255, r + n)), max(0, min(255, g + n)), max(0, min(255, b + n)), a))
    return px


def write_pnm(path, w, h, px, gray=False):
    with open(path, "wb") as f:
        if gray:
            f.write(b"P5\n%d %d\n255\n" % (w, h)); f.write(bytes((p[0] * 3 + p[1] * 6 + p[2]) // 10 for p in px))
        else:
            f.write(b"P6\n%d %d\n255\n" % (w, h)); f.write(bytes(c for p in px for c in p[:3]))


def write_pam(path, w, h, px):
    with open(path, "wb") as f:
        f.write(b"P7\nWIDTH %d\nHEIGHT %d\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n" % (w, h)); f.write(bytes(c for p in px for c in p))


def read_pnm_rgba(path):
    buf = open(path, "rb").read()
    m = re.match(rb"(P[56])\s+(\d+)\s+(\d+)\s+255\s", buf)
    off, w, h, ch = m.end(), int(m.group(2)), int(m.group(3)), 3 if m.group(1) == b"P6" else 1
    out = bytearray()
    for i in range(w * h):
        for c in range(3):
            out.append(buf[off + i * ch + (c if ch == 3 else 0)])
        out.append(255)
    return w, h, bytes(out)


def tools_present():
    return all(shutil.which(t) for t in ("cjpeg", "djpeg", "cwebp", "dwebp"))


def make_jpeg_and_webp():
    tmp = tempfile.mkdtemp(prefix="aip-conv-fx-")
    for w, h in ((37, 29), (64, 48)):
        px = scene(w, h)
        write_pnm(f"{tmp}/s{w}.ppm", w, h, px)
        write_pnm(f"{tmp}/s{w}.pgm", w, h, px, gray=True)
        write_pam(f"{tmp}/a{w}.pam", w, h, scene(w, h, alpha=True))
    jpegs = [
        ("jpeg-37-444", 37, "-quality 85 -sample 1x1"), ("jpeg-37-420", 37, "-quality 80 -sample 2x2"), ("jpeg-37-422", 37, "-quality 80 -sample 2x1"),
        ("jpeg-37-440", 37, "-quality 80 -sample 1x2"), ("jpeg-37-411", 37, "-quality 80 -optimize -sample 4x1"),
        ("jpeg-37-prog420", 37, "-quality 75 -progressive -sample 2x2"), ("jpeg-37-prog444", 37, "-quality 90 -progressive -sample 1x1"),
        ("jpeg-37-restart", 37, "-quality 80 -restart 3"), ("jpeg-64-prog420", 64, "-quality 75 -progressive -sample 2x2 -restart 5"),
        ("jpeg-37-gray", 37, "-quality 80 -grayscale"), ("jpeg-64-progray", 64, "-quality 70 -progressive -grayscale"),
    ]
    for name, size, flags in jpegs:
        src = f"{tmp}/s{size}.pgm" if "grayscale" in flags else f"{tmp}/s{size}.ppm"
        subprocess.run(["cjpeg", *flags.split(), "-outfile", f"{HERE}/{name}.jpg", src], check=True)
        subprocess.run(["djpeg", "-ppm", "-outfile", f"{tmp}/ref.out", f"{HERE}/{name}.jpg"], check=True)
        w, h, rgba = read_pnm_rgba(f"{tmp}/ref.out")
        expected[name + ".jpg"] = {"width": w, "height": h, "alpha": False, "format": "jpeg", "rgbaSha256": sha(rgba)}
    # incompressible content: a 115 KB JPEG whose PNG thumbnail cannot fit the 1 MiB managed-file limit (OUTPUT_TOO_LARGE)
    random.seed(1)
    write_pnm(f"{tmp}/noise.ppm", 640, 640, [(random.randrange(256), random.randrange(256), random.randrange(256), 255) for _ in range(640 * 640)])
    subprocess.run(["cjpeg", "-quality", "30", "-outfile", f"{HERE}/jpeg-noise-640.jpg", f"{tmp}/noise.ppm"], check=True)
    subprocess.run(["djpeg", "-ppm", "-outfile", f"{tmp}/ref.out", f"{HERE}/jpeg-noise-640.jpg"], check=True)
    w, h, rgba = read_pnm_rgba(f"{tmp}/ref.out")
    expected["jpeg-noise-640.jpg"] = {"width": w, "height": h, "alpha": False, "format": "jpeg", "rgbaSha256": sha(rgba), "outputTooLarge": True}
    # the same pixels with an EXIF APP1 (location-like text) in front: the thumbnail must not carry it
    data = open(f"{HERE}/jpeg-37-420.jpg", "rb").read()
    app1 = b"Exif\0\0secret-location 37.5665N 126.9780E"
    open(f"{HERE}/jpeg-37-exif.jpg", "wb").write(data[:2] + b"\xff\xe1" + struct.pack(">H", len(app1) + 2) + app1 + data[2:])
    expected["jpeg-37-exif.jpg"] = dict(expected["jpeg-37-420.jpg"])
    webps = [
        ("webp-37-alpha", f"{tmp}/a37.pam", "-lossless -z 9 -exact", True), ("webp-64-lossless", f"{tmp}/s64.ppm", "-lossless -z 9", False),
        ("webp-64-near", f"{tmp}/s64.ppm", "-lossless -z 9 -near_lossless 40", False),
    ]
    random.seed(3)
    for n, (w, h) in ((2, (40, 30)), (4, (33, 21)), (13, (50, 20)), (40, (30, 30))):
        pal = [(random.randint(0, 255), random.randint(0, 255), random.randint(0, 255)) for _ in range(n)]
        px = [pal[((x // 3) + (y // 2) + ((x * y) % 3 == 0)) % n] for y in range(h) for x in range(w)]
        write_pnm(f"{tmp}/pal{n}.ppm", w, h, [p + (255,) for p in px])
        webps.append((f"webp-palette-{n}", f"{tmp}/pal{n}.ppm", "-lossless -z 9", False))
    for name, src, flags, alpha in webps:
        subprocess.run(["cwebp", *flags.split(), "-quiet", src, "-o", f"{HERE}/{name}.webp"], check=True, stderr=subprocess.DEVNULL)
        subprocess.run(["dwebp", "-pam", f"{HERE}/{name}.webp", "-o", f"{tmp}/ref.pam"], check=True, stderr=subprocess.DEVNULL)
        pam = open(f"{tmp}/ref.pam", "rb").read()
        head = pam[:pam.index(b"ENDHDR\n")]
        w, h = int(re.search(rb"WIDTH (\d+)", head).group(1)), int(re.search(rb"HEIGHT (\d+)", head).group(1))
        expected[name + ".webp"] = {"width": w, "height": h, "alpha": alpha, "format": "webp", "rgbaSha256": sha(pam[pam.index(b"ENDHDR\n") + 7:])}
    subprocess.run(["cwebp", "-q", "80", "-quiet", f"{tmp}/s64.ppm", "-o", f"{HERE}/webp-lossy.webp"], check=True, stderr=subprocess.DEVNULL)
    shutil.rmtree(tmp)


# ---------------------------------------------------------------------------------------------------- GIF
def lzw(indices, min_code):
    clear, eoi = 1 << min_code, (1 << min_code) + 1
    bits, nbits, out = 0, 0, bytearray()

    def emit(code, size):
        nonlocal bits, nbits
        bits |= code << nbits
        nbits += size
        while nbits >= 8:
            out.append(bits & 255); bits >>= 8; nbits -= 8

    size, nxt, table = min_code + 1, eoi + 1, {}
    emit(clear, size)
    w = indices[0]
    for k in indices[1:]:
        if (w, k) in table:
            w = table[(w, k)]
            continue
        emit(w, size)
        table[(w, k)] = nxt
        nxt += 1
        if nxt > (1 << size) and size < 12:
            size += 1
        if nxt == 4095:
            emit(clear, size)
            size, nxt, table = min_code + 1, eoi + 1, {}
        w = k
    emit(w, size)
    nxt += 1
    if nxt > (1 << size) and size < 12:
        size += 1
    emit(eoi, size)
    if nbits:
        out.append(bits & 255)
    return bytes(out)


def sub_blocks(data):
    out = bytearray()
    for i in range(0, len(data), 255):
        chunk = data[i:i + 255]
        out.append(len(chunk)); out += chunk
    return bytes(out) + b"\0"


def gif_bytes(screen, frames, palette, animated_extra=False):
    sw, sh = screen
    pal_bits = max(1, math.ceil(math.log2(max(2, len(palette)))))
    padded = palette + [(0, 0, 0)] * ((1 << pal_bits) - len(palette))
    out = bytearray(b"GIF89a" + struct.pack("<HHBBB", sw, sh, 0x80 | 0x70 | (pal_bits - 1), 0, 0))
    out += bytes(c for p in padded for c in p)
    for f in frames:
        if f.get("transparent") is not None or animated_extra:
            out += b"\x21\xf9\x04" + bytes([1 if f.get("transparent") is not None else 0]) + struct.pack("<H", 10) + bytes([f.get("transparent") or 0]) + b"\0"
        fw, fh = f["size"]
        local = f.get("local_palette")
        packed = (0x40 if f.get("interlace") else 0) | (0x80 | (max(1, math.ceil(math.log2(max(2, len(local))))) - 1) if local else 0)
        out += b"\x2c" + struct.pack("<HHHHB", f["left"], f["top"], fw, fh, packed)
        pal = palette
        if local:
            lb = max(1, math.ceil(math.log2(max(2, len(local)))))
            out += bytes(c for p in (local + [(0, 0, 0)] * ((1 << lb) - len(local))) for c in p)
            pal = local
        rows = list(range(fh))
        if f.get("interlace"):
            rows = [y for s, st in ((0, 8), (4, 8), (2, 4), (1, 2)) for y in range(s, fh, st)]
        stream = [f["indices"][y * fw + x] for y in rows for x in range(fw)]
        min_code = max(2, math.ceil(math.log2(max(2, len(pal)))))
        out += bytes([min_code]) + sub_blocks(lzw(stream, min_code))
    out += b"\x3b"
    return bytes(out)


def gif_expected(screen, frame, palette):
    sw, sh = screen
    rgba = bytearray(sw * sh * 4)
    pal = frame.get("local_palette") or palette
    fw, fh = frame["size"]
    alpha = (sw, sh) != (fw, fh)
    for y in range(fh):
        for x in range(fw):
            v = frame["indices"][y * fw + x]
            d = ((frame["top"] + y) * sw + frame["left"] + x) * 4
            if v == frame.get("transparent"):
                alpha = True
                continue
            rgba[d:d + 4] = bytes(pal[v]) + b"\xff"
    return bytes(rgba), alpha


def make_gifs():
    random.seed(5)
    palette = [(i * 16 % 256, (i * 40 + 30) % 256, (i * 90 + 10) % 256) for i in range(16)]
    cases = {}
    w, h = 30, 20
    cases["gif-basic"] = ((w, h), [dict(left=0, top=0, size=(w, h), indices=[(x // 3 + y // 2) % 16 for y in range(h) for x in range(w)])], palette)
    w, h = 23, 17
    cases["gif-interlaced"] = ((w, h), [dict(left=0, top=0, size=(w, h), interlace=True, indices=[(x * 3 + y * 5) % 16 for y in range(h) for x in range(w)])], palette)
    local = [(250, 10, 10), (10, 250, 10), (10, 10, 250), (250, 250, 10), (0, 0, 0)]
    cases["gif-transparent-offset"] = ((20, 14), [dict(left=3, top=2, size=(9, 7), local_palette=local, transparent=4, indices=[(x + y) % 5 for y in range(7) for x in range(9)])], palette)
    cases["gif-animated"] = ((16, 16), [
        dict(left=0, top=0, size=(16, 16), indices=[(x + y) % 16 for y in range(16) for x in range(16)]),
        dict(left=0, top=0, size=(16, 16), indices=[(x * y) % 16 for y in range(16) for x in range(16)]),
    ], palette)
    w, h = 100, 80
    cases["gif-large-codes"] = ((w, h), [dict(left=0, top=0, size=(w, h), indices=[random.randint(0, 15) if (x * y) % 7 else (x + y) % 16 for y in range(h) for x in range(w)])], palette)
    for name, (screen, frames, pal) in cases.items():
        data = gif_bytes(screen, frames, pal, animated_extra=name == "gif-animated")
        open(f"{HERE}/{name}.gif", "wb").write(data)
        rgba, alpha = gif_expected(screen, frames[0], pal)
        expected[name + ".gif"] = {"width": screen[0], "height": screen[1], "alpha": alpha, "format": "gif", "rgbaSha256": sha(rgba)}
        if shutil.which("sips"):
            tmp = tempfile.mkdtemp(prefix="aip-conv-sips-")
            subprocess.run(["sips", "-s", "format", "png", f"{HERE}/{name}.gif", "--out", f"{tmp}/o.png"], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            raw = open(f"{tmp}/o.png", "rb").read()
            off, idat, hdr = 8, b"", None
            while off < len(raw):
                n = struct.unpack(">I", raw[off:off + 4])[0]; kind = raw[off + 4:off + 8]; body = raw[off + 8:off + 8 + n]
                if kind == b"IHDR": hdr = struct.unpack(">IIBB", body[:10])
                if kind == b"IDAT": idat += body
                off += 12 + n
            channels = {2: 3, 6: 4, 0: 1, 4: 2}.get(hdr[3])
            assert channels in (3, 4) and hdr[2] == 8, (name, hdr)
            scan = zlib.decompress(idat); stride = hdr[0] * channels
            rows = []
            prev = bytearray(stride)
            for y in range(hdr[1]):
                f = scan[y * (stride + 1)]; line = bytearray(scan[y * (stride + 1) + 1:(y + 1) * (stride + 1)])
                for i in range(stride):
                    l = line[i - channels] if i >= channels else 0; u = prev[i]; ul = prev[i - channels] if i >= channels else 0
                    p = [0, l, u, (l + u) >> 1, l if abs(u - ul) <= abs(l - ul) and abs(u - ul) <= abs(l + u - 2 * ul) else u if abs(l - ul) <= abs(l + u - 2 * ul) else ul][f]
                    line[i] = (line[i] + p) & 255
                rows.append(bytes(line)); prev = line
            got = bytearray()
            for row in rows:
                for x in range(hdr[0]):
                    px = row[x * channels:(x + 1) * channels]
                    got += bytes(px[:3]) + (bytes([px[3]]) if channels == 4 else b"\xff")
            # sips premultiplies / drops colour under alpha 0: compare opaque pixels only
            ok = all(got[i + 3] == rgba[i + 3] and (rgba[i + 3] == 0 or got[i:i + 3] == rgba[i:i + 3]) for i in range(0, len(rgba), 4))
            print("sips cross-check", name, "OK" if ok else "MISMATCH")
            assert ok, name
            shutil.rmtree(tmp)


# ---------------------------------------------------------------------------------------------------- PDF
def pdf_file(objects, trailer, header=b"%PDF-1.4\n", xref=True, startxref_ok=True):
    """objects: {number: bytes of the object body (without `N 0 obj` / `endobj`)}."""
    out = bytearray(header)
    offsets = {}
    for number in sorted(objects):
        offsets[number] = len(out)
        out += b"%d 0 obj\n" % number + objects[number] + b"\nendobj\n"
    start = len(out)
    size = max(objects) + 1
    if xref:
        out += b"xref\n0 %d\n0000000000 65535 f \n" % size
        for number in range(1, size):
            out += (b"%010d 00000 n \n" % offsets[number]) if number in offsets else b"0000000000 65535 f \n"
    out += b"trailer\n<< /Size %d %s >>\nstartxref\n%d\n%%%%EOF\n" % (size, trailer, start if startxref_ok else 7)
    return bytes(out)


def stream_obj(data, extra=b"", compress=False):
    if compress:
        data = zlib.compress(data)
        extra += b" /Filter /FlateDecode"
    return b"<< /Length %d%s >>\nstream\n" % (len(data), extra) + data + b"\nendstream"


def make_pdfs():
    font = b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
    c1 = b"BT /F1 12 Tf 72 720 Td (Hello PDF world) Tj 0 -14 Td (Second line with \\(parens\\) and caf\\351) Tj ET\n% a comment (not text) Tj\n"
    c2 = b"BT /F1 12 Tf 72 700 Td [(Wor) -20 (ld) -400 (spaced)] TJ T* (next) Tj ET\n"
    simple = pdf_file({
        1: b"<< /Type /Catalog /Pages 2 0 R >>", 2: b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>",
        3: b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 6 0 R >>",
        4: b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 7 0 R >>",
        5: font, 6: stream_obj(c1), 7: stream_obj(c2, compress=True)}, b"/Root 1 0 R")
    open(f"{HERE}/pdf-text.pdf", "wb").write(simple)
    expected["pdf-text.pdf"] = {"pages": 2, "text": "Hello PDF world\nSecond line with (parens) and caf\u00e9\n\nWorld spaced\nnext"}
    # a damaged cross-reference table and startxref: objects are still found
    broken = simple.replace(b"startxref\n", b"startxref\n9", 1).replace(b"0000000015 00000 n", b"0000009999 00000 n")
    open(f"{HERE}/pdf-broken-xref.pdf", "wb").write(broken)
    expected["pdf-broken-xref.pdf"] = dict(expected["pdf-text.pdf"])
    cmap = b"""/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapName /Adobe-Identity-UCS def /CMapType 2 def
1 begincodespacerange <0000> <FFFF> endcodespacerange
2 beginbfchar <0001> <D55C> <0002> <AE00> endbfchar
1 beginbfrange <0003> <0005> <0041> endbfrange
1 beginbfchar <0006> <D83DDE00> endbfchar
endcmap CMapName currentdict /CMap defineresource pop end end"""
    uni = pdf_file({
        1: b"<< /Type /Catalog /Pages 2 0 R >>", 2: b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        3: b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 4 0 R >> >> /Contents 7 0 R >>",
        4: b"<< /Type /Font /Subtype /Type0 /BaseFont /Fixture /Encoding /Identity-H /DescendantFonts [5 0 R] /ToUnicode 6 0 R >>",
        5: b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /Fixture /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> >>",
        6: stream_obj(cmap, compress=True), 7: stream_obj(b"BT /F1 12 Tf 10 100 Td <0001000200030004> Tj <0006> Tj ET", compress=True)}, b"/Root 1 0 R")
    open(f"{HERE}/pdf-tounicode.pdf", "wb").write(uni)
    expected["pdf-tounicode.pdf"] = {"pages": 1, "text": "\ud55c\uae00AB\U0001f600"}
    # PDF 1.5: the page tree, page and font live in an object stream, the cross-reference is a stream (no `trailer` keyword)
    inner = [(1, b"<< /Type /Catalog /Pages 2 0 R >>"), (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"),
             (3, b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Resources << /Font << /F1 4 0 R >> >> /Contents 6 0 R >>"), (4, font)]
    index, body = b"", b""
    for number, text in inner:
        index += b"%d %d " % (number, len(body)); body += text + b"\n"
    objstm = stream_obj(index + body, b" /Type /ObjStm /N %d /First %d" % (len(inner), len(index)), compress=True)
    out = bytearray(b"%PDF-1.5\n")
    offsets = {}
    for number, data in ((5, objstm), (6, stream_obj(b"BT /F1 12 Tf 10 100 Td (Object stream text) Tj ET", compress=True))):
        offsets[number] = len(out); out += b"%d 0 obj\n" % number + data + b"\nendobj\n"
    offsets[7] = len(out)
    out += b"7 0 obj\n<< /Type /XRef /Size 8 /Root 1 0 R /W [1 2 1] /Length 0 >>\nstream\n\nendstream\nendobj\nstartxref\n%d\n%%%%EOF\n" % offsets[7]
    open(f"{HERE}/pdf-objstm.pdf", "wb").write(bytes(out))
    expected["pdf-objstm.pdf"] = {"pages": 1, "text": "Object stream text"}
    # nested page tree: resources are inherited from the root /Pages node
    def page(parent, number):
        return b"<< /Type /Page /Parent %d 0 R /MediaBox [0 0 100 100] /Contents %d 0 R >>" % (parent, number)
    tree = pdf_file({
        1: b"<< /Type /Catalog /Pages 2 0 R >>", 2: b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 3 /Resources << /Font << /F1 9 0 R >> >> >>",
        3: page(2, 5), 4: b"<< /Type /Pages /Parent 2 0 R /Kids [6 0 R 7 0 R] /Count 2 >>", 5: stream_obj(b"BT /F1 12 Tf (P1) Tj ET"),
        6: page(4, 8), 7: page(4, 10), 8: stream_obj(b"BT /F1 12 Tf (P2) Tj ET"), 9: font, 10: stream_obj(b"BT /F1 12 Tf (P3) Tj ET")}, b"/Root 1 0 R")
    open(f"{HERE}/pdf-tree.pdf", "wb").write(tree)
    expected["pdf-tree.pdf"] = {"pages": 3, "text": "P1\n\nP2\n\nP3"}
    # hostile files
    loop = pdf_file({1: b"<< /Type /Catalog /Pages 2 0 R >>", 2: b"<< /Type /Pages /Kids [2 0 R 3 0 R] /Count 99999 >>", 3: b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>", 4: stream_obj(b"BT (loop) Tj ET")}, b"/Root 1 0 R")
    open(f"{HERE}/pdf-loop.pdf", "wb").write(loop)
    expected["pdf-loop.pdf"] = {"pages": 1, "text": "loop"}
    bomb = pdf_file({1: b"<< /Type /Catalog /Pages 2 0 R >>", 2: b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
                     3: b"<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>", 4: stream_obj(bytes(60 * 1024 * 1024), compress=True)}, b"/Root 1 0 R")
    open(f"{HERE}/pdf-bomb.pdf", "wb").write(bomb)
    enc = pdf_file({1: b"<< /Type /Catalog /Pages 2 0 R >>", 2: b"<< /Type /Pages /Kids [] /Count 0 >>", 3: b"<< /Filter /Standard /V 1 /R 2 /O (x) /U (y) /P -4 >>"}, b"/Root 1 0 R /Encrypt 3 0 R")
    open(f"{HERE}/pdf-encrypted.pdf", "wb").write(enc)
    open(f"{HERE}/pdf-truncated.pdf", "wb").write(simple[:200])


if __name__ == "__main__":
    if tools_present():
        make_jpeg_and_webp()
    else:
        print("cjpeg/djpeg/cwebp/dwebp not found: JPEG and WebP fixtures are not regenerated", file=sys.stderr)
        expected.update({k: v for k, v in json.load(open(f"{HERE}/expected.json")).items() if k.endswith((".jpg", ".webp"))})
    make_gifs()
    make_pdfs()
    json.dump(dict(sorted(expected.items())), open(f"{HERE}/expected.json", "w"), indent=1, ensure_ascii=False)
    print(len(expected), "fixtures")
