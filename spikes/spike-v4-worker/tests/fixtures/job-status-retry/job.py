async def uncaught(input, ctx):
    return await ctx.http.call("echo", {"text": input["text"]}, "charge")


async def caught(input, ctx):
    try:
        return await ctx.http.call("echo", {"text": input["text"]}, "charge")
    except Exception as error:
        return {"length": 1 if getattr(error, "code", None) == "WIRE.INTEGRATION_RETRY_STATUS" else 0}


async def caughtThenRefused(input, ctx):
    try:
        await ctx.http.call("echo", {"text": input["text"]}, "charge")
    except Exception:
        raise ctx.reject("NOT_READY", "Not ready")
    return {"length": 0}


async def parent(input, ctx):
    return await ctx.jobs.run("uncaughtChild", {"text": input["text"]}, "child")
