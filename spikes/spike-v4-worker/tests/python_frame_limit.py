import json
from pathlib import Path
import subprocess
import select
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]
WORKER = ROOT / "workers" / "worker.py"
FRAME_LIMIT = 1024 * 1024


def frame_for_value_size(size):
    message = {
        "type": "reply",
        "call": 1,
        "value": {"docs": [{"value": "x" * size}]},
    }
    return (json.dumps(message, separators=(",", ":")) + "\n").encode()


def frame_at_size(size):
    base = frame_for_value_size(0)
    payload_size = size - len(base)
    if payload_size < 0:
        raise ValueError("requested frame is shorter than its protocol envelope")
    frame = frame_for_value_size(payload_size)
    if len(frame) != size:
        raise AssertionError(f"frame size drift: expected {size}, got {len(frame)}")
    return frame


class PythonWorkerFrameLimitTest(unittest.TestCase):
    def exchange(self, reply_frame):
        with tempfile.TemporaryDirectory(prefix="aip-python-frame-") as extension_dir:
            Path(extension_dir, "probe.py").write_text(
                "async def fetch(input, ctx):\n"
                "    docs = await ctx.mongo.find('items')\n"
                "    return {'length': len(docs[0]['value'])}\n",
                encoding="utf-8",
            )
            worker = subprocess.Popen(
                [sys.executable, "-P", "-c", WORKER.read_text(encoding="utf-8"), extension_dir],
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            )
            try:
                invocation = {
                    "type": "invoke",
                    "invoke": 1,
                    "impl": "probe.fetch",
                    "input": {},
                    "token": "test-token",
                }
                worker.stdin.write((json.dumps(invocation) + "\n").encode())
                worker.stdin.flush()
                call = json.loads(worker.stdout.readline())
                self.assertEqual(call["type"], "call")
                self.assertEqual(call["op"], "mongo")
                self.assertEqual(call["call"], 1)

                # Match the actual response envelope returned by the Rust host.
                reply_frame = reply_frame.replace(b'"call":1', f'"call":{call["call"]}'.encode(), 1)
                try:
                    worker.stdin.write(reply_frame)
                    worker.stdin.flush()
                except BrokenPipeError:
                    # An oversized input frame closes the worker pipe as part of rejection.
                    pass
                try:
                    worker.stdin.close()
                except BrokenPipeError:
                    pass
                output = worker.stdout.read()
                error = worker.stderr.read()
                status = worker.wait(timeout=5)
                worker.stdout.close()
                worker.stderr.close()
                return status, output, error
            finally:
                if worker.poll() is None:
                    worker.kill()
                    worker.wait()

    def test_64kib_boundary_accepts_below_and_above_default_reader_limit(self):
        for size in (60 * 1024, 75 * 1024):
            with self.subTest(reply_bytes=size):
                status, output, error = self.exchange(frame_for_value_size(size))
                self.assertEqual(status, 0, error.decode(errors="replace"))
                self.assertEqual(json.loads(output.splitlines()[-1]), {"type": "done", "invoke": 1, "output": {"length": size}})

    def test_existing_one_mib_frame_boundary_accepts_exact_limit(self):
        status, output, error = self.exchange(frame_at_size(FRAME_LIMIT))
        self.assertEqual(status, 0, error.decode(errors="replace"))
        self.assertEqual(json.loads(output.splitlines()[-1])["output"]["length"], FRAME_LIMIT - len(frame_for_value_size(0)))

    def test_existing_one_mib_frame_boundary_rejects_one_byte_over(self):
        status, output, error = self.exchange(frame_at_size(FRAME_LIMIT + 1))
        self.assertNotEqual(status, 0)
        self.assertEqual(output, b"")
        self.assertIn(b"ValueError", error)

    def test_malformed_host_reply_aborts_without_invocation_completion(self):
        status, output, error = self.exchange(b"{not-json}\n")
        self.assertNotEqual(status, 0)
        self.assertEqual(output, b"")
        self.assertIn(b"JSONDecodeError", error)


