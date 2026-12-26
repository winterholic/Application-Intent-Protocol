import asyncio


async def fetchPage(inp, ctx):
    await ctx.events.publish("notifications", f"fetch-run-{inp['url']}-{ctx.job['attempt']}", {"run": inp["url"], "attempt": ctx.job["attempt"]})
    if inp["url"].startswith("slow"):
        await asyncio.sleep(9 if inp["url"].startswith("slowest") else 2.5)
    else:
        await asyncio.sleep(0.15)
    if inp["url"] == "bad":
        raise ctx.reject("NOT_READY", "page refused")
    await ctx.events.publish("notifications", f"fetch-{inp['url']}", {"url": inp["url"]})
    return {"length": len(inp["url"])}


async def normalPage(inp, ctx):
    await ctx.events.publish("notifications", f"normal-run-{inp['url']}-{ctx.job['attempt']}", {"run": inp["url"], "attempt": ctx.job["attempt"]})
    if inp["url"].startswith("slow"):
        await asyncio.sleep(6 if inp["url"].startswith("slowest") else 2.5)
    return {"length": len(inp["url"])}


async def merge(inp, ctx):
    return {"total": sum(inp["lengths"])}


async def strict(inp, ctx):
    return {"n": inp["n"]}


async def echo(inp, ctx):
    if inp["doc"].startswith("slow"):
        await asyncio.sleep(1.5)
    return {"doc": inp["doc"]}
