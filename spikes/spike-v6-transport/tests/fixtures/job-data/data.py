async def settle(input, ctx):
    page = await ctx.data.read({"read": "Order", "select": ["id", "paid"]})
    paid = 0
    for row in page["rows"]:
        if row["paid"]:
            continue
        result = await ctx.data.apply("Order", "pay", [row["id"]], f"pay-{row['id']}")
        paid += len(result["changed"])
    denied = "none"
    try:
        await ctx.data.apply("Order", "pay", [input["other"]], "pay-other")
    except Exception as error:
        denied = getattr(error, "code", "UNKNOWN")
    first = page["rows"][0]["id"]
    again = await ctx.data.apply("Order", "pay", [first], f"pay-{first}")
    return {"paid": paid, "visible": len(page["rows"]), "denied": denied, "replayed": len(again["changed"]) == 1}


async def sneaky(input, ctx):
    result = await ctx.data.apply("Order", "pay", ["11"], "sneak")
    return {"paid": len(result["changed"])}


async def crashy(input, ctx):
    import os
    before = await ctx.data.read({"read": "Order", "select": ["id", "paid"]})
    seen_paid = next(row for row in before["rows"] if row["id"] == 11)["paid"]
    result = await ctx.data.apply("Order", "pay", [11], "crash-pay")
    # The first attempt dies after the committed transition; the retry must replay the journal.
    if not seen_paid:
        os._exit(1)
    return {"seenPaid": seen_paid, "changed": len(result["changed"])}


async def receive(input, ctx):
    import json
    event = json.loads(input["body"])
    result = await ctx.data.apply("Order", "pay", [event["order"]], f"hook-{event['order']}")
    return {"paid": len(result["changed"])}


async def sweep(input, ctx):
    page = await ctx.data.read({"read": "Order", "select": ["id", "paid"]})
    paid = 0
    for row in page["rows"]:
        if not row["paid"]:
            paid += len((await ctx.data.apply("Order", "pay", [row["id"]], f"sweep-{row['id']}"))["changed"])
    return {"paid": paid}


async def fulfil(input, ctx):
    import json
    event = json.loads(input["event"])
    result = await ctx.data.apply("Order", "ship", [event["sourceId"]], f"ship-{event['id']}")
    return {"shipped": len(result["changed"])}

async def modifyNote(input, ctx):
    values = {"owner": 1, "title": "initial", "version": 0, "stock": 10}
    id = await ctx.data.create("JobNote", values, "create")
    duplicate = await ctx.data.create("JobNote", values, "create")
    edited = await ctx.data.apply("JobNote", "edit", [id], "edit", values={"title": "edited"}, expect={"version": 0})
    replay = await ctx.data.apply("JobNote", "edit", [id], "edit", values={"title": "edited"}, expect={"version": 0})
    conflict = False
    try:
        await ctx.data.apply("JobNote", "edit", [id], "stale", values={"title": "stale"}, expect={"version": 0})
    except Exception as error:
        conflict = error.code == "WIRE.CONFLICT"
    await ctx.data.apply("JobNote", "take", [id], "take", input={"qty": 3})
    denied = "none"
    try:
        await ctx.data.create("JobNote", {**values, "owner": 2}, "hidden-owner")
    except Exception as error:
        denied = error.code
    return {"id": id, "replayed": id == duplicate and len(edited["changed"]) == len(replay["changed"]) == 1,
            "conflict": conflict, "denied": denied}


async def collectWindow(input, ctx):
    import os
    query = {"read": "CollectionCursor", "select": ["id", "cursor", "collected", "version"],
             "filter": [{"field": "id", "op": "eq", "value": input["checkpoint"]}]}
    rows = (await ctx.data.read(query))["rows"]
    before = rows[0] if rows else None
    if (before is not None and before["version"] == input["version"]
            and (input["cursor"] <= before["cursor"] or input["collected"] < before["collected"])):
        raise ctx.reject("BAD_WINDOW", "collection checkpoint must advance")
    receipt = await ctx.data.apply("CollectionCursor", "advance", [input["checkpoint"]], "advance-window",
                                   values={"cursor": input["cursor"], "collected": input["collected"]},
                                   expect={"version": input["version"]})
    if before is not None and before["version"] == input["version"]:
        os._exit(1)
    return {"changed": len(receipt["changed"]), "cursor": input["cursor"],
            "collected": input["collected"], "version": input["version"] + 1}


async def normalizeDocument(input, ctx):
    import base64
    import os
    data = input["text"].replace("\r\n", "\n").replace("\r", "\n").encode("utf-8")
    file = await ctx.files.put("documents", {
        "name": "normalized.txt", "mediaType": "text/plain", "base64": base64.b64encode(data).decode("ascii"),
    }, "document-v1")
    receipt = await ctx.events.publish("documentReady", "ready-v1", {"fileId": file["id"], "bytes": len(data)})
    if ctx.job["attempt"] == 1:
        os._exit(1)
    return {"fileId": file["id"], "cursor": receipt["cursor"], "bytes": len(data)}
