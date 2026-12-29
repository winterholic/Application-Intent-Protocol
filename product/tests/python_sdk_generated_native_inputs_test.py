"""Generated caller helpers must not coerce non-native mappings or invoke callbacks before SDK preflight."""
import asyncio
import hashlib
import importlib.util
import json
import os
import subprocess
import sys
import tempfile
import unittest
from collections.abc import Mapping
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Thread

ROOT = Path(__file__).resolve().parent.parent.parent
sys.path.insert(0, str(ROOT / "product" / "python"))
from aip_sdk import AipError, connect  # noqa: E402
DEFINITION = ROOT / "product/tests/fixtures/generated-native-inputs/app.aip"
JOB_ID = "7b7fdf9f-1c9e-47aa-8515-4bd2f854c721"


def load_binding(directory, wire):
    aip = os.environ.get("AIP_BIN") or str(ROOT / "target/debug/aip")
    command = [aip] if Path(aip).exists() else ["cargo", "run", "-q", "-p", "aip-cli", "--bin", "aip", "--"]
    out = Path(directory) / f"binding_{wire}.py"
    result = subprocess.run([*command, "service", "gen", str(DEFINITION), "--lang", "python",
                             "--wire", wire, "--out", str(out)], cwd=ROOT, capture_output=True, text=True)
    assert result.returncode == 0, result.stderr
    spec = importlib.util.spec_from_file_location(out.stem, out)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class GeneratedNativeInputsTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.directory = tempfile.TemporaryDirectory()
        cls.decimal = load_binding(cls.directory.name, "decimal")
        cls.safe = load_binding(cls.directory.name, "safe")

    @classmethod
    def tearDownClass(cls):
        cls.directory.cleanup()

    def test_generated_helpers_reject_coercion_before_dispatch(self):
        state, calls, raw_calls, callbacks = {}, [], [], []
        self.positive_wire = []

        class TrackedDict(dict):
            def keys(self):
                callbacks.append("dict.keys")
                return super().keys()

            def __iter__(self):
                callbacks.append("dict.iter")
                return super().__iter__()

            def __getitem__(self, key):
                callbacks.append("dict.getitem")
                return super().__getitem__(key)

        class TrackedMapping(Mapping):
            def __init__(self, data):
                self.data = data

            def __iter__(self):
                callbacks.append("mapping.iter")
                return iter(self.data)

            def __getitem__(self, key):
                callbacks.append("mapping.getitem")
                return self.data[key]

            def __len__(self):
                callbacks.append("mapping.len")
                return len(self.data)

        class TrackedPairs:
            def __init__(self, data):
                self.data = data

            def __iter__(self):
                callbacks.append("pairs.iter")
                return iter(self.data.items())

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_POST(self):
                raw = self.rfile.read(int(self.headers["Content-Length"]))
                body = json.loads(raw)
                calls.append((self.path, body))
                raw_calls.append((self.path, raw))
                fp, identity = state["fp"], state["identity"]
                response = {"ok": True, "contractFingerprint": fp}
                media_type = "application/json"
                if self.path == "/session":
                    response = {"ok": True, "principal": {"actorId": "1"}, "remainingMs": 60000}
                elif self.path == "/capabilities":
                    response.update(idWire=state["wire"], operations=state["operations"])
                elif self.path == "/operation":
                    response.update(output={"count": 2})
                elif self.path == "/jobs/enqueue":
                    response.update(run={"id": JOB_ID, "operation": "index", "state": "QUEUED", "attempt": 0})
                elif self.path == "/apply":
                    request = body["request"]
                    response["tags"] = []
                    if "apply" in request:
                        response.update(changed=[identity], unchanged=[])
                    elif "atomic" in request:
                        response.update(applied=[], created=[{"resource": "Exhibit", "id": identity}])
                    elif "upsert" in request:
                        if request.get("update"):
                            response.update(id=identity, outcome="updated", changed=[identity], unchanged=[])
                        else:
                            response.update(id=identity, outcome="created", created=identity)
                    elif "extension" in request:
                        response.update(output={"count": 1})
                    else:
                        self.send_error(400)
                        return
                elif self.path == "/operation/stream":
                    media_type = "text/event-stream"
                    payload = ("event: chunk\ndata: " + json.dumps({"seq": 1, "chunk": {"part": "ok"}})
                               + "\n\nevent: done\ndata: " + json.dumps({**response, "output": {"count": 2}, "chunks": 1})
                               + "\n\n").encode()
                else:
                    self.send_error(404)
                    return
                if media_type == "application/json":
                    payload = json.dumps(response).encode()
                self.send_response(200)
                self.send_header("Content-Type", media_type)
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)

        with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as peer:
            thread = Thread(target=peer.serve_forever, daemon=True)
            thread.start()
            try:
                for binding in (self.decimal, self.safe):
                    wire = binding.ID_WIRE
                    identity = 7 if wire == "safe-number-v13" else "7"
                    fields = {"text": {"type": "Text", "nullable": False}}
                    output = binding.OPERATION_OUTPUTS
                    common = {"input": fields, "effect": "none", "deadlineMs": 5000}
                    operations = {
                        "summarize": {**common, "output": output["summarize"], "lifetime": "sync"},
                        "index": {**common, "output": output["index"], "lifetime": "durable"},
                        "preview": {**common, "output": output["preview"], "lifetime": "stream",
                                    "chunk": {"part": {"type": "Text", "nullable": False}}, "maxChunks": 3, "maxBytes": 1000},
                    }
                    state.update(fp=binding.CONTRACT_FINGERPRINT, wire=wire, identity=identity, operations=operations)
                    def new_client():
                        return connect(f"http://127.0.0.1:{peer.server_port}", "fixture",
                                       binding.CONTRACT_FINGERPRINT, timeout=5)
                    target = {"ids": [identity]}
                    patch = {"title": "수정", "note": None}
                    expect = {"score": 2}
                    adjustment = {"delta": 1}
                    values = {"owner": identity, "code": "exhibit", "title": "지역", "score": 2}
                    update = {"values": patch, "expect": expect, "input": adjustment}
                    annotation = {"id": identity, "reason": None}
                    text = {"text": "전시"}
                    key = "fixture-key"
                    apply = binding.apply_exhibit_revise
                    create = binding.create_exhibit
                    upsert = binding.upsert_exhibit
                    write = binding.write_exhibit_annotate
                    sync = binding.call_summarize
                    enqueue = binding.enqueue_index
                    stream = binding.stream_preview
                    astream = binding.astream_preview
                    cases = (
                        ("apply target", target, lambda c,v: apply(c,v,patch,expect,input=adjustment,key=key)),
                        ("apply values", patch, lambda c,v: apply(c,target,v,expect,input=adjustment,key=key)),
                        ("apply expect", expect, lambda c,v: apply(c,target,patch,v,input=adjustment,key=key)),
                        ("apply input", adjustment, lambda c,v: apply(c,target,patch,expect,input=v,key=key)),
                        ("create values", values, lambda c,v: create(c,v,key=key)),
                        ("upsert values", values, lambda c,v: upsert(c,v,key=key)),
                        ("upsert update", update, lambda c,v: upsert(c,values,v,key=key)),
                        ("write extension", annotation, lambda c,v: write(c,v,key=key)),
                        ("sync operation", text, sync),
                        ("durable enqueue", text, lambda c,v: enqueue(c,v,key=key)),
                        ("stream setup", text, stream),
                        ("async stream setup", text, astream),
                    )
                    for name, valid, invoke in cases:
                        bads = (
                            ("pair list", list(valid.items())), ("pair tuple", tuple(valid.items())),
                            ("dict subclass", TrackedDict(valid)), ("mapping subclass", TrackedMapping(valid)),
                            ("arbitrary iterable", TrackedPairs(valid)),
                            ("nested subclass", {**valid, "extra": TrackedDict(x=1)}),
                        )
                        if name != "upsert update":
                            bads += (("required None", None),)
                        for kind, bad in bads:
                            with self.subTest(wire=wire, case=name, invalid=kind):
                                client = new_client()
                                callbacks.clear()
                                calls.clear()
                                raw_calls.clear()
                                raised = None
                                try:
                                    invoke(client, bad)
                                except Exception as error:
                                    raised = error
                                self.assertEqual(
                                    (type(raised), getattr(raised, "code", None), callbacks, calls, client.pending()),
                                    (AipError, "WIRE.BAD_VALUE", [], [], []))
                    # Valid TypedDict runtime values, omitted nullable create field,
                    # explicit null, optional upsert update and explicit empty update.
                    write_cases = (
                        ("apply", lambda c: apply(c,target,patch,expect,input=adjustment,key=key),
                         {"apply": "Exhibit.revise", "target": target, **update}),
                        ("create", lambda c: create(c,values,key=key), {"atomic": [{"create": "Exhibit", "values": values}]}),
                        ("create explicit null", lambda c: create(c,{**values,"note":None},key=key),
                         {"atomic": [{"create": "Exhibit", "values": {**values,"note":None}}]}),
                        ("upsert omitted", lambda c: upsert(c,values,key=key), {"upsert":"Exhibit","values": values}),
                        ("upsert None", lambda c: upsert(c,values,None,key=key), {"upsert":"Exhibit","values": values}),
                        ("upsert empty", lambda c: upsert(c,values,{},key=key), {"upsert":"Exhibit","values":values,"update":{}}),
                        ("upsert update", lambda c: upsert(c,values,update,key=key), {"upsert":"Exhibit","values":values,"update":update}),
                        ("write extension", lambda c: write(c,annotation,key=key), {"extension":"Exhibit.annotate","input":annotation}),
                    )
                    for name, invoke, request in write_cases:
                        with self.subTest(wire=wire, valid=name):
                            client = new_client()
                            calls.clear(); raw_calls.clear(); callbacks.clear()
                            self.assertIs(invoke(client)["ok"], True)
                            self.assertEqual(calls, [("/session", {}), ("/apply", {"request": request, "key": key})])
                            self.assertEqual(callbacks, [])
                            self.assertEqual(client.pending(), [])
                            self.positive_wire.extend(raw_calls)
                    for name, invoke, route, body in (
                            ("sync", lambda c: sync(c,text), "/operation", {"operation":"summarize","input":text}),
                            ("enqueue", lambda c: enqueue(c,text,key=key), "/jobs/enqueue",
                             {"operation":"index","input":text,"key":key,"delayMs":0})):
                        with self.subTest(wire=wire, valid=name):
                            client = new_client()
                            calls.clear(); raw_calls.clear(); callbacks.clear()
                            result = invoke(client)
                            self.assertEqual(result, {"count": 2} if name == "sync" else
                                             {"id": JOB_ID, "operation":"index","state":"QUEUED","attempt":0})
                            self.assertEqual(calls, [("/session", {}), ("/capabilities", {}), (route, body)])
                            self.assertEqual(callbacks, [])
                            self.assertEqual(client.pending(), [])
                            self.positive_wire.extend(raw_calls)
                    async def drain_async(client):
                        handle = astream(client,text)
                        self.assertEqual(calls, [("/session", {}), ("/capabilities", {})])
                        seen = [part async for part in handle]
                        self.assertEqual(seen, [{"part":"ok"}])
                        self.assertEqual(handle.result, {"count":2})
                    for name in ("stream", "async stream"):
                        with self.subTest(wire=wire, valid=name):
                            client = new_client()
                            calls.clear(); raw_calls.clear(); callbacks.clear()
                            if name == "stream":
                                handle = stream(client,text)
                                self.assertEqual(calls, [("/session", {}), ("/capabilities", {})])
                                self.assertEqual(list(handle), [{"part":"ok"}])
                                self.assertEqual(handle.result, {"count":2})
                            else:
                                asyncio.run(drain_async(client))
                            self.assertEqual(calls, [("/session", {}), ("/capabilities", {}),
                                                     ("/operation/stream", {"operation":"preview","input":text})])
                            self.assertEqual(callbacks, [])
                            self.assertEqual(client.pending(), [])
                            self.positive_wire.extend(raw_calls)
            finally:
                peer.shutdown()
                thread.join(5)
        self.positive_wire_digest = hashlib.sha256(
            b"\n".join(path.encode() + b"\0" + raw for path, raw in self.positive_wire)).hexdigest()


if __name__ == "__main__":
    unittest.main()