class WorkerJsonParityTest(unittest.TestCase):
    def test_invalid_values_and_exceptions_do_not_poison_next_invocation(self):
        fixtures = {
            "mjs": """
export function nonfinite() { return { value: [NaN, Infinity] }; }
export function valid() { return { value: null }; }
export function surrogate() { return { value: "\\ud800" }; }
export function surrogate_key() { return { ["\\udfff"]: 1 }; }
export function surrogate_error() { throw new Error("\\ud800"); }
export function surrogate_rejection(input, ctx) { throw ctx.reject("\\ud800", "bad"); }
export function malformed_code() {
  let count = 0;
  throw { get code() { return ++count === 1 ? "WIRE.EXTENSION_ERROR" : NaN; }, message: "bad" };
}
export function unicode_valid() { return { "😀": "한글😀" }; }
export function unicode_rejection(input, ctx) { throw ctx.reject("VALID", "한글😀"); }
export function failure() { throw null; }
export function unusual() { throw { get code() { throw new Error("getter"); } }; }
export function retry(input, ctx) { throw ctx.retryLater("again", {afterMs: 2 ** 53}); }
export async function recover(input, ctx) {
  try { await ctx.data.aggregate("A", "count", {value: NaN}); } catch {}
  return await ctx.data.aggregate("A", "count", {});
}
""",
            "py": """
def nonfinite(input, ctx): return {"value": [float("nan"), float("inf")]}
def valid(input, ctx): return {"value": None}
def surrogate(input, ctx): return {"value": "\\ud800"}
def surrogate_key(input, ctx): return {"\\udfff": 1}
def surrogate_error(input, ctx): raise RuntimeError("\\ud800")
def surrogate_rejection(input, ctx): raise ctx.reject("\\ud800", "bad")
def malformed_code(input, ctx):
    error = ctx.reject("VALID", "bad")
    error.code = object()
    raise error
def unicode_valid(input, ctx): return {"😀": "한글😀"}
def unicode_rejection(input, ctx): raise ctx.reject("VALID", "한글😀")
def failure(input, ctx): raise RuntimeError("failure")
class Unusual(Exception):
    def __str__(self): raise RuntimeError("string conversion")
def unusual(input, ctx): raise Unusual()
def retry(input, ctx): raise ctx.retry_later("again", after_ms=2 ** 53)
async def recover(input, ctx):
    try: await ctx.data.aggregate("A", "count", {"value": float("nan")})
    except ValueError: pass
    return await ctx.data.aggregate("A", "count", {})
""",
        }
        for lang, source in fixtures.items():
            with self.subTest(lang=lang), tempfile.TemporaryDirectory(prefix="aip-worker-json-") as directory:
                Path(directory, f"probe.{lang}").write_text(source, encoding="utf-8")
                bootstrap = (ROOT / "workers" / f"worker.{lang}").read_text(encoding="utf-8")
                argv = (["node", "--input-type=module", "-e", bootstrap, "--", directory] if lang == "mjs"
                        else [sys.executable, "-P", "-c", bootstrap, directory])
                with subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, bufsize=0) as worker:
                    def send(message):
                        worker.stdin.write((json.dumps(message) + "\n").encode())
                        worker.stdin.flush()

                    def receive():
                        self.assertTrue(select.select([worker.stdout], [], [], 5)[0], "worker reply timed out")
                        line = worker.stdout.readline()
                        self.assertTrue(line, "worker stopped before replying")
                        return json.loads(line, parse_constant=lambda value: self.fail(f"invalid JSON: {value}"))

                    def invoke(seq, name):
                        send({"type": "invoke", "invoke": seq, "impl": f"probe.{name}", "input": {}, "token": "test"})

                    try:
                        for seq, name in enumerate(("nonfinite", "failure", "unusual"), start=1):
                            invoke(seq, name)
                            result = receive()
                            self.assertEqual((result["type"], result["invoke"], result["error"]["code"]),
                                             ("done", seq, "WIRE.EXTENSION_ERROR"))
                        invoke(4, "valid")
                        self.assertEqual(receive(), {"type": "done", "invoke": 4, "output": {"value": None}})
                        invoke(5, "retry")
                        result = receive()
                        self.assertEqual(result["error"]["code"], "WIRE.RETRY_LATER")
                        self.assertNotIn("afterMs", result["error"])
                        invoke(6, "recover")
                        call = receive()
                        self.assertEqual((call["type"], call["op"], call["input"]), ("call", "aggregate", {}))
                        reply = {"type": "reply", "call": call["call"], "value": {"value": 7}}
                        send(reply)
                        self.assertEqual(receive(), {"type": "done", "invoke": 6, "output": {"value": 7}})
                        send(reply)  # duplicate reply must not terminate either runtime
                        invoke(7, "valid")
                        self.assertEqual(receive(), {"type": "done", "invoke": 7, "output": {"value": None}})
                        for seq, name in enumerate(("surrogate", "surrogate_key", "surrogate_error",
                                                    "surrogate_rejection", "malformed_code"), start=8):
                            invoke(seq, name)
                            result = receive()
                            self.assertEqual((result["type"], result["invoke"], result["error"]["code"]),
                                             ("done", seq, "WIRE.EXTENSION_ERROR"))
                            # The entire envelope must be valid Unicode, not merely parseable by Python.
                            json.dumps(result, ensure_ascii=False).encode("utf-8")
                        invoke(13, "unicode_valid")
                        self.assertEqual(receive(), {"type": "done", "invoke": 13, "output": {"😀": "한글😀"}})
                        invoke(14, "unicode_rejection")
                        rejection = receive()
                        self.assertEqual(rejection["error"], {"code": "WIRE.EXTENSION_REJECTED",
                                                              "appCode": "VALID", "message": "한글😀"})
                        invoke(15, "valid")
                        self.assertEqual(receive(), {"type": "done", "invoke": 15, "output": {"value": None}})
                    finally:
                        worker.kill()
                        worker.wait(timeout=5)


