async def ping(input, ctx):
    try:
        sent = await ctx.http.call("crm", {}, "only")
        return {"status": sent["status"], "code": ""}
    except Exception as error:
        return {"status": 0, "code": getattr(error, "code", "UNKNOWN")}
