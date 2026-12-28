async def recordSample(input, ctx):
    result = await ctx.data.apply("Instrument", "sample", [input["instrument"]], "sample",
                                  input={"amount": input["amount"]})
    if len(result["changed"]) != 1:
        raise Exception("expected one instrument update")
    page = await ctx.data.read({"read": "Instrument", "select": ["id", "total", "samples"],
                               "filter": [{"field": "id", "op": "eq", "value": input["instrument"]}]})
    row = page["rows"][0]
    summary = f"{row['total']}:{row['samples']}"
    await ctx.redis.set_ex("ordinary-instrument:" + input["batch"], summary, 60, effect_key="cache-summary")
    return {"total": row["total"], "samples": row["samples"]}


async def cachedSummary(input, ctx):
    return {"summary": await ctx.redis.get("ordinary-instrument:" + input["batch"])}
