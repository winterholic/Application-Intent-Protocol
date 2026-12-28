async def stock(input, ctx):
    page = await ctx.data.read({"read": "StockBin", "select": ["id", "on_hand", "target", "planned"]})
    eligible = [r for r in page["rows"] if r["on_hand"] < r["target"]]
    eligible.sort(key=lambda r: (r["on_hand"] - r["target"], r["id"]))
    selected = eligible[:input["limit"]]
    ids = [r["id"] for r in selected]
    shortage = sum(r["target"] - r["on_hand"] for r in selected)
    pending = [r["id"] for r in selected if not r["planned"]]
    changed = 0
    if pending:
        result = await ctx.data.apply("StockBin", "plan", pending, "plan-bins")
        changed = len(result["changed"])
    receipt = await ctx.events.publish("stockPlan", "planned", {"selected": ids, "shortage": shortage, "changed": changed})
    return {"selected": ids, "shortage": shortage, "changed": changed, "cursor": receipt["cursor"]}
