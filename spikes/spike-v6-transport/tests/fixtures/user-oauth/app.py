async def whoami(input, ctx):
    try:
        response = await ctx.http.call("drive", {"n": input["n"]}, f"who-{input['n']}-{ctx.job['attempt']}")
        body = response["body"] if isinstance(response["body"], dict) else {}
        return {"who": str(body.get("user") or body.get("preferred_username") or ""), "status": response["status"], "code": ""}
    except Exception as error:
        return {"who": "", "status": 0, "code": getattr(error, "code", "UNKNOWN")}