class PythonWorkerLifecycleTest(unittest.TestCase):
    def test_failed_invocation_reports_error_and_worker_remains_usable(self):
        source = """
import asyncio
async def cancel_explicit(input, ctx):
    raise asyncio.CancelledError()
async def cancel_self(input, ctx):
    asyncio.current_task().cancel()
    await asyncio.sleep(0)
async def recursive_error(input, ctx):
    error = ctx.reject("VALID", "bad")
    message = []
    for _ in range(1500):
        message = [message]
    error.message = message
    raise error
async def malformed_error(input, ctx):
    error = ctx.reject("VALID", "bad")
    class Bad(str):
        def __eq__(self, other):
            raise RuntimeError("bad comparison")
    error.code = Bad("WIRE.EXTENSION_REJECTED")
    raise error
async def valid_reject(input, ctx):
    raise ctx.reject("VALID", "한글😀")
def valid(input, ctx):
    return {"value": 1}
"""
        with tempfile.TemporaryDirectory(prefix="aip-worker-cancel-") as directory:
            Path(directory, "probe.py").write_text(source, encoding="utf-8")
            argv = [sys.executable, "-P", "-c", WORKER.read_text(encoding="utf-8"), directory]
            with subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, bufsize=0) as worker:
                def invoke(seq, name):
                    message = {"type": "invoke", "invoke": seq, "impl": f"probe.{name}", "input": {}, "token": "test"}
                    worker.stdin.write((json.dumps(message) + "\n").encode())
                    worker.stdin.flush()
                    self.assertTrue(select.select([worker.stdout], [], [], 5)[0], "worker reply timed out")
                    line = worker.stdout.readline()
                    self.assertTrue(line, "worker stopped before replying")
                    return json.loads(line)

                try:
                    for seq, name in enumerate(("cancel_explicit", "cancel_self", "recursive_error", "malformed_error"), start=1):
                        self.assertEqual(invoke(seq, name), {"type": "done", "invoke": seq, "error": {
                            "code": "WIRE.EXTENSION_ERROR", "message": "extension exception"}})
                        self.assertEqual(invoke(seq + 10, "valid"), {"type": "done", "invoke": seq + 10,
                                                                   "output": {"value": 1}})
                    self.assertEqual(invoke(20, "valid_reject"), {"type": "done", "invoke": 20, "error": {
                        "code": "WIRE.EXTENSION_REJECTED", "appCode": "VALID", "message": "한글😀"}})
                finally:
                    worker.kill()
                    worker.wait(timeout=5)


