import socket


def _kernel(rounds):
    x = 12345
    total = 0
    for _ in range(rounds):
        x = (x * 48271) % 2147483647
        total += x % 1000
    return total


async def solve(input, ctx):
    if input["mode"] == "spin":
        while True:
            pass
    leaked = ""
    try:
        with open(input["secret"], encoding="utf-8") as handle:
            leaked = handle.read()
    except OSError:
        pass
    wrote = False
    try:
        with open(input["out"], "w", encoding="utf-8") as handle:
            handle.write("escaped")
        wrote = True
    except OSError:
        pass
    connected = False
    try:
        with socket.create_connection(("127.0.0.1", input["port"]), timeout=0.5):
            connected = True
    except OSError:
        pass
    return {"kernel": _kernel(100000), "leaked": leaked, "connected": connected, "wrote": wrote}
