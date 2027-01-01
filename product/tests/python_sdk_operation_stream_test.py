"""Real loopback tests for the typed `operation stream` iterators (sync and async)."""
import asyncio
import contextlib
import copy
import http.server
import json
import os
import sys
import threading
import time
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "python"))
from aip_sdk import AipError, ExtensionRejected, connect
from aip_sdk._operation_stream import OperationStream

FP = "a" * 64
DEPS = {"worker": [], "authorization": ["database", "principal", "deployment"]}
CATALOG = {
    "ok": True, "catalogVersion": "aip-capabilities/1", "contractFingerprint": FP, "idWire": "safe-number-v13",
    "operations": {
        "chat": {"lifetime": "stream", "effect": "none", "deadlineMs": 30000, "dependencies": DEPS, "maxChunks": 3, "maxBytes": 1000,
                 "input": {"prompt": {"type": "Text", "nullable": False}},
                 "chunk": {"text": {"type": "Text", "nullable": False}},
                 "output": {"tokens": {"type": "Int", "nullable": False}}},
        "length": {"lifetime": "sync", "effect": "none", "deadlineMs": 2000, "dependencies": DEPS,
                   "input": {"text": {"type": "Text", "nullable": False}}, "output": {"length": {"type": "Int", "nullable": False}}},
    },
}


def chunk(seq, text):
    return f"event: chunk\ndata: {json.dumps({'seq': seq, 'chunk': {'text': text}}, ensure_ascii=False)}\n\n".encode()


def done(output, chunks, **extra):
    return ("event: done\ndata: " + json.dumps({"ok": True, "output": output, "chunks": chunks, "contractFingerprint": FP, **extra}) + "\n\n").encode()


def failed(code):
    return ("event: error\ndata: " + json.dumps({"ok": False, "code": code, "msg": code}) + "\n\n").encode()


class Pause:
    """A deterministic test-owned barrier before the first stream chunk."""
    def __init__(self):
        self.entered = threading.Event()
        self.release = threading.Event()


class Server:
    def __init__(self, responses):
        self.responses = list(responses)
        self.calls = []
        self.disconnected = threading.Event()
        self.stream_started = threading.Event()

    @contextlib.contextmanager
    def open(self):
        outer = self

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *_):
                pass

            def reply_json(self, body):
                raw = json.dumps(body).encode()
                self.send_response(200)
                self.send_header("content-type", "application/json")
                self.send_header("content-length", str(len(raw)))
                self.end_headers()
                self.wfile.write(raw)

            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                outer.calls.append((self.path, {k.lower(): v for k, v in self.headers.items()}, body))
                if self.path == "/session":
                    return self.reply_json({"ok": True, "principal": {"actorId": "1"}, "remainingMs": 30000})
                if self.path == "/capabilities":
                    return self.reply_json(CATALOG)
                if self.path != "/operation/stream":
                    return self.send_error(404)
                status, headers, parts = outer.responses.pop(0)
                self.send_response(status)
                for k, v in headers.items():
                    self.send_header(k, str(v))
                self.send_header("connection", "close")
                self.end_headers()
                outer.stream_started.set()
                try:
                    for part in parts:
                        if isinstance(part, Pause):
                            part.entered.set()
                            if not part.release.wait(5):
                                break
                            continue
                        if part == "hold":
                            # Keep the connection open until the client goes away.
                            self.connection.settimeout(5)
                            try:
                                if self.connection.recv(1) == b"":
                                    outer.disconnected.set()
                            except OSError:
                                outer.disconnected.set()
                            break
                        self.wfile.write(part)
                        self.wfile.flush()
                except (BrokenPipeError, ConnectionResetError):
                    outer.disconnected.set()
                self.close_connection = True

        httpd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        thread = threading.Thread(target=httpd.serve_forever, kwargs={"poll_interval": 0.02}, daemon=True)
        thread.start()
        try:
            yield f"http://127.0.0.1:{httpd.server_port}"
        finally:
            httpd.shutdown()
            httpd.server_close()
            thread.join(1)


