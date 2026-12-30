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
async def holdJob(inp, ctx):
    await ctx.events.publish("notifications", f"hold-run-{inp['n']}-{ctx.job['attempt']}", {"hold": inp["n"], "attempt": ctx.job["attempt"]})
    await ctx.events.publish("notifications", f"hold-effect-{inp['n']}", {"effect": inp["n"]})
    if ctx.job["attempt"] == 1:
        await asyncio.sleep(inp["holdMs"] / 1000)
    return {"n": inp["n"]}


async def fanChild(inp, ctx):
    await ctx.events.publish("notifications", f"fan-run-{inp['n']}-{ctx.job['attempt']}", {"fan": inp["n"], "attempt": ctx.job["attempt"]})
    await asyncio.sleep(0.3)
    if inp["n"] == 2:
        raise ctx.reject("NOT_READY", "private child detail")
    return {"n": inp["n"] * 10}
async def fanRoot(inp, ctx):
    async def one(index):
        try:
            return {"index": index, "value": (await ctx.jobs.run("fanChild", {"n": index}, f"fan-{index}"))["n"]}
        except Exception as error:
            return {"index": index, "code": str(getattr(error, "code", None))}
    settled = await asyncio.gather(*(one(index) for index in range(inp["count"])))
    if ctx.job["attempt"] == 1:
        raise ctx.retry_later("replay the recorded fan-in")
    ok = [item for item in settled if "code" not in item]
    return {"total": sum(item["value"] for item in ok), "failed": len(settled) - len(ok), "order": ",".join(str(item.get("code", item.get("value"))) for item in settled)}
