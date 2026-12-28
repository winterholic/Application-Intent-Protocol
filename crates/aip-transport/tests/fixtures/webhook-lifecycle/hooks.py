# See hooks.mjs: the same two fan-outs for the Python worker.
async def fanoutListed(input, ctx):
    event = {"type": "order.paid", "event": input["event"]}
    page = await ctx.data.read({"read": "Subscription", "select": ["id", "url", "active"]})
    delivered = 0
    for subscription in [row for row in page["rows"] if row["active"]]:
        await ctx.webhooks.deliver("subscribers", subscription["url"], event, f"{input['event']}-{subscription['id']}")
        delivered += 1
    return {"delivered": delivered, "skipped": 0}


async def fanoutChecked(input, ctx):
    event = {"type": "order.paid", "event": input["event"]}
    page = await ctx.data.read({"read": "Subscription", "select": ["id", "url", "active"]})
    delivered = skipped = 0
    for subscription in [row for row in page["rows"] if row["active"]]:
        fresh = await ctx.data.read({"read": "Subscription", "select": ["id", "active"],
                                     "filter": [{"field": "id", "op": "eq", "value": subscription["id"]}]})
        if not fresh["rows"] or not fresh["rows"][0]["active"]:
            skipped += 1
            continue
        await ctx.webhooks.deliver("subscribers", subscription["url"], event, f"{input['event']}-{subscription['id']}")
        delivered += 1
    return {"delivered": delivered, "skipped": skipped}
