import json
from pathlib import Path
import subprocess
import select
import sys
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]
WORKERS = ROOT.parent.parent / "engine" / "aip-worker" / "workers"
WORKER = WORKERS / "worker.py"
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
export function retry_negative(input, ctx) { throw ctx.retryLater("again", {afterMs: -1}); }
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
def retry_negative(input, ctx): raise ctx.retry_later("again", after_ms=-1)
async def recover(input, ctx):
    try: await ctx.data.aggregate("A", "count", {"value": float("nan")})
    except ValueError: pass
    return await ctx.data.aggregate("A", "count", {})
""",
        }
        for lang, source in fixtures.items():
            with self.subTest(lang=lang), tempfile.TemporaryDirectory(prefix="aip-worker-json-") as directory:
                Path(directory, f"probe.{lang}").write_text(source, encoding="utf-8")
                bootstrap = (WORKERS / f"worker.{lang}").read_text(encoding="utf-8")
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
                        # A negative wait is dropped at the worker, so the server falls back to the default backoff.
                        invoke(50, "retry_negative")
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
                bootstrap = (WORKERS / f"worker.{lang}").read_text(encoding="utf-8")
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


class WorkerAbiParityTest(unittest.TestCase):
    # Same semantic fixture in each language. Only the worker subprocess and
    # a synthetic code-only host peer run; no capability/provider is executed.
    fixtures = {
        "mjs": """
export async function common(input, ctx) {
  const aggregate = await ctx.data.aggregate("R", "count", {value: input.text});
  const oldApply = await ctx.data.apply("R", "mark", ["1", 2]);
  const patch = await ctx.data.apply("R", "patch", ["3"], "patch-key", {name:"new"}, {name:"old"}, {delta:2});
  const read = await ctx.data.read({read:"R",select:["id"]});
  const created = await ctx.data.create("R", {name:"new"}, "create-key");
  const file = await ctx.files.get("docs", "opaque-file");
  const child = await ctx.jobs.run("child", {n:1}, "child-key");
  let refusal;
  try { await ctx.data.aggregate("R", "denied", {}); } catch (error) { refusal = error.code; }
  const value = await ctx.data.aggregate("R", "nullable", {});
  return {aggregate,oldApply,patch,read,created,file,child,refusal,value,job:ctx.job};
}
export function no_job(input, ctx) { return {job:ctx.job}; }
export function unsupported(input, ctx) { return ctx.nonexistent(); }
export async function fallback(input, ctx) {
  try {
    const value = await ctx.data.aggregate("R", "nullable", {});
    return {value: value ?? "fallback"};
  } catch (error) { return {caught: error.code ?? "missing-code"}; }
}
""",
        "py": """
async def common(input, ctx):
    aggregate = await ctx.data.aggregate("R", "count", {"value": input["text"]})
    old_apply = await ctx.data.apply("R", "mark", ["1", 2])
    patch = await ctx.data.apply("R", "patch", ["3"], "patch-key", {"name":"new"}, {"name":"old"}, {"delta":2})
    read = await ctx.data.read({"read":"R","select":["id"]})
    created = await ctx.data.create("R", {"name":"new"}, "create-key")
    file = await ctx.files.get("docs", "opaque-file")
    child = await ctx.jobs.run("child", {"n":1}, "child-key")
    try:
        await ctx.data.aggregate("R", "denied", {})
        refusal = None
    except Exception as error:
        refusal = error.code
    value = await ctx.data.aggregate("R", "nullable", {})
    return dict(aggregate=aggregate,oldApply=old_apply,patch=patch,read=read,created=created,file=file,
                child=child,refusal=refusal,value=value,job=ctx.job)
def no_job(input, ctx): return {"job":ctx.job}
def unsupported(input, ctx): return ctx.nonexistent()
async def fallback(input, ctx):
    try:
        value = await ctx.data.aggregate("R", "nullable", {})
        return {"value": "fallback" if value is None else value}
    except Exception as error:
        return {"caught": getattr(error, "code", None)}
