"""Managed jobs of an actor-only app: pull a report from an outbound provider, parse it, publish the result as a managed file."""
import base64
import json


def summarize(topic, body, ctx):
    items = body.get("items") if isinstance(body, dict) else None
    if not isinstance(items, list) or not items or len(items) > 100:
        raise ctx.reject("BAD_REPORT", "items missing")
    total = 0
    for item in items:
        qty, price = item.get("qty"), item.get("price")
        if not isinstance(qty, int) or not isinstance(price, int) or isinstance(qty, bool) or isinstance(price, bool) or qty < 0 or price < 0:
            raise ctx.reject("BAD_REPORT", "item shape")
        total += qty * price
    return {"topic": topic, "items": items, "total": total}


def as_file(report):
    return {"name": "report.json", "mediaType": "application/json", "base64": base64.b64encode(json.dumps(report, separators=(",", ":")).encode()).decode("ascii")}


async def importReport(input, ctx):
    response = await ctx.http.call("provider", {"topic": input["topic"]}, f"pull-{ctx.job['attempt']}")
    if response["status"] == 503:
        raise ctx.retry_later("provider unavailable")
    report = summarize(input["topic"], response["body"], ctx)
    file = await ctx.files.put("reports", as_file(report), "report-v1")
    return {"fileId": file["id"], "items": len(report["items"]), "total": report["total"], "attempt": ctx.job["attempt"]}


async def stageThenRetry(input, ctx):
    file = await ctx.files.put("reports", as_file({"topic": input["topic"]}), "stage-v1")
    if ctx.job["attempt"] < 2:
        raise ctx.retry_later("not yet")
    return {"fileId": file["id"], "attempt": ctx.job["attempt"]}


async def neverReady(input, ctx):
    await ctx.files.put("reports", as_file({"topic": input["topic"], "attempt": ctx.job["attempt"]}), f"never-{ctx.job['attempt']}")
    raise ctx.retry_later("never ready")


async def noGrant(input, ctx):
    response = await ctx.http.call("provider", {"topic": input["topic"]}, "ungranted")
    file = await ctx.files.put("reports", as_file({"status": response["status"]}), "x-v1")
    return {"fileId": file["id"]}


async def wrongBucket(input, ctx):
    file = await ctx.files.put("uploads", as_file({"topic": input["topic"]}), "x-v1")
    return {"fileId": file["id"]}
