import asyncio, os

async def leaf(inp, ctx):
    await ctx.events.publish("notifications", f"leaf-run-{ctx.job['attempt']}", {"run": ctx.job["attempt"]})
    await ctx.events.publish("notifications", "leaf-effect", {"n": inp["n"]})
    return {"n": inp["n"]}
async def root(inp, ctx):
    await ctx.events.publish("notifications", f"root-started-{ctx.job['attempt']}", {"attempt": ctx.job["attempt"]})
    if inp["holdMs"] > 0 and ctx.job["attempt"] == 1:
        await asyncio.sleep(inp["holdMs"] / 1000)
    return await ctx.jobs.run("nestLeaf", {"n": inp["n"]}, "child")
async def crashLeaf(inp, ctx):
    await ctx.events.publish("notifications", f"leaf-run-{ctx.job['attempt']}", {"run": ctx.job["attempt"]})
    await ctx.events.publish("notifications", "leaf-effect", {"n": inp["n"]})
    if ctx.job["attempt"] == 1:
        os._exit(7)
    return {"n": inp["n"]}
async def crashRoot(inp, ctx):
    return await ctx.jobs.run("nestCrashLeaf", {"n": inp["n"]}, "child")
async def slowLeaf(inp, ctx):
    await ctx.events.publish("notifications", f"leaf-run-{ctx.job['attempt']}", {"run": ctx.job["attempt"]})
    await ctx.events.publish("notifications", "leaf-effect", {"n": inp["n"]})
    if ctx.job["attempt"] == 1:
        await asyncio.sleep(40)
    return {"n": inp["n"]}
async def slowRoot(inp, ctx):
    return await ctx.jobs.run("nestSlowLeaf", {"n": inp["n"]}, "child")
async def driftRoot(inp, ctx):
    if ctx.job["attempt"] == 1:
        await ctx.jobs.run("nestLeaf", {"n": inp["n"]}, "child")
        raise ctx.retry_later("retry with a drifted child input")
    return await ctx.jobs.run("nestLeaf", {"n": inp["n"] + 1}, "child")