""",
    }

    def _worker(self, lang, directory):
        Path(directory, f"probe.{lang}").write_text(self.fixtures[lang], encoding="utf-8")
        bootstrap = (WORKERS / f"worker.{lang}").read_text(encoding="utf-8")
        argv = (["node", "--input-type=module", "-e", bootstrap, "--", directory] if lang == "mjs"
                else [sys.executable, "-P", "-c", bootstrap, directory])
        return subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, bufsize=0)

    @staticmethod
    def _send(worker, frame):
        worker.stdin.write((json.dumps(frame) + "\n").encode())
        worker.stdin.flush()

    def _receive(self, worker):
        self.assertTrue(select.select([worker.stdout], [], [], 5)[0], "worker reply timed out")
        line = worker.stdout.readline()
        self.assertTrue(line, "worker stopped before replying")
        return json.loads(line)

    def _invoke(self, worker, seq, name, **extra):
        self._send(worker, {"type": "invoke", "invoke": seq, "impl": f"probe.{name}",
                            "input": {"text": "가😀"}, "token": "test-token", **extra})

    def test_common_capability_frames_and_explicit_null_across_worker_languages(self):
        old_result = {"changed": ["1"], "unchanged": ["2"]}
        patch_result = {"changed": ["3"], "unchanged": []}
        read_result = {"rows": [{"id":"3"}]}
        file_result = {"id":"opaque-file","base64":"eA=="}
        fixtures = [
            ("aggregate", "R.count", {"value":"가😀"}, {"value":7}),
            ("apply", "R.mark", {"ids":["1","2"]}, {"value":old_result}),
            ("apply", "R.patch", {"ids":["3"],"key":"patch-key","values":{"name":"new"},
                                  "expect":{"name":"old"},"input":{"delta":2}}, {"value":patch_result}),
            ("read", "R", {"read":"R","select":["id"]}, {"value":read_result}),
            ("create", "R", {"values":{"name":"new"},"key":"create-key"}, {"value":{"created":[{"id":"4"}]}}),
            ("files", "docs", {"action":"get","id":"opaque-file"}, {"value":file_result}),
            ("jobs", "child", {"input":{"n":1},"key":"child-key"}, {"value":{"run":"synthetic"}}),
            ("aggregate", "R.denied", {}, {"error":{"code":"WIRE.ACCESS_NOT_DECLARED"}}),
            ("aggregate", "R.nullable", {}, {"value":None}),
        ]
        job = {"id":"fixture-run","attempt":2}
        for lang in self.fixtures:
            with self.subTest(lang=lang), tempfile.TemporaryDirectory(prefix="aip-worker-abi-") as directory:
                with self._worker(lang, directory) as worker:
                    try:
                        # Late/unmatched replies cannot settle an invocation,
                        # even when malformed. Keep existing ignore behavior.
                        self._send(worker, {"type":"reply","call":999,"value":None})
                        self._send(worker, {"type":"reply","call":999})
                        self._invoke(worker, 1, "common", job=job)
                        for seq, (op, name, inp, reply) in enumerate(fixtures, start=1):
                            self.assertEqual(self._receive(worker), {
                                "type":"call","call":seq,"token":"test-token","op":op,"name":name,"input":inp})
                            frame = {"type":"reply","call":seq,**reply}
                            self._send(worker, frame)
                            if seq == 1:
                                self._send(worker, frame)  # duplicate must remain ignored
                                self._send(worker, {"type":"reply","call":seq})
                        self.assertEqual(self._receive(worker), {"type":"done","invoke":1,"output":{
                            "aggregate":7,"oldApply":old_result,"patch":patch_result,"read":read_result,
                            "created":"4","file":file_result,"child":{"run":"synthetic"},
                            "refusal":"WIRE.ACCESS_NOT_DECLARED","value":None,"job":job}})
                        self._invoke(worker, 2, "no_job")
                        self.assertEqual(self._receive(worker), {"type":"done","invoke":2,"output":{"job":None}})
                        self._invoke(worker, 3, "unsupported")
                        result = self._receive(worker)
                        self.assertEqual((result["type"],result["invoke"],result["error"]["code"]),
                                         ("done",3,"WIRE.EXTENSION_ERROR"))
                        self._invoke(worker, 4, "fallback")
                        self.assertEqual(self._receive(worker), {"type":"call","call":10,"token":"test-token",
                                                                "op":"aggregate","name":"R.nullable","input":{}})
                        self._send(worker, {"type":"reply","call":10,"value":None})
                        self.assertEqual(self._receive(worker), {"type":"done","invoke":4,"output":{"value":"fallback"}})
                    finally:
                        worker.kill()
                        worker.wait(timeout=5)

    def test_malformed_matched_replies_abort_without_synthetic_completion(self):
        malformed = ({}, {"value":None,"error":{"code":"WIRE.ACCESS_NOT_DECLARED"}},
                     {"error":{}}, {"error":{"code":None}}, {"error":{"code":""}})
        for lang in self.fixtures:
            for body in malformed:
                with self.subTest(lang=lang, body=body), tempfile.TemporaryDirectory(prefix="aip-worker-abi-bad-") as directory:
                    with self._worker(lang, directory) as worker:
                        try:
                            self._invoke(worker, 1, "fallback")
                            self.assertEqual(self._receive(worker), {"type":"call","call":1,"token":"test-token",
                                                                    "op":"aggregate","name":"R.nullable","input":{}})
                            self._send(worker, {"type":"reply","call":1,**body})
                            worker.stdin.close()
                            status = worker.wait(timeout=5)
                            output = worker.stdout.read()
                            self.assertEqual((status == 0, output), (False, b""),
                                             "invalid matched reply must be fatal without a synthetic completion")
                        finally:
                            if worker.poll() is None:
                                worker.kill()
                                worker.wait(timeout=5)



class WorkerBusinessRefusalOriginTest(unittest.TestCase):
    def test_only_ctx_reject_is_intentional_business_metadata(self):
        """Ordinary exceptions must not accidentally opt into public appCode/msg."""
        fixtures = {
            "mjs": """
