async def charge(input, ctx):
    reply = await ctx.http.call("crm", {}, "charge")
    return {"status": reply["status"], "attempt": ctx.job["attempt"]}


async def chargeCatch(input, ctx):
    try:
        await ctx.http.call("crm", {}, "charge")
        return {"code": "OK", "attempt": ctx.job["attempt"]}
    except Exception as error:
        return {"code": getattr(error, "code", "UNKNOWN"), "attempt": ctx.job["attempt"]}


async def chargeChild(input, ctx):
    reply = await ctx.http.call("crm", {}, "charge")
    return {"status": reply["status"], "attempt": ctx.job["attempt"]}


async def chargeParent(input, ctx):
    return await ctx.jobs.run("chargeChild", {}, "child")
