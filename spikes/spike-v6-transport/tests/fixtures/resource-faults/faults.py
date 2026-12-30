import os
import threading


async def fault(input, ctx):
    # The committed outcome the fault must not lose. The key makes a retry replay the receipt instead of writing again.
    await ctx.data.apply("Counter", "record", [input["id"]], "record-seven", {"hits": 7})
    mode = input["mode"]
    if mode == "ok":
        return {"done": "ok"}
    if mode == "exit":
        os._exit(3)
    if mode == "memory":
        held = []
        while True:
            held.append(bytearray(16 * 1024 * 1024))
            held[-1][::4096] = b"\x01" * len(held[-1][::4096])
    if mode == "threads":
        started = 0
        stop = threading.Event()
        try:
            for _ in range(400):
                threading.Thread(target=stop.wait, daemon=True).start()
                started += 1
        except RuntimeError:
            pass
        finally:
            stop.set()
        return {"done": f"started {started}"}
    raise ctx.reject("UNKNOWN_MODE", "unknown mode")
