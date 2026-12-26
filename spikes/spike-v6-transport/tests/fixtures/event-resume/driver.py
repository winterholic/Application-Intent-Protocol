"""Live-server driver for the Python SDK event consumer; same command protocol as driver.ts."""
import json
import os
import queue
import sys
import threading

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "..", "..", "..", "..", "product", "python"))
sys.path.insert(0, os.path.dirname(__file__))

from aip_sdk import AipError, EventReconnectPolicy, EventResumeError, connect  # noqa: E402
from ws_adapter import Adapter  # noqa: E402

base, ws_base, token = os.environ["AIP_BASE"], os.environ["AIP_WS_BASE"], os.environ["AIP_TOKEN"]
fingerprint, origin = os.environ["AIP_FINGERPRINT"], os.environ["AIP_ORIGIN"]
lock = threading.Lock()


def out(value):
    with lock:
        sys.stdout.write(json.dumps(value) + "\n")
        sys.stdout.flush()


commands = queue.Queue()
threading.Thread(target=lambda: [commands.put(line) for line in sys.stdin] or commands.put(None), daemon=True).start()
stop = threading.Event()
worker = None


def consume(command):
    # Each consume is a fresh client so the injected transport is the default one and the session is read again.
    client = connect(ws_base, token, fingerprint, timeout=5)
    stop.clear()
    try:
        cursor = client.events.consume_websocket(
            "notifications", command["after"], origin=origin,
            socket_factory=lambda url, org, timeout, max_bytes: Adapter(url, org, timeout, max_bytes, stop),
            on_event=lambda event: out({"kind": "event", "cursor": event["cursor"], "payload": event["payload"]}),
            reconnect=EventReconnectPolicy(command["maxReconnects"], command["initialDelayMs"], command["maxDelayMs"]),
            cancelled=stop.is_set)
        out({"kind": "stopped", "cursor": cursor})
    except EventResumeError as error:
        out({"kind": "terminal", "code": error.code, "lastCursor": error.last_cursor})
    except AipError as error:
        out({"kind": "terminal", "code": error.code, "lastCursor": None})


# The consumer's own session check and WebSocket go through the disconnecting proxy; head/read go straight to the service.
api = connect(base, token, fingerprint, timeout=5)

while True:
    line = commands.get()
    if line is None:
        break
    command = json.loads(line)
    if command["cmd"] == "consume":
        worker = threading.Thread(target=consume, args=(command,), daemon=True)
        worker.start()
    elif command["cmd"] == "abort":
        stop.set()
        if worker:
            worker.join()
    elif command["cmd"] == "head":
        try:
            out({"kind": "head", "cursor": api.events.head("notifications")})
        except AipError as error:
            out({"kind": "head-error", "code": error.code})
    elif command["cmd"] == "read":
        try:
            page = api.events.read("notifications", command["after"])
            out({"kind": "read", "cursors": [event["cursor"] for event in page["events"]]})
        except AipError as error:
            out({"kind": "read-error", "code": error.code})
    elif command["cmd"] == "exit":
        stop.set()
        if worker:
            worker.join()
        break
