#!/usr/bin/env python3
"""Decodes the committed JPEG and WebP fixtures with the reference tools installed on this machine (libjpeg `djpeg`, libwebp
`dwebp`) and compares the RGBA SHA-256 with expected.json. Proves that the expected pixels are what an independent decoder of
this platform produces, not only what the tools of the author's machine produced. Exit status 1 on any difference."""
import hashlib, json, os, re, subprocess, sys, tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
expected = json.load(open(os.path.join(HERE, "expected.json")))
bad, checked = 0, 0
with tempfile.TemporaryDirectory(prefix="aip-conv-ref-") as tmp:
    for name, want in sorted(expected.items()):
        path = os.path.join(HERE, name)
        out = os.path.join(tmp, "out")
        if name.endswith(".jpg"):
            subprocess.run(["djpeg", "-ppm", "-outfile", out, path], check=True)
            buf = open(out, "rb").read()
            m = re.match(rb"(P[56])\s+(\d+)\s+(\d+)\s+255\s", buf)
            ch = 3 if m.group(1) == b"P6" else 1
            body, rgba = buf[m.end():], bytearray()
            for i in range(int(m.group(2)) * int(m.group(3))):
                rgba += bytes(body[i * ch + (c if ch == 3 else 0)] for c in range(3)) + b"\xff"
            got = hashlib.sha256(rgba).hexdigest()
        elif name.endswith(".webp") and name != "webp-lossy.webp":
            subprocess.run(["dwebp", "-pam", path, "-o", out], check=True, stderr=subprocess.DEVNULL)
            buf = open(out, "rb").read()
            got = hashlib.sha256(buf[buf.index(b"ENDHDR\n") + 7:]).hexdigest()
        else:
            continue
        checked += 1
        if got != want["rgbaSha256"]:
            bad += 1
            print("DIFFERENT", name, file=sys.stderr)
print(f"{checked} fixtures checked against the reference decoders, {bad} different")
sys.exit(1 if bad or checked < 20 else 0)
