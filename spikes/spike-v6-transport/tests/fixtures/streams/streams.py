import asyncio
import os


async def echo(input, ctx):
    for i in range(1, input["n"] + 1):
        await ctx.stream.emit({"text": f"{input['text']}-{i}"})
    return {"count": input["n"]}


async def limited(input, ctx):
    for i in range(1, input["n"] + 1):
        await ctx.stream.emit({"text": f"t{i}"})
    return {"count": input["n"]}


async def hold(input, ctx):
    await ctx.stream.emit({"text": str(os.getpid())})
    await asyncio.sleep(60)
    return {"count": 1}


async def ticker(input, ctx):
    await ctx.stream.emit({"text": str(os.getpid())})
    for i in range(1, 100001):
        await asyncio.sleep(0.05)
        await ctx.stream.emit({"text": f"tick{i}"})
    return {"count": 100000}


async def flood(input, ctx):
    await ctx.stream.emit({"text": str(os.getpid())})
    for i in range(1, input["n"] + 1):
        await ctx.stream.emit({"text": f"chunk-{i}-" + "x" * 100})
        if i % 500 == 0 and input["progress"]:
            with open(input["progress"], "w") as handle:
                handle.write(str(i))
    if input["progress"]:
        with open(input["progress"], "w") as handle:
            handle.write(str(input["n"]))
    return {"count": input["n"]}


async def badChunk(input, ctx):
    await ctx.stream.emit({"text": 1})
    return {"count": 0}


async def refuses(input, ctx):
    await ctx.stream.emit({"text": "before"})
    raise ctx.reject("NOT_TODAY", "오늘은 안 됨")


async def crashes(input, ctx):
    await ctx.stream.emit({"text": "before"})
    raise RuntimeError("internal secret detail")


async def shortDeadline(input, ctx):
    await ctx.stream.emit({"text": "before"})
    await asyncio.sleep(60)
    return {"count": 0}


async def length(input, ctx):
    return {"length": len(input["text"])}


async def relay(input, ctx):
    frames = 0
    frame_stream = ctx.http.stream("provider", {"prompt": input["prompt"]}, input["key"])
    async for frame in frame_stream:
        if frames == 0:
            await ctx.stream.emit({"text": str(os.getpid())})
        frames += 1
        await ctx.stream.emit({"text": frame["t"]})
    return {"frames": frames, "status": frame_stream.summary["status"]}


async def ask(input, ctx):
    request = {"messages": [{"role": "user", "content": input["prompt"]}], "maxTokens": 100}
    if input["mode"] == "system":
        request["messages"].insert(0, {"role": "system", "content": "x"})
    if input["mode"] == "extra":
        request["tools"] = []
    if input["mode"] == "tokens":
        request["maxTokens"] = 101
    reply = ctx.model.stream("assistant", request, input["key"])
    chars = 0
    async for part in reply:
        await ctx.stream.emit({"type": part["type"], "text": part["text"]})
        chars += len(part["text"])
    usage = reply.summary["usage"]
    return {
        "chars": chars,
        "charged": usage["chargedTokens"],
        "input": usage["inputTokens"] if usage["reported"] else -1,
        "output": usage["outputTokens"] if usage["reported"] else -1,
        "finish": reply.summary.get("finishReason") or "",
    }
