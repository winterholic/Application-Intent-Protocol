import asyncio
import os


async def code_of(call):
    try:
        await call()
        return "none"
    except Exception as error:  # noqa: BLE001
        return getattr(error, "code", "UNKNOWN")


# One body for the transactional write extension and the durable job: read the caller's row, apply the internal `add`.
async def run(input, ctx):
    page = await ctx.data.read({"read": "Tally", "select": ["id", "total", "version"], "filter": [{"field": "id", "op": "eq", "value": input["id"]}], "limit": 1})
    # A row the caller cannot see is simply absent: this indexing is the extension failing on what the policy hid from it.
    row = page["rows"][0]
    if input["mode"] == "pages":
        ids = []
        after = None
        for _ in range(20):
            query = {"read": "Tally", "select": ["id"], "sort": [{"field": "id", "dir": "asc"}], "limit": 2}
            if after:
                query["after"] = after
            result = await ctx.data.read(query)
            ids.extend(r["id"] for r in result["rows"])
            if len(result["rows"]) < 2:
                break
            after = {"id": result["rows"][-1]["id"]}
        return {"total": 0, "seen": ",".join(str(i) for i in ids)}
    # The request is a function of the input alone (absolute total, the version the caller saw): a retried attempt of a job sends the same
    # bytes under the same key and gets the journaled receipt back instead of a second add.
    key = f"add-{input['id']}-{input['mode']}"

    async def apply(target):
        return await ctx.data.apply("Tally", "add", [target], key, {"total": input["amount"]}, {"version": input["version"]})

    mode = input["mode"]
    if mode == "check":
        seen = await code_of(lambda: apply(input["id"]))
        return {"total": row["total"], "seen": seen}
    await apply(input["id"])
    if mode == "throw":
        raise RuntimeError("private-marker-7f3a")
    if mode == "reject":
        raise ctx.reject("NOT_ALLOWED", "business rule refused")
    if mode == "reject_bad":
        # Outside the limits of `ctx.reject` (lower case code): the platform must not pass this text on as a business reason.
        raise ctx.reject("not allowed", "private-marker-7f3a")
    if mode == "exit":
        os._exit(7)
    if mode == "foreign":
        # A row the caller cannot see: the extension may not reach it, whatever it does with the refusal.
        await ctx.data.apply("Tally", "add", [21], "foreign-key", {"total": 1}, {"version": 0})
    if mode == "stall":
        await asyncio.sleep(2)
        await ctx.data.read({"read": "Tally", "select": ["id"], "limit": 1})
    return {"total": input["amount"], "seen": ""}


bump = run
bumpJob = run


async def noInternal(input, ctx):
    seen = await code_of(lambda: ctx.data.apply("Tally", "add", [input["id"]], "no-grant", {"total": 1}, {"version": 0}))
    return {"total": 0, "seen": seen}


async def probe(input, ctx):
    if input["mode"] == "reject":
        raise ctx.reject("NOT_READY", "business rule refused")
    if input["mode"] == "throw":
        raise RuntimeError("private-marker-7f3a")
    if input["mode"] == "exit":
        os._exit(7)
    return {"ok": True}