def sse(*parts):
    return 200, {"content-type": "text/event-stream"}, list(parts)


class OperationStreamTests(unittest.TestCase):
    def drain(self, stream):
        return [part for part in stream]

    def assert_fails(self, stream, code):
        with self.assertRaises(AipError) as error:
            self.drain(stream)
        self.assertEqual(error.exception.code, code)
        return error.exception

    def test_typed_chunks_in_order_then_the_validated_output(self):
        server = Server([sse(b": keepalive\n\n", chunk(1, "안"), chunk(2, "녕"), done({"tokens": 2}, 2))])
        with server.open() as url:
            client = connect(url, "tok", FP)
            stream = client.stream("chat", {"prompt": "hi"})
            with self.assertRaises(AipError) as early:
                stream.result
            self.assertEqual(early.exception.code, "CLIENT.STREAM_UNFINISHED")
            self.assertEqual(self.drain(stream), [{"text": "안"}, {"text": "녕"}])
            self.assertEqual(stream.result, {"tokens": 2})
            self.assertEqual(stream.chunk_count, 2)
        path, headers, body = server.calls[-1]
        self.assertEqual(path, "/operation/stream")
        self.assertEqual(body, {"operation": "chat", "input": {"prompt": "hi"}})
        self.assertEqual(headers["authorization"], "Bearer tok")
        self.assertEqual(headers["x-aip-contract"], FP)
        self.assertEqual(headers["accept"], "text/event-stream")

    def test_unpinned_rediscovery_before_iteration_refuses_old_stream(self):
        server = Server([])
        with server.open() as url:
            client = connect(url, "tok")
            stream = client.stream("chat", {"prompt": "hi"})
            from unittest.mock import patch
            other = copy.deepcopy(CATALOG)
            other["contractFingerprint"] = "c" * 64
            with patch.dict(CATALOG, other, clear=True):
                client.discover()
            self.assertEqual(client.contract_fingerprint, "c" * 64)
            self.assert_fails(stream, "WIRE.CONTRACT_MISMATCH")
        self.assertNotIn("/operation/stream", [path for path, _, _ in server.calls])

    def test_result_and_descriptor_are_owned_snapshots(self):
        from types import SimpleNamespace
        descriptor = {"chunk": {"text": {"type": "Text"}}, "output": {"nested": {"type": "Json"}}, "maxChunks": 3}
        client = SimpleNamespace(contract_fingerprint=FP, _id_wire="safe-number-v13", _token="tok")
        stream = OperationStream(client, "chat", {"prompt": "hi"}, descriptor, 0)
        descriptor["chunk"]["text"]["type"] = "Int"
        self.assertEqual(stream._descriptor["chunk"]["text"]["type"], "Text")
        # Isolate the result accessor from transport and generated descriptors.
        stream._output = {"nested": {"items": [{"value": 1}]}}
        returned = stream.result
        returned["nested"]["items"][0]["value"] = 2
        self.assertEqual(stream.result, {"nested": {"items": [{"value": 1}]}})

    def test_terminal_error_keeps_the_server_code_and_gives_no_result(self):
        server = Server([sse(chunk(1, "a"), failed("WIRE.UNAUTHENTICATED"))])
        with server.open() as url:
            stream = connect(url, "tok", FP).stream("chat", {"prompt": "hi"})
            self.assertEqual(next(iter(stream)), {"text": "a"})
            with self.assertRaises(AipError) as error:
                next(stream)
            self.assertEqual(error.exception.code, "WIRE.UNAUTHENTICATED")
            with self.assertRaises(AipError) as unfinished:
                stream.result
            self.assertEqual(unfinished.exception.code, "CLIENT.STREAM_UNFINISHED")

    def test_a_stream_without_a_terminal_frame_is_truncated(self):
        server = Server([sse(chunk(1, "a"), chunk(2, "b"))])
        with server.open() as url:
            stream = connect(url, "tok", FP).stream("chat", {"prompt": "hi"})
            seen = []
            with self.assertRaises(AipError) as error:
                for part in stream:
                    seen.append(part)
            self.assertEqual(error.exception.code, "CLIENT.STREAM_TRUNCATED")
            self.assertEqual(seen, [{"text": "a"}, {"text": "b"}])

    def test_refusals_before_the_stream_are_ordinary_json_failures(self):
        raw = json.dumps({"ok": False, "code": "WIRE.ACCESS_DENIED", "requestId": "req_12345678", "retry": "never"}).encode()
        server = Server([(200, {"content-type": "application/json", "content-length": len(raw)}, [raw])])
        with server.open() as url:
            error = self.assert_fails(connect(url, "tok", FP).stream("chat", {"prompt": "hi"}), "WIRE.ACCESS_DENIED")
            self.assertEqual(error.request_id, "req_12345678")

    def test_frames_that_break_the_contract_are_protocol_errors(self):
        extra = ("event: chunk\ndata: " + json.dumps({"seq": 1, "chunk": {"text": "a", "extra": 1}}) + "\n\n").encode()
        cases = {
            "wrong chunk type": [chunk(1, 42)],
            "extra chunk field": [extra],
            "out of order": [chunk(2, "a")],
            "repeated seq": [chunk(1, "a"), chunk(1, "b")],
            "over maxChunks": [chunk(1, "a"), chunk(2, "b"), chunk(3, "c"), chunk(4, "d")],
            "wrong chunk count": [chunk(1, "a"), done({"tokens": 1}, 5)],
            "wrong output type": [chunk(1, "a"), done({"tokens": "many"}, 1)],
            "other contract": [chunk(1, "a"), done({"tokens": 1}, 1, contractFingerprint="c" * 64)],
            "frame after terminal": [done({"tokens": 0}, 0), chunk(1, "late")],
            "unknown event": [b"event: weird\ndata: {}\n\n"],
            "not json": [b"event: chunk\ndata: nope\n\n"],
        }
        for name, parts in cases.items():
            server = Server([sse(*parts)])
            with server.open() as url:
                with self.subTest(name):
                    self.assert_fails(connect(url, "tok", FP).stream("chat", {"prompt": "hi"}), "CLIENT.PROTOCOL_ERROR")

    def test_the_call_is_checked_before_anything_is_sent(self):
        server = Server([])
        with server.open() as url:
            client = connect(url, "tok", FP)
            with self.assertRaises(AipError) as bad:
                client.stream("chat", ["not", "an", "object"])
            self.assertEqual(bad.exception.code, "WIRE.BAD_VALUE")
            with self.assertRaises(AipError) as unrepresentable:
                client.stream("chat", {"prompt": float("nan")})
            self.assertEqual(unrepresentable.exception.code, "WIRE.BAD_VALUE")
            with self.assertRaises(AipError) as missing:
                client.stream("nope", {})
            self.assertEqual(missing.exception.code, "WIRE.NOT_EXPOSED")
            with self.assertRaises(AipError) as sync:
                client.stream("length", {"text": "a"})
            self.assertEqual(sync.exception.code, "CLIENT.NOT_STREAM")
            with self.assertRaises(AipError) as only:
                client.operation("chat", {"prompt": "x"})
            self.assertEqual(only.exception.code, "CLIENT.STREAM_ONLY")
            with self.assertRaises(AipError) as durable:
                client.jobs.enqueue("chat", {"prompt": "x"}, "key-123456")
            self.assertEqual(durable.exception.code, "CLIENT.NOT_DURABLE")
        self.assertNotIn("/operation/stream", [path for path, _, _ in server.calls])

    def test_closing_a_half_read_stream_disconnects_so_the_server_cancels(self):
        server = Server([sse(chunk(1, "a"), "hold")])
        with server.open() as url:
            stream = connect(url, "tok", FP).stream("chat", {"prompt": "hi"})
            self.assertEqual(next(iter(stream)), {"text": "a"})
            stream.close()
            self.assertTrue(server.disconnected.wait(5), "the server saw the client go away")
            with self.assertRaises(StopIteration):
                next(stream)
            with self.assertRaises(AipError) as unfinished:
                stream.result
            self.assertEqual(unfinished.exception.code, "CLIENT.STREAM_UNFINISHED")

    def test_close_from_another_thread_interrupts_a_blocked_read(self):
        server = Server([sse(chunk(1, "a"), "hold")])
        with server.open() as url:
            stream = connect(url, "tok", FP).stream("chat", {"prompt": "hi"})
            self.assertEqual(next(iter(stream)), {"text": "a"})
            threading.Timer(0.2, stream.close).start()
            started = time.monotonic()
            self.assertEqual(list(stream), [])
            self.assertLess(time.monotonic() - started, 4)
            self.assertTrue(server.disconnected.wait(5))

    def test_async_iteration_and_early_aclose(self):
        async def run(url, server):
            client = connect(url, "tok", FP)
            seen = []
            async with client.astream("chat", {"prompt": "hi"}) as stream:
                async for part in stream:
                    seen.append(part)
                self.assertEqual(stream.result, {"tokens": 1})
            self.assertEqual(seen, [{"text": "a"}])
            stream = client.astream("chat", {"prompt": "hi"})
            async for part in stream:
                self.assertEqual(part, {"text": "x"})
                break
            await stream.aclose()
            self.assertTrue(await asyncio.to_thread(server.disconnected.wait, 5))

        server = Server([sse(chunk(1, "a"), done({"tokens": 1}, 1)), sse(chunk(1, "x"), "hold")])
        with server.open() as url:
            asyncio.run(run(url, server))


