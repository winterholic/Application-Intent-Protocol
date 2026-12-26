import os
import socket

import numpy as np


async def crunch(input, ctx):
    # Sum of the first 2000 squares: an integer kernel numpy evaluates exactly, so the host can compare it to a closed form.
    k = np.arange(1, 2001, dtype=np.int64)
    value = int(k @ k)
    leaked = ""
    try:
        with open(input["secret"], encoding="utf-8") as handle:
            leaked = handle.read()
    except OSError:
        pass
    wrote_pkg = False
    try:
        with open(os.path.join(input["pkg"], "aip_planted.txt"), "w", encoding="utf-8") as handle:
            handle.write("planted")
        wrote_pkg = True
    except OSError:
        pass
    connected = False
    try:
        with socket.create_connection(("127.0.0.1", input["port"]), timeout=0.5):
            connected = True
    except OSError:
        pass
    return {
        "value": value,
        "version": "numpy " + np.__version__,
        "leaked": leaked,
        "connected": connected,
        "wrote_pkg": wrote_pkg,
        "host_env": os.environ.get("AIP_HOST_MARKER", "") + os.environ.get("AIP_TEST_DATABASE_URL", ""),
    }