let reads = 0;
export function ordinary() {
  throw Object.assign(new Error("synthetic-private-ordinary"), {
    code: "WIRE.EXTENSION_REJECTED", appCode: "VALID"
  });
}
export function copied(input, ctx) {
  const original = ctx.reject("VALID", "public");
  throw Object.assign(new Error("synthetic-private-copy"), {
    code: original.code, appCode: original.appCode
  });
}
export function getters() {
  throw { code: "WIRE.EXTENSION_REJECTED",
    get appCode() { reads++; return "VALID"; },
    get message() { reads++; return "synthetic-private-getter"; } };
}
export function intentional(input, ctx) { throw ctx.reject("VALID", "한글😀"); }
export function fallback(input, ctx) { throw ctx.reject("VALID"); }
export function retry(input, ctx) { throw ctx.retryLater("wait", {afterMs: 2500}); }
export function recovery() { return {reads}; }
""",
            "py": """
reads = 0
def ordinary(input, ctx):
    error = RuntimeError("synthetic-private-ordinary")
    error.code = "WIRE.EXTENSION_REJECTED"
    error.app_code = "VALID"
    error.message = "synthetic-private-ordinary"
    raise error
def copied(input, ctx):
    original = ctx.reject("VALID", "public")
    error = RuntimeError("synthetic-private-copy")
    error.code = original.code
    error.app_code = original.app_code
    error.message = "synthetic-private-copy"
    raise error
class OrdinaryError(RuntimeError):
    code = "WIRE.EXTENSION_REJECTED"
    @property
    def app_code(self):
        global reads
        reads += 1
        return "VALID"
    @property
    def message(self):
        global reads
        reads += 1
        return "synthetic-private-getter"