class OperationStreamTerminalTests(unittest.TestCase):
    def assert_unfinished(self, stream):
        with self.assertRaises(AipError) as raised:
            stream.result
        self.assertEqual(raised.exception.code, "CLIENT.STREAM_UNFINISHED")

    def test_late_frame_cannot_leave_successful_result(self):
        server = Server([sse(done({"tokens": 0}, 0), chunk(1, "late"))])
        with server.open() as url:
            stream = connect(url, "tok", FP).stream("chat", {"prompt": "hi"})
            with self.assertRaises(AipError) as raised:
                list(stream)
            self.assertEqual(raised.exception.code, "CLIENT.PROTOCOL_ERROR")
            self.assert_unfinished(stream)

    def test_short_framed_body_cannot_leave_successful_result(self):
        terminal = done({"tokens": 0}, 0)
        server = Server([(200, {"content-type": "text/event-stream",
                                "content-length": len(terminal) + 10}, [terminal])])
        with server.open() as url:
            stream = connect(url, "tok", FP).stream("chat", {"prompt": "hi"})
            with self.assertRaises(AipError) as raised:
                list(stream)
            self.assertEqual(raised.exception.code, "CLIENT.NETWORK_ERROR")
            self.assert_unfinished(stream)

    def test_cancel_after_done_before_eof_cannot_leave_successful_result(self):
        server = Server([sse(chunk(1, "a"), done({"tokens": 1}, 1), "hold")])
        with server.open() as url:
            stream = connect(url, "tok", FP).stream("chat", {"prompt": "hi"})
            self.assertEqual(next(stream), {"text": "a"})
            timer = threading.Timer(0.2, stream.close)
            timer.start()
            started = time.monotonic()
            try:
                self.assertEqual(list(stream), [])
                self.assertLess(time.monotonic() - started, 4)
                self.assertTrue(server.disconnected.wait(5))
                self.assert_unfinished(stream)
            finally:
                timer.cancel()
                timer.join()

    def test_boolean_done_chunk_count_is_not_a_number(self):
        for parts in [[done({"tokens": 0}, False)],
                      [chunk(1, "a"), done({"tokens": 1}, True)]]:
            with self.subTest(parts=parts):
                server = Server([sse(*parts)])
                with server.open() as url:
                    stream = connect(url, "tok", FP).stream("chat", {"prompt": "hi"})
                    with self.assertRaises(AipError) as raised:
                        list(stream)
                    self.assertEqual(raised.exception.code, "CLIENT.PROTOCOL_ERROR")
                    self.assert_unfinished(stream)

    def test_valid_terminal_result_is_available_after_normal_eof(self):
        for count in (0, 0.0):
            with self.subTest(count=count):
                server = Server([sse(done({"tokens": 0}, count))])
                with server.open() as url:
                    stream = connect(url, "tok", FP).stream("chat", {"prompt": "hi"})
                    self.assert_unfinished(stream)
                    self.assertEqual(list(stream), [])
                    self.assertEqual(stream.result, {"tokens": 0})



