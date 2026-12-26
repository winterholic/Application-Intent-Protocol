async def measure(input, ctx):
    return {"length": len(input["text"])}


async def _code_of(call):
    try:
        await call()
        return "none"
    except Exception as error:
        return getattr(error, "code", "UNKNOWN")


async def sweep(input, ctx):
    base = {
        "read": "Ticket",
        "select": ["id", "seq"],
        "filter": [{"field": "seq", "op": "lte", "value": input["upTo"]}],
        "sort": [{"field": "seq", "dir": "asc"}, {"field": "id", "dir": "asc"}],
        "limit": 2,
    }
    offset_ids = []
    for offset in range(0, 100, 2):
        page = await ctx.data.read({**base, "offset": offset})
        offset_ids.extend(row["id"] for row in page["rows"])
        if len(page["rows"]) < 2:
            break
    cursor_ids = []
    after = None
    for _ in range(50):
        page = await ctx.data.read({**base, "after": after} if after else base)
        cursor_ids.extend(row["id"] for row in page["rows"])
        if len(page["rows"]) < 2:
            break
        last = page["rows"][-1]
        after = {"seq": last["seq"], "id": last["id"]}
    total = (await ctx.data.aggregate("Ticket", "openSeq", {}))["value"]
    first = offset_ids[0]
    closed = len((await ctx.data.apply("Ticket", "close", [first], f"close-{first}"))["changed"])

    async def read_hidden():
        await ctx.data.read({"read": "Ticket", "select": ["id", "note"]})

    async def read_over_budget():
        await ctx.data.read({"read": "Ticket", "select": ["id"], "limit": 4})

    return {
        "offsetIds": ",".join(str(i) for i in offset_ids),
        "cursorIds": ",".join(str(i) for i in cursor_ids),
        "total": total,
        "closed": closed,
        "hidden": await _code_of(read_hidden),
        "overBudget": await _code_of(read_over_budget),
    }


async def peek(input, ctx):
    caught = "none"
    try:
        if input["which"] == "secret":
            await ctx.data.read({"read": "Secret", "select": ["id", "body"]})
        else:
            await ctx.data.read({"read": "Ticket", "select": ["id"], "aggregate": "Ticket.openSeq"})
    except Exception as error:
        caught = getattr(error, "code", "UNKNOWN")
    return {"caught": caught}


async def unkeyed(input, ctx):
    caught = "none"
    try:
        await ctx.data.apply("Ticket", "close", [input["id"]], "x" * 101)
    except Exception as error:
        caught = getattr(error, "code", "UNKNOWN")
    return {"caught": caught}


async def renameTicket(input, ctx):
    async def rename():
        await ctx.data.apply("Ticket", "rename", [input["id"]], input["key"], {"title": input["title"]})

    return {"outcome": await _code_of(rename)}