def getters(input, ctx): raise OrdinaryError("synthetic-private-getter")
def intentional(input, ctx): raise ctx.reject("VALID", "한글😀")
def fallback(input, ctx): raise ctx.reject("VALID")
def retry(input, ctx): raise ctx.retry_later("wait", after_ms=2500)
def recovery(input, ctx): return {"reads": reads}
""",
        }
        for lang, source in fixtures.items():
            with self.subTest(lang=lang), tempfile.TemporaryDirectory(prefix="aip-worker-origin-") as directory:
                Path(directory, f"probe.{lang}").write_text(source, encoding="utf-8")
                bootstrap = (WORKERS / f"worker.{lang}").read_text(encoding="utf-8")
                argv = (["node", "--input-type=module", "-e", bootstrap, "--", directory] if lang == "mjs"
                        else [sys.executable, "-P", "-c", bootstrap, directory])
                with subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                      bufsize=0) as worker:
                    def invoke(seq, name):
                        frame = {"type":"invoke", "invoke":seq, "impl":f"probe.{name}", "input":{}, "token":"test"}
                        worker.stdin.write((json.dumps(frame)+"\n").encode())
                        worker.stdin.flush()
                        self.assertTrue(select.select([worker.stdout], [], [], 5)[0], "worker reply timed out")
                        return json.loads(worker.stdout.readline())

                    try:
                        for seq, name in enumerate(("ordinary", "copied", "getters"), start=1):
                            with self.subTest(lang=lang, case=name):
                                result = invoke(seq, name)
                                self.assertEqual((result["type"], result["invoke"]), ("done", seq))
                                self.assertEqual(result["error"]["code"], "WIRE.EXTENSION_ERROR")
                                self.assertNotIn("appCode", result["error"])
                                # Python's existing generic internal diagnostic may
                                # retain ordinary text; this test is not public HTTP.
                                if lang == "mjs":
                                    self.assertNotIn("synthetic-private-", json.dumps(result))
                        for seq, name, message in ((4,"intentional","한글😀"), (5,"fallback","VALID")):
                            with self.subTest(lang=lang, case=name):
                                self.assertEqual(invoke(seq, name), {"type":"done", "invoke":seq, "error":{
                                    "code":"WIRE.EXTENSION_REJECTED", "appCode":"VALID", "message":message}})
                        retry = invoke(6, "retry")
                        self.assertEqual(retry["error"]["code"], "WIRE.RETRY_LATER")
                        self.assertEqual(retry["error"]["afterMs"], 2500)
                        self.assertEqual(invoke(7, "recovery"), {"type":"done", "invoke":7, "output":{"reads":0}})
                    finally:
                        worker.kill()
                        worker.wait(timeout=5)


class ExtensionAbiTest(unittest.TestCase):
    """EXEC-01: the extension ABI declaration. The same fixture runs in both official workers: a module without the declaration
    (every extension written before it existed) and one declaring ABI 1 run and see `ctx.abi == 1`; a module that needs a newer
    major, or declares a malformed value, is refused before its function runs, with one fixed code and no module detail; an
    extension that throws the refusal code itself is only an ordinary error; the worker stays usable afterwards."""

    declared = {"legacy": None, "one": "1", "future": "2", "huge": "9007199254740993", "zero": "0", "negative": "-1", "float": "1.5",
                "text": '"1"', "null": "NULL", "bool": "TRUE"}
    modules = {
        "mjs": lambda name, value: ("" if value is None else f"export const aipAbi = {value.replace('NULL', 'null').replace('TRUE', 'true')};\n") + f"""
import fs from "node:fs";
export function run(input, ctx) {{
  fs.appendFileSync(input.marker, "{name}\\n");
  return {{ name: "{name}", abi: ctx.abi }};
}}
""",
        "py": lambda name, value: ("" if value is None else f"AIP_ABI = {value.replace('NULL', 'None').replace('TRUE', 'True')}\n") + f"""
def run(input, ctx):
    with open(input["marker"], "a", encoding="utf-8") as handle:
        handle.write("{name}\\n")
    return {{"name": "{name}", "abi": ctx.abi}}