class OperationStreamBusinessRefusalTests(unittest.TestCase):
    @staticmethod
    def refusal(body, header="req_header_123456"):
        frame = ("event: error\ndata: " + json.dumps({"ok": False, **body}, ensure_ascii=False) + "\n\n").encode()
        headers = {"content-type": "text/event-stream"}
        if header is not None:
            headers["x-request-id"] = header
        return 200, headers, [chunk(1, "part"), frame]

    def assert_unfinished(self, stream):
        with self.assertRaises(AipError) as raised:
            stream.result
        self.assertEqual(raised.exception.code, "CLIENT.STREAM_UNFINISHED")

    def test_business_terminal_uses_existing_typed_refusal_and_header_identity(self):
        message = "재고가 부족합니다"
        server = Server([self.refusal({"code": "WIRE.EXTENSION_REJECTED", "appCode": "INSUFFICIENT_STOCK",
                                       "msg": message, "retry": "never", "requestId": "req_body_123456"})])
        with server.open() as url:
            stream = connect(url, "tok", FP).stream("chat", {"prompt": "hi"})
            self.assertEqual(next(stream), {"text": "part"})
            with self.assertRaises(ExtensionRejected) as raised:
                next(stream)
            self.assertEqual((raised.exception.code, raised.exception.app_code, str(raised.exception),
                              raised.exception.request_id, raised.exception.retry),
                             ("WIRE.EXTENSION_REJECTED", "INSUFFICIENT_STOCK", message, "req_header_123456", "never"))
            self.assert_unfinished(stream)
            with self.assertRaises(StopIteration):
                next(stream)
        self.assertEqual(sum(path == "/operation/stream" for path, _, _ in server.calls), 1)

    def test_malformed_business_or_nonbusiness_refusals_hide_diagnostics(self):
        cases = [
            ("WIRE.EXTENSION_REJECTED", "bad.lower", "private text", "always", "req_header_123456", None),
            ("WIRE.EXTENSION_REJECTED", "VALID", "bad\u200btext", "later", None, "later"),
            ("WIRE.EXTENSION_REJECTED", "VALID", "", "check-first", "bad id", "check-first"),
            ("WIRE.EXTENSION_ERROR", "VALID", "private text", "reauthenticate", "req_header_123456", "reauthenticate"),
        ]
        server = Server([self.refusal({"code": code, "appCode": app, "msg": msg, "retry": retry,
                                       "requestId": "req_body_123456"}, header)
                         for code, app, msg, retry, header, _ in cases])
        with server.open() as url:
            client = connect(url, "tok", FP)
            for code, app, msg, retry, header, expected_retry in cases:
                with self.subTest(code=code, app=app, header=header):
                    stream = client.stream("chat", {"prompt": "hi"})
                    self.assertEqual(next(stream), {"text": "part"})
                    with self.assertRaises(AipError) as raised:
                        next(stream)
                    self.assertNotIsInstance(raised.exception, ExtensionRejected)
                    self.assertEqual((raised.exception.code, raised.exception.app_code, str(raised.exception),
                                      raised.exception.request_id, raised.exception.retry),
                                     (code, None, code, header if header == "req_header_123456" else None, expected_retry))
                    self.assert_unfinished(stream)
        self.assertEqual(sum(path == "/operation/stream" for path, _, _ in server.calls), len(cases))

    def test_async_business_refusal_without_header_retains_only_valid_fields(self):
        async def run(url):
            client = connect(url, "tok", FP)
            async with client.astream("chat", {"prompt": "hi"}) as stream:
                seen = []
                with self.assertRaises(ExtensionRejected) as raised:
                    async for part in stream:
                        seen.append(part)
                self.assertEqual(seen, [{"text": "part"}])
                self.assertEqual((raised.exception.app_code, str(raised.exception), raised.exception.request_id,
                                  raised.exception.retry), ("CAPACITY_FULL", "No capacity", None, None))
                self.assert_unfinished(stream)

        server = Server([self.refusal({"code": "WIRE.EXTENSION_REJECTED", "appCode": "CAPACITY_FULL",
                                       "msg": "No capacity", "retry": "invalid", "requestId": "req_body_123456"}, None)])
        with server.open() as url:
            asyncio.run(run(url))
        self.assertEqual(sum(path == "/operation/stream" for path, _, _ in server.calls), 1)

