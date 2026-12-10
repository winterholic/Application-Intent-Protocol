async def echo(input, ctx):
    return {"value": input["value"]}


async def nul(input, ctx):
    return {"value": "left\x00right"}


async def large(input, ctx):
    value = {group: {field: ["x" * 4096] * 8 for field in "abcdefgh"} for group in "abcd"}
    value["d"]["h"][7] = "x" * input["lastLength"]
    return {"value": value}
