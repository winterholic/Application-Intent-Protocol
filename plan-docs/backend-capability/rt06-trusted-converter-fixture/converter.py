"""Synthetic test-only trusted conversion subprocess, not a sandbox."""
import hashlib,io,json,pathlib,resource,sys,warnings

INPUT_MAX=65536
IMAGE_SIDE=128
IMAGE_PIXELS=128*128
PDF_PAGES=2
PDF_SIDE_PT=256
PDF_TOTAL_PIXELS=2*256*256
THUMB_SIDE=48
MEM_LIMIT=512*1024*1024
CPU_LIMIT=2
# Explicit child OS caps; not a filesystem/network sandbox.
outcap=int(sys.argv[3])
resource.setrlimit(resource.RLIMIT_AS,(MEM_LIMIT,MEM_LIMIT))
resource.setrlimit(resource.RLIMIT_CPU,(CPU_LIMIT,CPU_LIMIT))
resource.setrlimit(resource.RLIMIT_FSIZE,(outcap,outcap))
kind=sys.argv[1]
outdir=pathlib.Path(sys.argv[2])
class Refused(Exception): pass
def require(condition,code):
    if not condition: raise Refused(code)
def receipt(path,width,height):
    raw=path.read_bytes()
    require(0<len(raw)<=outcap,"OUTPUT_BUDGET")
    return {"name":path.name,"width":width,"height":height,"bytes":len(raw),
            "sha256":hashlib.sha256(raw).hexdigest()}
def thumbnail(data):
    require(data.startswith(b"\x89PNG\r\n\x1a\n"),"INPUT_TYPE")
    # Untrusted format admission is not part of this converter: only synthetic
    # known PNG input enters. Check header dimensions before decoder load.
    from PIL import Image
    Image.MAX_IMAGE_PIXELS=IMAGE_PIXELS
    with warnings.catch_warnings():
        warnings.simplefilter("error",Image.DecompressionBombWarning)
        with Image.open(io.BytesIO(data),formats=["PNG"]) as im:
            w,h=im.size
            require(im.format=="PNG" and im.mode=="RGB" and getattr(im,"n_frames",1)==1,"INPUT_TYPE")
            require(0<w<=IMAGE_SIDE and 0<h<=IMAGE_SIDE and w*h<=IMAGE_PIXELS,"IMAGE_BUDGET")
            im.load()
            im.thumbnail((THUMB_SIDE,THUMB_SIDE),Image.Resampling.LANCZOS)
            out=outdir/"thumb.png"
            im.save(out,format="PNG")
            return [receipt(out,*im.size)]
def raster(data):
    require(data.startswith(b"%PDF-"),"INPUT_TYPE")
    import pymupdf as fitz
    from math import ceil
    with fitz.open(stream=data,filetype="pdf") as doc:
        require(not doc.is_encrypted and not doc.needs_pass,"PDF_ENCRYPTED")
        require(1<=doc.page_count<=PDF_PAGES,"PAGE_BUDGET")
        # Preflight all pages before any output is created.
        total=0
        for page in doc:
            r=page.rect
            require(0<r.width<=PDF_SIDE_PT and 0<r.height<=PDF_SIDE_PT,"PAGE_DIMENSION")
            total+=ceil(r.width)*ceil(r.height)
        require(total<=PDF_TOTAL_PIXELS,"PDF_PIXEL_BUDGET")
        out=[]
        for n,page in enumerate(doc):
            pix=page.get_pixmap(matrix=fitz.Matrix(1,1),colorspace=fitz.csRGB,alpha=False)
            require(pix.width>0 and pix.height>0 and pix.width*pix.height<=PDF_SIDE_PT**2,"OUTPUT_PIXELS")
            path=outdir/f"page-{n+1}.png"
            pix.save(str(path))
            out.append(receipt(path,pix.width,pix.height))
        return out
try:
    require(kind in ("thumbnail","pdf-raster"),"INPUT_TYPE")
    data=sys.stdin.buffer.read(INPUT_MAX+1)
    require(0<len(data)<=INPUT_MAX,"INPUT_BUDGET")
    result=thumbnail(data) if kind=="thumbnail" else raster(data)
    require(len(result)<=PDF_PAGES and sum(x["bytes"] for x in result)<=PDF_PAGES*outcap,"OUTPUT_BUDGET")
    print(json.dumps({"ok":True,"outputs":result,"input_sha256":hashlib.sha256(data).hexdigest(),
                      "limits":{"as_bytes":resource.getrlimit(resource.RLIMIT_AS)[0],
                                "cpu_seconds":resource.getrlimit(resource.RLIMIT_CPU)[0],
                                "file_bytes":resource.getrlimit(resource.RLIMIT_FSIZE)[0]}},sort_keys=True))
except Refused as e:
    print(json.dumps({"ok":False,"code":str(e)},sort_keys=True))
except Exception:
    # Deliberately don't expose parser raw diagnostics or paths.
    print(json.dumps({"ok":False,"code":"CONVERTER_REFUSED"},sort_keys=True))