class AsyncOperationStreamConcurrencyTests(unittest.TestCase):
    def assert_unfinished(self, stream):
        with self.assertRaises(AipError) as error:
            stream.result
        self.assertEqual(error.exception.code, "CLIENT.STREAM_UNFINISHED")

    def test_queued_async_reads_preserve_order_terminal_and_owned_result(self):
        from unittest.mock import patch
        descriptor = copy.deepcopy(CATALOG)
        descriptor["operations"]["chat"]["output"]["nested"] = {"type": "Json", "nullable": False}
        gate = Pause()
        output = {"tokens": 2, "nested": {"items": [{"value": 1}]}}
        server = Server([sse(gate, chunk(1, "one"), chunk(2, "two"), done(output, 2))])

        async def run(stream):
            tasks = []
            try:
                tasks.append(asyncio.create_task(stream.__anext__()))
                self.assertTrue(await asyncio.to_thread(gate.entered.wait, 2))
                tasks.extend(asyncio.create_task(stream.__anext__()) for _ in range(2))
                await asyncio.sleep(0.1)
                self.assertTrue(all(not task.done() for task in tasks), "concurrent reads must wait, not race the generator")
                self.assert_unfinished(stream)
                gate.release.set()
                results = await asyncio.wait_for(asyncio.gather(*tasks, return_exceptions=True), 3)
                self.assertEqual(results[:2], [{"text": "one"}, {"text": "two"}])
                self.assertIsInstance(results[2], StopAsyncIteration)
                self.assertEqual(stream.result, output)
                returned = stream.result
                returned["nested"]["items"][0]["value"] = 2
                self.assertEqual(stream.result, output)
                with self.assertRaises(StopAsyncIteration):
                    await stream.__anext__()
            finally:
                gate.release.set()
                await stream.aclose()
                await asyncio.gather(*tasks, return_exceptions=True)

        with patch.dict(CATALOG, descriptor, clear=True), server.open() as url:
            # Admission outside the event loop is still a supported usage.
            stream = connect(url, "tok", FP).astream("chat", {"prompt": "hi"})
            asyncio.run(run(stream))
        requests = [body for path, _, body in server.calls if path == "/operation/stream"]
        self.assertEqual(requests, [{"operation": "chat", "input": {"prompt": "hi"}}])

    def assert_cancelled_concurrent_reads(self, action):
        server = Server([sse("hold")])

        async def run(url):
            stream = connect(url, "tok", FP).astream("chat", {"prompt": "hi"})
            tasks = []
            try:
                tasks.append(asyncio.create_task(stream.__anext__()))
                self.assertTrue(await asyncio.to_thread(server.stream_started.wait, 2))
                tasks.extend(asyncio.create_task(stream.__anext__()) for _ in range(2))
                await asyncio.sleep(0.1)
                self.assertTrue(all(not task.done() for task in tasks))
                if action == "aclose":
                    await asyncio.wait_for(stream.aclose(), 2)
                else:
                    tasks[0 if action == "active" else 1].cancel()
                results = await asyncio.wait_for(asyncio.gather(*tasks, return_exceptions=True), 3)
                for index, result in enumerate(results):
                    if action != "aclose" and index == (0 if action == "active" else 1):
                        self.assertIsInstance(result, asyncio.CancelledError)
                    else:
                        self.assertIsInstance(result, StopAsyncIteration)
                self.assertTrue(await asyncio.to_thread(server.disconnected.wait, 2), "socket close must unblock the active read")
                self.assert_unfinished(stream)
                with self.assertRaises(StopAsyncIteration):
                    await stream.__anext__()
            finally:
                await stream.aclose()
                await asyncio.gather(*tasks, return_exceptions=True)

        with server.open() as url:
            asyncio.run(run(url))
        self.assertEqual(sum(path == "/operation/stream" for path, _, _ in server.calls), 1)

    def test_waiting_cancel_closes_active_read_and_later_waiters(self):
        self.assert_cancelled_concurrent_reads("waiting")

    def test_active_cancel_closes_later_waiters(self):
        self.assert_cancelled_concurrent_reads("active")

    def test_aclose_interrupts_active_and_waiting_reads(self):
        self.assert_cancelled_concurrent_reads("aclose")


    def test_aclose_releases_single_worker_executor_without_waiting_for_read_timeout(self):
        from concurrent.futures import ThreadPoolExecutor
        from unittest.mock import patch

        async def wait_event(event):
            # The fixture must not consume an executor worker.
            for _ in range(200):
                if event.is_set():
                    return
                await asyncio.sleep(0.01)
            self.fail("loopback event not observed")

        async def run(url, server):
            loop = asyncio.get_running_loop()
            loop.set_default_executor(ThreadPoolExecutor(max_workers=1))
            stream = connect(url, "tok", FP).astream("chat", {"prompt": "hi"})
            tasks = [asyncio.create_task(stream.__anext__())]
            try:
                await wait_event(server.stream_started)
                tasks.append(asyncio.create_task(stream.__anext__()))
                await asyncio.sleep(0.1)
                self.assertTrue(all(not task.done() for task in tasks))
                started = time.monotonic()
                await asyncio.wait_for(stream.aclose(), 0.5)
                self.assertLess(time.monotonic() - started, 0.5)
                self.assertTrue(all(isinstance(result, StopAsyncIteration) for result in
                                    await asyncio.wait_for(asyncio.gather(*tasks, return_exceptions=True), 1)))
                await wait_event(server.disconnected)
                # The sole worker is available again, and the loop remains usable.
                self.assertEqual(await asyncio.wait_for(asyncio.to_thread(lambda: "ready"), 0.5), "ready")
                self.assert_unfinished(stream)
                await stream.aclose()
                with self.assertRaises(StopAsyncIteration):
                    await stream.__anext__()
            finally:
                for task in tasks:
                    if not task.done():
                        task.cancel()
                await asyncio.gather(*tasks, return_exceptions=True)
                await stream.aclose()

        for wire in ("safe-number-v13", "decimal-string-v13"):
            with self.subTest(wire=wire):
                server = Server([sse("hold")])
                with patch.dict(CATALOG, {"idWire": wire}), server.open() as url:
                    asyncio.run(run(url, server))
                self.assertEqual(sum(path == "/operation/stream" for path, _, _ in server.calls), 1)


if __name__ == "__main__":
    unittest.main()
