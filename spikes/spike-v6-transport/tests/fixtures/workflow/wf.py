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


# FLOW-02 saga proof (workflow-saga-worker.aip): see wf.mjs.
async def sagaReserve(inp, ctx):
    await ctx.events.publish("notifications", f"do-reserve-{inp['order']}", {"op": "reserve", "order": inp["order"]})
    return {"hold": inp["order"] * 100}


async def sagaPay(inp, ctx):
    await ctx.events.publish("notifications", f"do-pay-{inp['order']}", {"op": "pay", "order": inp["order"]})
    return {"chargeId": inp["order"] * 10}


async def sagaShip(inp, ctx):
    if inp["order"] >= 13:
        raise ctx.reject("NOT_READY", "carrier refused")
    await ctx.events.publish("notifications", f"do-ship-{inp['order']}", {"op": "ship", "order": inp["order"]})
    return {"tracking": inp["order"] + 1}


async def sagaRelease(inp, ctx):
    await ctx.events.publish("notifications", f"undo-release-{inp['order']}", {"op": "release", "order": inp["order"], "hold": inp["hold"]})
    return {"ok": True}


async def sagaRefund(inp, ctx):
    if inp["order"] == 14:
        raise ctx.reject("NOT_READY", "provider refused the refund")
    await ctx.events.publish("notifications", f"undo-refund-{inp['order']}", {"op": "refund", "order": inp["order"], "chargeId": inp["chargeId"]})
    return {"ok": True}