""",
    }
    spoof = {
        "mjs": 'export function run(input, ctx) { throw Object.assign(new Error("spoof"), { code: "WIRE.EXTENSION_ABI_UNSUPPORTED" }); }\n',
        "py": 'def run(input, ctx):\n    raise __import__("builtins").Exception("spoof")\n\n\ndef raised(input, ctx):\n    raise ctx_error(ctx)\n\n\ndef ctx_error(ctx):\n    from_worker = type(ctx.retry_later("x"))\n    return from_worker("WIRE.EXTENSION_ABI_UNSUPPORTED")\n',
    }

    def _worker(self, lang, directory):
        bootstrap = (WORKERS / f"worker.{lang}").read_text(encoding="utf-8")
        argv = (["node", "--input-type=module", "-e", bootstrap, "--", directory] if lang == "mjs"
                else [sys.executable, "-P", "-c", bootstrap, directory])
        return subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, bufsize=0)

    def _invoke(self, worker, seq, impl, marker):
        worker.stdin.write((json.dumps({"type": "invoke", "invoke": seq, "impl": impl, "input": {"marker": marker}, "token": "t"}) + "\n").encode())
        worker.stdin.flush()
        self.assertTrue(select.select([worker.stdout], [], [], 10)[0], "worker reply timed out")
        line = worker.stdout.readline()
        self.assertTrue(line, "worker stopped before replying")
        return json.loads(line)

    def test_declared_abi_is_checked_before_the_function_runs_in_both_languages(self):
        results = {}
        for lang in self.modules:
            with self.subTest(lang=lang), tempfile.TemporaryDirectory(prefix="aip-worker-abi-decl-") as directory:
                marker = str(Path(directory, "ran.txt"))
                suffix = "mjs" if lang == "mjs" else "py"
                for name, value in self.declared.items():
                    Path(directory, f"m_{name}.{suffix}").write_text(self.modules[lang](name, value), encoding="utf-8")
                Path(directory, f"spoof.{suffix}").write_text(self.spoof[lang], encoding="utf-8")
                outcomes = {}
                with self._worker(lang, directory) as worker:
                    try:
                        for seq, name in enumerate(self.declared, start=1):
                            outcomes[name] = self._invoke(worker, seq, f"m_{name}.run", marker)
                        spoof = self._invoke(worker, 100, "spoof.run", marker)
                        # still usable after every refusal
                        after = self._invoke(worker, 101, "m_one.run", marker)
                    finally:
                        worker.kill()
                        worker.wait(timeout=5)
                ran = Path(marker).read_text(encoding="utf-8").split() if Path(marker).exists() else []
                self.assertEqual(ran, ["legacy", "one", "one"], f"{lang}: only supported modules may run (the last is the recovery call)")
                for name in ("legacy", "one"):
                    self.assertEqual(outcomes[name]["output"], {"name": name, "abi": 1}, f"{lang} {name}")
                for name in self.declared:
                    if name in ("legacy", "one"):
                        continue
                    done = outcomes[name]
                    self.assertEqual(done["error"], {"code": "WIRE.EXTENSION_ABI_UNSUPPORTED", "message": "extension ABI unsupported"},
                                     f"{lang} {name}: {done}")
                    self.assertNotIn("output", done)
                    self.assertNotIn(name, json.dumps(done["error"]))
                # An extension cannot forge the refusal.
                self.assertEqual(spoof["error"]["code"], "WIRE.EXTENSION_ERROR", f"{lang}: {spoof}")
                self.assertEqual(after["output"], {"name": "one", "abi": 1})
                results[lang] = {name: (o.get("output"), (o.get("error") or {}).get("code")) for name, o in outcomes.items()}
        # Identical observable results in Node and Python.
        self.assertEqual(results["mjs"], results["py"])

    def test_python_extension_raising_the_refusal_code_is_an_ordinary_error(self):
        with tempfile.TemporaryDirectory(prefix="aip-worker-abi-forge-") as directory:
            Path(directory, "forge.py").write_text(
                "async def run(input, ctx):\n    raise ctx_error(ctx)\n\n\ndef ctx_error(ctx):\n"
                "    error = ctx.retry_later('x')\n    error.code = 'WIRE.EXTENSION_ABI_UNSUPPORTED'\n    return error\n", encoding="utf-8")
            with self._worker("py", directory) as worker:
                try:
                    done = self._invoke(worker, 1, "forge.run", str(Path(directory, "m")))
                finally:
                    worker.kill()
                    worker.wait(timeout=5)
            self.assertEqual(done["error"]["code"], "WIRE.EXTENSION_ERROR", done)


SCHEMA_PATH = ROOT.parents[1] / "spec" / "extension-abi.frames.json"


def _field_ok(value, kind):
    if kind.startswith("const:"):
        return value == kind[len("const:"):]
    if kind == "uint":
        return type(value) is int and value >= 0
    if kind == "string":
        return type(value) is str
    if kind == "object":
        return type(value) is dict
    if kind == "bool":
        return type(value) is bool
    return kind == "any"


def frame_violations(frame, spec):
    """Reasons `frame` does not match one entry of spec/extension-abi.frames.json (empty when it does)."""
    out = []
    if type(frame) is not dict:
        return ["not an object"]
    for field, kind in spec["required"].items():
        if field not in frame:
            out.append(f"missing {field}")
        elif not _field_ok(frame[field], kind):
            out.append(f"{field} is not {kind}")
    for field, kind in spec.get("optional", {}).items():
        if field in frame and not _field_ok(frame[field], kind):
            out.append(f"{field} is not {kind}")
    if spec.get("oneOf") and sum(all(k in frame for k in group) for group in spec["oneOf"]) != 1:
        out.append(f"exactly one of {spec['oneOf']} must be present")
    if spec.get("closed"):
        allowed = set(spec["required"]) | set(spec.get("optional", {}))
        out += [f"unexpected field {k}" for k in frame if k not in allowed]
    if "error" in spec and type(frame.get("error")) is dict:
        out += [f"error.{v}" for v in frame_violations(frame["error"], {"closed": False, **spec["error"]})]
    return out


class ExtensionAbiContractTest(unittest.TestCase):
    """FINAL-13: product/EXTENSION-ABI.md against what the official workers really do. The frames the workers write must match the
    schema in spec/extension-abi.frames.json, the `ctx` members each worker really exposes must be exactly the documented stable,
    experimental and internal sets, and a frame the host never sends (unknown type) must stop the worker instead of being skipped,
    while fields a newer host adds to a known frame are ignored."""

    schema = json.loads(SCHEMA_PATH.read_text(encoding="utf-8"))
    probes = {
        "mjs": """
