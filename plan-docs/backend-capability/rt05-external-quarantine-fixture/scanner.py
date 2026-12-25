"""Synthetic trusted image-only quarantine content adapter. Not a malware scanner."""
import hashlib
import io
import json
import resource
import struct
import sys
import warnings
import zlib

MAX_BYTES = 65536
MAX_SIDE = 64
MAX_PIXELS = 4096
MEMORY_BYTES = 256 * 1024 * 1024
CPU_SECONDS = 1
resource.setrlimit(resource.RLIMIT_AS, (MEMORY_BYTES, MEMORY_BYTES))
resource.setrlimit(resource.RLIMIT_CPU, (CPU_SECONDS, CPU_SECONDS))

from PIL import Image, UnidentifiedImageError
Image.MAX_IMAGE_PIXELS = MAX_PIXELS

class Rejected(Exception):
    pass

def require(cond, code):
    if not cond:
        raise Rejected(code)

def png_header(data):
    require(data.startswith(b"\x89PNG\r\n\x1a\n"), "BAD_SIGNATURE")
    i = 8
    chunks = []
    dimensions = None
    while i < len(data):
        require(i+12 <= len(data), "BAD_CONTAINER")
        n = int.from_bytes(data[i:i+4], "big")
        kind = data[i+4:i+8]
        end = i+12+n
        require(n <= MAX_BYTES and end <= len(data), "BAD_CONTAINER")
        body = data[i+8:i+8+n]
        crc = int.from_bytes(data[i+8+n:end], "big")
        require(zlib.crc32(kind+body) == crc, "BAD_CONTAINER")
        require(kind in (b"IHDR", b"IDAT", b"IEND"), "METADATA_OR_FORMAT_UNSUPPORTED")
        if kind == b"IHDR":
            require(not chunks and n == 13, "BAD_CONTAINER")
            w,h,bits,color,compression,filter_mode,interlace = struct.unpack(">IIBBBBB",body)
            require(bits == 8 and color in (0,2) and compression == filter_mode == interlace == 0,
                    "METADATA_OR_FORMAT_UNSUPPORTED")
            dimensions=(w,h)
        elif kind == b"IDAT":
            require(dimensions is not None and (not chunks or chunks[-1] != b"IEND"), "BAD_CONTAINER")
        else:
            require(n == 0 and b"IDAT" in chunks and end == len(data), "BAD_CONTAINER")
        chunks.append(kind)
        i=end
    require(chunks and chunks[0] == b"IHDR" and chunks[-1] == b"IEND" and dimensions is not None,"BAD_CONTAINER")
    return dimensions

def jpeg_header(data):
    require(data.startswith(b"\xff\xd8\xff") and data.endswith(b"\xff\xd9"), "BAD_CONTAINER")
    i=2
    dimensions=None
    while i < len(data):
        require(data[i] == 255, "BAD_CONTAINER")
        while i < len(data) and data[i] == 255: i+=1
        require(i+3 <= len(data),"BAD_CONTAINER")
        marker=data[i]; i+=1
        n=int.from_bytes(data[i:i+2],"big")
        require(n>=2 and i+n <= len(data),"BAD_CONTAINER")
        body=data[i+2:i+n]
        if marker==0xE0:
            require(body.startswith(b"JFIF\x00") and len(body)==14 and body[-2:]==b"\0\0",
                    "METADATA_OR_FORMAT_UNSUPPORTED")
        elif marker==0xC0:
            require(dimensions is None and len(body)>=6 and body[0]==8 and body[5] in (1,3),
                    "METADATA_OR_FORMAT_UNSUPPORTED")
            dimensions=(int.from_bytes(body[3:5],"big"),int.from_bytes(body[1:3],"big"))
        elif marker==0xDA:
            require(dimensions is not None, "BAD_CONTAINER")
            return dimensions
        elif marker not in (0xC4,0xDB,0xDD):
            raise Rejected("METADATA_OR_FORMAT_UNSUPPORTED")
        i+=n
    raise Rejected("BAD_CONTAINER")

def check(data,kind):
    require(0 < len(data) <= MAX_BYTES, "ACTUAL_SIZE")
    dim=png_header(data) if kind=="PNG" else jpeg_header(data)
    w,h=dim
    require(0<w<=MAX_SIDE and 0<h<=MAX_SIDE and w*h<=MAX_PIXELS,"PIXEL_BUDGET")
    with warnings.catch_warnings():
        warnings.simplefilter("error",Image.DecompressionBombWarning)
        with Image.open(io.BytesIO(data),formats=[kind]) as im:
            require(im.format==kind and im.size==dim and im.mode in ("RGB","L"),"CONTENT_FORMAT")
            require(getattr(im,"n_frames",1)==1,"CONTENT_FORMAT")
            im.verify()
        with Image.open(io.BytesIO(data),formats=[kind]) as im:
            im.load()  # actual bounded decode, not only trusting metadata/magic
            require(im.size==dim and im.mode in ("RGB","L"),"CONTENT_FORMAT")
    return {"ok":True,"format":kind,"width":w,"height":h,"sha256":hashlib.sha256(data).hexdigest(),
            "actual_bytes":len(data),"memory_limit":resource.getrlimit(resource.RLIMIT_AS)[0],
            "cpu_limit_s":resource.getrlimit(resource.RLIMIT_CPU)[0]}

try:
    kind=sys.argv[1]
    require(kind in ("PNG","JPEG"),"UNSUPPORTED_FORMAT")
    print(json.dumps(check(sys.stdin.buffer.read(MAX_BYTES+1),kind),sort_keys=True))
except Rejected as e:
    print(json.dumps({"ok":False,"code":str(e)},sort_keys=True))
except (UnidentifiedImageError, OSError, ValueError, SyntaxError, struct.error, Image.DecompressionBombError, Image.DecompressionBombWarning):
    print(json.dumps({"ok":False,"code":"PARSER_REJECT"},sort_keys=True))
