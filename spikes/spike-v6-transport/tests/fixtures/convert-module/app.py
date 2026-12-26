import importlib.util
import os

_here = os.path.dirname(os.path.abspath(__file__))
_spec = importlib.util.spec_from_file_location("aip_convert", os.path.join(_here, "lib", "aip_convert.py"))
_convert = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(_convert)

_thumbnails = _convert.create_converter("uploads", "thumbnails")
_documents = _convert.create_converter("uploads", "documents")


async def thumbnail(input, ctx):
    return await _thumbnails.thumbnail(ctx, input["fileId"], max_side=input["maxSide"])


async def normalize(input, ctx):
    return await _documents.normalize_text(ctx, input["fileId"])


async def summarize(input, ctx):
    return await _thumbnails.summarize_csv(ctx, input["fileId"], sum_column=1)


async def pdfinfo(input, ctx):
    return await _documents.pdf_info(ctx, input["fileId"])


async def pdftext(input, ctx):
    return await _documents.extract_pdf_text(ctx, input["fileId"], max_pages=input["maxPages"])


async def spin(input, ctx):
    await ctx.files.get("uploads", input["fileId"])
    while True:
        pass


async def hog(input, ctx):
    await ctx.files.get("uploads", input["fileId"])
    held = []
    while True:
        held.append(bytearray(16 * 1024 * 1024))
        held[-1][::4096] = b"\x01" * len(held[-1][::4096])