export async function surface(input, ctx) {
  const paths = [];
  const walk = (value, prefix) => {
    for (const key of Object.keys(value)) {
      const v = value[key], p = prefix ? `${prefix}.${key}` : key;
      if (v !== null && typeof v === "object") walk(v, p); else paths.push(p);
    }
  };
  walk(ctx, "");
  return { paths: paths.sort() };
}
export async function all_calls(input, ctx) {
  const t = async (fn) => { try { await fn(); } catch (error) { /* only the frames matter */ } };
  await t(() => ctx.data.aggregate("R", "n", { a: 1 }));
  await t(() => ctx.data.apply("R", "t", [1], "k", { a: 1 }, { a: 0 }, { q: 1 }));
  await t(() => ctx.data.read({ read: "R", select: ["id"] }));
  await t(() => ctx.data.create("R", { a: 1 }, "k"));
  await t(() => ctx.http.call("e", { a: 1 }, "k"));
  await t(async () => { for await (const f of ctx.http.stream("e", { a: 1 }, "k")) { void f; } });
  await t(async () => { for await (const f of ctx.model.stream("m", { messages: [] }, "k")) { void f; } });
  await t(() => ctx.stream.emit({ a: 1 }));
  await t(() => ctx.webhooks.deliver("w", "https://x.example", { a: 1 }, "k"));
  await t(() => ctx.files.put("b", { name: "n" }, "k"));
  await t(() => ctx.files.get("b", "i"));
  await t(() => ctx.events.publish("s", "k", { a: 1 }));
  await t(() => ctx.messages.publish("q", { a: 1 }, "k"));
  await t(() => ctx.jobs.run("j", { a: 1 }, "k"));
  await t(() => ctx.mongo.find("c", {}, undefined, 1));
  await t(() => ctx.mongo.insertOne("c", { a: 1 }, { key: "k" }));
  await t(() => ctx.redis.get("k"));
  await t(() => ctx.redis.setEx("k", "v", 5, { key: "k" }));
  return { done: true };
}
export function plain(input, ctx) { throw new Error("secret detail"); }
export function business(input, ctx) { throw ctx.reject("NOT_READY", "Not ready"); }
export function later(input, ctx) { throw ctx.retryLater("wait", { afterMs: 5 }); }
export function ok(input, ctx) { return { echo: input.n }; }
""",
        "py": """
def surface(input, ctx):
    paths = []
    def walk(value, prefix):
        for key in dir(value):
            if key.startswith("_"):
                continue
            v = getattr(value, key)
            if v is ctx:
                continue
            p = prefix + "." + key if prefix else key
            if callable(v) or v is None or isinstance(v, (bool, int, float, str)):
                paths.append(p)
            else:
                walk(v, p)
    walk(ctx, "")
    return {"paths": sorted(paths)}

