#!/usr/bin/env python3
# A stand-in for the worker runtime (FINAL-13): it ignores its arguments, records every frame the host writes to its stdin in
# $AIP_FRAME_LOG and answers like a worker, so a test can compare the host's real serialization with spec/extension-abi.frames.json.
import json
import os
import sys

log = open(os.environ["AIP_FRAME_LOG"], "a", encoding="utf-8")


def emit(frame):
    sys.stdout.write(json.dumps(frame) + "\n")
    sys.stdout.flush()


def read():
    line = sys.stdin.readline()
    log.write(line)
    log.flush()
    return json.loads(line)


invoke = read()
if "job" in invoke:
    # The first call is answered with a value, the second with a host refusal (key "refuse"): both reply shapes get recorded.
    for number, key in enumerate(("accept", "refuse"), start=1):
        emit({"type": "call", "call": number, "token": invoke["token"], "op": "http", "name": "echo", "input": {"key": key, "input": {}}})
        read()
emit({"type": "done", "invoke": invoke["invoke"], "output": {"value": "x"}})
sys.stdin.read()
