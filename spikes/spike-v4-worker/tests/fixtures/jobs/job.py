async def managed(inp, ctx):
    return await ctx.http.call("echo", {"text": inp["text"]}, "charge")
async def missing(inp, ctx):
    return await ctx.http.call("echo", {"text": inp["text"]})

async def refused(inp, ctx):
    await ctx.http.call("echo", {"text": inp["text"]}, "charge")
    raise ctx.reject("NOT_READY", "Not ready")
