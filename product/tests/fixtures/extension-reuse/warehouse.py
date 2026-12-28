"""Independent bounded warehouse projection for extension reuse checks."""


async def collect(data, maximum):
    result = []
    counts = {}
    cursor = None
    while True:
        query = {"read": "Stock", "select": ["id", "label", "quantity"],
                 "sort": [{"field": "id", "dir": "asc"}], "limit": 100}
        if cursor is not None:
            query["after"] = {"id": cursor}
        page = (await data.read(query))["rows"]
        for item in page:
            result.append({"stockId": item["id"], "label": item["label"]})
            counts[item["id"]] = item["quantity"]
        if len(result) > maximum:
            raise ValueError(f"more than {maximum} stock records")
        if len(page) < query["limit"]:
            return result, counts
        cursor = page[-1]["id"]


async def request(context):
    return await collect(context.data, 5000)


async def background(context):
    return await collect(context.data, 15000)


async def relocate(data, stock_id, destination):
    """Move stock between bins; both bins must exist before a write."""
    current = (await data.read({"read": "Stock", "select": ["id", "bin"],
                                "filter": [{"field": "id", "op": "eq", "value": stock_id}], "limit": 1}))["rows"][0]
    previous = current["bin"]
    await data.apply("Bin", "checkAvailable", [previous])
    if previous == destination:
        return {"changed": False}
    await data.apply("Bin", "checkAvailable", [destination])
    await data.apply("Stock", "move", [stock_id], values={"bin": destination})
    await data.apply("Bin", "refreshInventory", [previous])
    await data.apply("Bin", "refreshInventory", [destination])
    return {"changed": True}