async def all_calls(input, ctx):
    async def t(fn):
        try:
            await fn()
        except Exception:
            pass
    async def drain(stream):
        async for _ in stream:
            pass
    await t(lambda: ctx.data.aggregate("R", "n", {"a": 1}))
    await t(lambda: ctx.data.apply("R", "t", [1], "k", {"a": 1}, {"a": 0}, {"q": 1}))
    await t(lambda: ctx.data.read({"read": "R", "select": ["id"]}))
    await t(lambda: ctx.data.create("R", {"a": 1}, "k"))
    await t(lambda: ctx.http.call("e", {"a": 1}, "k"))
    await t(lambda: drain(ctx.http.stream("e", {"a": 1}, "k")))
    await t(lambda: drain(ctx.model.stream("m", {"messages": []}, "k")))
    await t(lambda: ctx.stream.emit({"a": 1}))
    await t(lambda: ctx.webhooks.deliver("w", "https://x.example", {"a": 1}, "k"))
    await t(lambda: ctx.files.put("b", {"name": "n"}, "k"))
    await t(lambda: ctx.files.get("b", "i"))
    await t(lambda: ctx.events.publish("s", "k", {"a": 1}))
    await t(lambda: ctx.messages.publish("q", {"a": 1}, "k"))
    await t(lambda: ctx.jobs.run("j", {"a": 1}, "k"))
    await t(lambda: ctx.mongo.find("c", {}, None, 1))
    await t(lambda: ctx.mongo.insert_one("c", {"a": 1}, False, "k"))
    await t(lambda: ctx.redis.get("k"))
    await t(lambda: ctx.redis.set_ex("k", "v", 5, False, "k"))
    return {"done": True}

def plain(input, ctx):
    raise Exception("secret detail")

def business(input, ctx):
    raise ctx.reject("NOT_READY", "Not ready")

def later(input, ctx):
    raise ctx.retry_later("wait", after_ms=5)

def ok(input, ctx):
    return {"echo": input["n"]}