class WorkerBusinessRejectionMetadataTest(unittest.TestCase):
    def test_only_native_string_rejection_metadata_crosses_worker_boundary(self):
        fixtures = {
            "mjs": """
let conversions = 0;
const argument = value => ({ toString() { conversions++; return value; } });
export function malformed_code(input, ctx) { throw ctx.reject(argument("VALID"), "public"); }
export function malformed_message(input, ctx) { throw ctx.reject("VALID", argument("synthetic-private-marker")); }
export function numeric_message(input, ctx) { throw ctx.reject("VALID", 123); }
export function tampered_message(input, ctx) {
  const error = ctx.reject("VALID", "public");
  error.message = argument("synthetic-private-marker");
  throw error;
}
export function tampered_code(input, ctx) {
  const error = ctx.reject("VALID", "public");
  error.appCode = argument("VALID");
  throw error;
}
export function omitted(input, ctx) { throw ctx.reject("VALID"); }
export function explicit_null(input, ctx) { throw ctx.reject("VALID", null); }
export function valid(input, ctx) { throw ctx.reject("VALID", "한글😀"); }
export function recovery() { return { conversions }; }
""",
            "py": """
conversions = 0
class Argument:
    def __init__(self, value): self.value = value
    def __str__(self):
        global conversions
        conversions += 1
        return self.value
def malformed_code(input, ctx): raise ctx.reject(Argument("VALID"), "public")
def malformed_message(input, ctx): raise ctx.reject("VALID", Argument("synthetic-private-marker"))
def numeric_message(input, ctx): raise ctx.reject("VALID", 123)
def tampered_message(input, ctx):
    error = ctx.reject("VALID", "public")
    error.message = Argument("synthetic-private-marker")
    raise error
def tampered_code(input, ctx):
    error = ctx.reject("VALID", "public")
    error.app_code = Argument("VALID")
    raise error
def omitted(input, ctx): raise ctx.reject("VALID")
def explicit_null(input, ctx): raise ctx.reject("VALID", None)
def valid(input, ctx): raise ctx.reject("VALID", "한글😀")
def recovery(input, ctx): return {"conversions": conversions}
""",
        }
        for lang, source in fixtures.items():
            with self.subTest(lang=lang), tempfile.TemporaryDirectory(prefix="aip-worker-reject-") as directory:
                Path(directory, f"probe.{lang}").write_text(source, encoding="utf-8")
                bootstrap = (ROOT / "workers" / f"worker.{lang}").read_text(encoding="utf-8")
                argv = (["node", "--input-type=module", "-e", bootstrap, "--", directory] if lang == "mjs"
                        else [sys.executable, "-P", "-c", bootstrap, directory])
                with subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                      bufsize=0) as worker:
                    def invoke(seq, name):
                        frame = {"type": "invoke", "invoke": seq, "impl": f"probe.{name}", "input": {}, "token": "test"}
                        worker.stdin.write((json.dumps(frame) + "\n").encode())
                        worker.stdin.flush()
                        self.assertTrue(select.select([worker.stdout], [], [], 5)[0], "worker reply timed out")
                        line = worker.stdout.readline()
                        self.assertTrue(line, "worker stopped before replying")
                        return json.loads(line)

                    try:
                        for seq, name in enumerate(("malformed_code", "malformed_message", "numeric_message",
                                                    "tampered_message", "tampered_code"), start=1):
                            with self.subTest(lang=lang, case=name):
                                result = invoke(seq, name)
                                self.assertEqual((result["type"], result["invoke"]), ("done", seq))
                                self.assertNotIn("synthetic-private-marker", json.dumps(result))
                                self.assertEqual(result["error"]["code"], "WIRE.EXTENSION_ERROR")
                                self.assertNotIn("appCode", result["error"])
                        for seq, (name, msg) in enumerate((("omitted", "VALID"), ("explicit_null", "VALID"),
                                                           ("valid", "한글😀")), start=6):
                            with self.subTest(lang=lang, case=name):
                                self.assertEqual(invoke(seq, name), {"type": "done", "invoke": seq, "error": {
                                    "code": "WIRE.EXTENSION_REJECTED", "appCode": "VALID", "message": msg}})
                        self.assertEqual(invoke(9, "recovery"), {"type": "done", "invoke": 9, "output": {"conversions": 0}})
                    finally:
                        worker.kill()
                        worker.wait(timeout=5)


if __name__ == "__main__":
    unittest.main()
