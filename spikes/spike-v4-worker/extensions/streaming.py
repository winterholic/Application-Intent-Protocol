# Fixtures of the `operation stream` worker tests. Each function is one behaviour of an extension.
import asyncio


async def count(input, ctx):
    for i in range(1, input["n"] + 1):
        await ctx.stream.emit({"text": f"t{i}"})
    return {"count": input["n"]}


async def bad_type(input, ctx):
    await ctx.stream.emit({"text": 5})
    return {"count": 0}


async def extra_key(input, ctx):
    await ctx.stream.emit({"text": "a", "extra": 1})
    return {"count": 0}


async def big_chunk(input, ctx):
    await ctx.stream.emit({"text": "x" * 100})
    return {"count": 1}


async def slow(input, ctx):
    for i in range(1, input["n"] + 1):
        await asyncio.sleep(0.15)
        await ctx.stream.emit({"text": f"t{i}"})
    return {"count": input["n"]}


async def swallow(input, ctx):
    try:
        for i in range(1, input["n"] + 1):
            await ctx.stream.emit({"text": f"t{i}"})
    except Exception:
        # A caller that is gone must not be turned into a normal outcome by catching the error.
        pass
    return {"count": 0}


async def uses_data(input, ctx):
    await ctx.data.read({"read": "Missing", "select": ["id"]})
    return {"count": 0}


async def reject(input, ctx):
    await ctx.stream.emit({"text": "first"})
    raise ctx.reject("NOT_TODAY", "오늘은 안 됨")


async def crash(input, ctx):
    await ctx.stream.emit({"text": "first"})
    raise RuntimeError("boom")


async def bad_output(input, ctx):
    await ctx.stream.emit({"text": "first"})
    return {"count": "many"}


async def hang(input, ctx):
    await ctx.stream.emit({"text": "first"})
    await asyncio.Event().wait()


async def parallel_emits(input, ctx):
    await asyncio.gather(ctx.stream.emit({"text": "a"}), ctx.stream.emit({"text": "b"}), ctx.stream.emit({"text": "c"}))
    return {"count": 3}
