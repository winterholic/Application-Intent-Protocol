import base64


async def ingest(input, ctx):
    encoded = base64.b64encode(input["text"].encode()).decode()
    file = await ctx.files.put("uploads", {"name": "upload.txt", "mediaType": "text/plain", "base64": encoded}, f"upload-{len(input['text'])}-{ctx.job['id']}")
    return {"file": file["id"], "scan": file.get("scan", "")}


async def fetch(input, ctx):
    try:
        result = await ctx.files.get("uploads", input["file"])
        return {"text": base64.b64decode(result["base64"]).decode(), "code": ""}
    except Exception as error:
        return {"text": "", "code": getattr(error, "code", "UNKNOWN")}