""",
    }

    def _worker(self, lang, directory):
        Path(directory, f"probe.{lang}").write_text(self.probes[lang], encoding="utf-8")
        bootstrap = (WORKERS / f"worker.{lang}").read_text(encoding="utf-8")
        argv = (["node", "--input-type=module", "-e", bootstrap, "--", directory] if lang == "mjs"
                else [sys.executable, "-P", "-c", bootstrap, directory])
        return subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, bufsize=0)

    @staticmethod
    def _send(worker, frame):
        worker.stdin.write((json.dumps(frame) + "\n").encode())
        worker.stdin.flush()

    def _next(self, worker):
        self.assertTrue(select.select([worker.stdout], [], [], 10)[0], "worker reply timed out")
        line = worker.stdout.readline()
        return json.loads(line) if line else None

    def _run(self, worker, seq, fn, input_value=None, **invoke_extra):
        """Invoke one function and answer its calls like a host; returns (call frames, done frame)."""
        self._send(worker, {"type": "invoke", "invoke": seq, "impl": f"probe.{fn}", "input": input_value or {}, "token": "t", **invoke_extra})
        calls = []
        while (frame := self._next(worker)) is not None:
            if frame.get("type") == "done":
                return calls, frame
            self.assertEqual(frame.get("type"), "call", frame)
            calls.append(frame)
            action = (frame.get("input") or {}).get("action")
            value = {"handle": "h"} if action == "open" else {"done": True, "summary": {}} if action == "next" else {}
            # `extra` fields on a reply are what a newer host may add: they must be ignored.
            self._send(worker, {"type": "reply", "call": frame["call"], "value": value, "hostNote": "ignored"})
        self.fail("worker ended without a done frame")

    def test_every_frame_a_worker_writes_matches_the_documented_schema(self):
        frames = self.schema["frames"]
        for lang in ("mjs", "py"):
            with self.subTest(lang=lang), tempfile.TemporaryDirectory(prefix="aip-abi-contract-") as directory:
                with self._worker(lang, directory) as worker:
                    try:
                        calls, done = self._run(worker, 1, "all_calls", futureField={"ignored": True})
                        dones = [done] + [self._run(worker, seq, fn, {"n": 1})[1] for seq, fn in enumerate(("ok", "plain", "business", "later"), start=2)]
                    finally:
                        worker.kill()
                        worker.wait(timeout=5)
                for call in calls:
                    self.assertEqual(frame_violations(call, frames["call"]), [], f"{lang} call {call}")
                self.assertEqual(sorted({c["op"] for c in calls}), sorted(self.schema["ops"]), f"{lang}: the ops the worker sends are the documented ops")
                self.assertEqual([c["call"] for c in calls], list(range(1, len(calls) + 1)), f"{lang}: call ids count up from 1")
                for frame in dones:
                    self.assertEqual(frame_violations(frame, frames["done"]), [], f"{lang} done {frame}")
                self.assertEqual(dones[1]["output"], {"echo": 1})
                self.assertEqual(dones[2]["error"]["code"], "WIRE.EXTENSION_ERROR")
                self.assertEqual((dones[3]["error"]["code"], dones[3]["error"]["appCode"], dones[3]["error"]["message"]),
                                 ("WIRE.EXTENSION_REJECTED", "NOT_READY", "Not ready"))
                self.assertEqual((dones[4]["error"]["code"], dones[4]["error"]["afterMs"]), ("WIRE.RETRY_LATER", 5))
                # The schema rejects what it must: a done with both, with neither, or a call with an extra field.
                self.assertTrue(frame_violations({"type": "done", "invoke": 1}, frames["done"]))
                self.assertTrue(frame_violations({"type": "done", "invoke": 1, "output": 1, "error": {"code": "x"}}, frames["done"]))
                self.assertTrue(frame_violations({**calls[0], "extra": 1}, frames["call"]))

    def test_the_ctx_members_each_worker_exposes_are_exactly_the_documented_ones(self):
        tiers = self.schema["ctx"]["tiers"]
        for lang, key in (("mjs", "node"), ("py", "python")):
            with self.subTest(lang=lang), tempfile.TemporaryDirectory(prefix="aip-abi-surface-") as directory:
                with self._worker(lang, directory) as worker:
                    try:
                        _, done = self._run(worker, 1, "surface")
                    finally:
                        worker.kill()
                        worker.wait(timeout=5)
                actual = done["output"]["paths"]
                documented = [path for tier in tiers.values() for path in tier[key]]
                self.assertEqual(len(documented), len(set(documented)), f"{key}: a member is listed in two tiers")
                self.assertEqual(sorted(actual), sorted(documented),
                                 f"{key}: ctx changed; classify the new or removed member in spec/extension-abi.frames.json and product/EXTENSION-ABI.md")
        # Both runtimes expose the same members under their own naming (camelCase vs snake_case; Python cannot call a method `del`).
        def squash(name):
            return {"redis.del": "redis.delete"}.get(name, name).replace("_", "").lower()
        for tier in ("stable", "experimental"):
            self.assertEqual(sorted(map(squash, tiers[tier]["node"])), sorted(map(squash, tiers[tier]["python"])),
                             f"{tier}: Node and Python differ beyond naming")
        # The shipped type declarations name every stable and experimental member.
        node_types = (WORKERS / "ctx.d.ts").read_text(encoding="utf-8")
        python_types = (WORKERS / "aip_ctx.py").read_text(encoding="utf-8")
        for tier in ("stable", "experimental"):
            for lang, text in (("node", node_types), ("python", python_types)):
                for path in tiers[tier][lang]:
                    self.assertRegex(text, r"\b" + path.split(".")[-1] + r"\b", f"{lang} type declaration does not mention {path}")

    def test_the_host_never_sends_an_unknown_frame_type_and_a_worker_refuses_one(self):
        for lang in ("mjs", "py"):
            for bad in ({"type": "cancel", "invoke": 1}, {"call": 1}, {"type": 7}, [1, 2], None):
                with self.subTest(lang=lang, frame=bad), tempfile.TemporaryDirectory(prefix="aip-abi-unknown-") as directory:
                    with self._worker(lang, directory) as worker:
                        try:
                            self._send(worker, bad)
                            self.assertTrue(select.select([worker.stdout], [], [], 10)[0] or worker.poll() is not None, "worker neither answered nor stopped")
                            out = worker.stdout.read()
                            status = worker.wait(timeout=10)
                        finally:
                            worker.kill()
                    self.assertEqual(out, b"", f"a frame the worker does not know must not produce output: {out!r}")
                    self.assertNotEqual(status, 0, "the worker must stop instead of skipping the frame")

    def test_fields_a_newer_host_adds_to_known_frames_are_ignored(self):
        for lang in ("mjs", "py"):
            with self.subTest(lang=lang), tempfile.TemporaryDirectory(prefix="aip-abi-additive-") as directory:
                with self._worker(lang, directory) as worker:
                    try:
                        _, done = self._run(worker, 1, "ok", {"n": 7}, hostVersion=2, scheduling={"priority": 1})
                    finally:
                        worker.kill()
                        worker.wait(timeout=5)
                self.assertEqual(done["output"], {"echo": 7})


if __name__ == "__main__":
    unittest.main()
