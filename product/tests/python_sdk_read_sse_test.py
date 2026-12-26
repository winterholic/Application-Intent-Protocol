"""Real loopback tests for one opt-in read snapshot SSE iterator."""
import contextlib
import http.server
import json
import os
import sys
import threading
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "python"))
from aip_sdk import AipError, connect

FP = "a" * 64
QUERY = {"read": "Note", "select": ["id", "body"],
         "filter": [{"field": "body", "op": "eq", "value": "눈"}],
         "sort": [{"field": "id", "dir": "desc"}]}
ROWS = [{"id": "2", "body": "눈"}, {"id": "1", "body": "눈"}]
CHANGED = [{"id": "1", "body": "눈"}]


def valid(query, rows):
    return query == QUERY and all(set(r) == {"id", "body"} and type(r["id"]) is str
                                  and type(r["body"]) is str for r in rows)


def frame(kind, rows, digest="b", sep=b"\n"):
    return b"id: " + digest.encode() * 64 + sep + b"data: " + json.dumps(
        {"type": kind, "rows": rows}, ensure_ascii=False).encode() + sep + sep


class Server:
    def __init__(self, responses):
        self.responses = list(responses)
        self.calls = []

    @contextlib.contextmanager
    def open(self):
        outer = self

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *_):
                pass

            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                outer.calls.append((self.path, dict(self.headers), body))
                if self.path == "/session":
                    response = json.dumps({"ok": True, "principal": {"actorId": "1"},
                                           "remainingMs": 30000}).encode()
                    self.send_response(200)
                    self.send_header("content-type", "application/json")
                    self.send_header("content-length", str(len(response)))
                    self.end_headers()
                    self.wfile.write(response)
                    return
                if self.path != "/events/subscribe":
                    self.send_error(404)
                    return
                status, headers, chunks = outer.responses.pop(0)
                self.send_response(status)
                for k, v in headers.items():
                    self.send_header(k, str(v))
                self.send_header("connection", "close")
                self.end_headers()
                try:
                    for chunk in chunks:
                        if callable(chunk):
                            chunk()
                            continue
                        self.wfile.write(chunk)
                        self.wfile.flush()
                except (BrokenPipeError, ConnectionResetError):
                    pass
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


def sse(body, **headers):
    return 200, {"content-type": "text/event-stream; charset=utf-8", **headers}, [body]


class ReadSseTests(unittest.TestCase):
    def assert_code(self, iterator, expected):
        with self.assertRaises(AipError) as error:
            next(iterator)
        self.assertEqual(error.exception.code, expected)
        return error.exception

    def test_exact_wire_and_fresh_reopen(self):
        content = b": keepalive\r\n\r\n" + frame("snapshot", ROWS, sep=b"\r\n") + frame("changed", CHANGED, "c", b"\r")
        server = Server([sse(content), sse(frame("snapshot", CHANGED))])
        with server.open() as url:
            client = connect(url, "old", FP)
            query = json.loads(json.dumps(QUERY))
            first = client.subscribe_read(query, validate_rows=valid)
            query["select"].append("unexpected")  # snapshot at creation, not iteration
            self.assertEqual(list(first), [{"type": "snapshot", "rows": ROWS},
                                          {"type": "changed", "rows": CHANGED}])
            self.assertEqual(list(client.subscribe_read(QUERY, validate_rows=valid)),
                             [{"type": "snapshot", "rows": CHANGED}])
            self.assertEqual(client.pending(), [])
        posts = [call for call in server.calls if call[0] == "/events/subscribe"]
        self.assertEqual(len(posts), 2)
        for _, headers, body in posts:
            headers = {k.lower(): v for k, v in headers.items()}
            self.assertEqual(body, {"query": QUERY, "contractFingerprint": FP})
            self.assertEqual(headers["authorization"], "Bearer old")
            self.assertEqual(headers["x-aip-contract"], FP)
            self.assertEqual(headers["accept"], "text/event-stream")
            self.assertNotIn("last-event-id", headers)
        self.assertEqual([p for p, _, _ in server.calls], ["/session", "/events/subscribe", "/events/subscribe"])

    def test_no_retry_and_wire_errors(self):
        for code in ("WIRE.UNAUTHENTICATED", "WIRE.TOKEN_EXPIRED",
                     "WIRE.DEPLOYMENT_CHANGED", "WIRE.CONTRACT_MISMATCH"):
            payload = json.dumps({"code": code}).encode()
            server = Server([sse(frame("snapshot", ROWS) + b"event: error\ndata: " + payload + b"\n\n")])
            with server.open() as url:
                stream = connect(url, "old", FP).subscribe_read(QUERY, validate_rows=valid)
                self.assertEqual(next(stream)["rows"], ROWS)
                self.assert_code(stream, code)
            self.assertEqual(len(server.calls), 2)

    def test_http_permission_refusal_and_request_id(self):
        raw = json.dumps({"ok": False, "code": "WIRE.UNAUTHENTICATED", "retry": "reauthenticate",
                          "requestId": "body-1234"}).encode()
        server = Server([(401, {"content-type": "application/json", "content-length": len(raw),
                                "x-request-id": "head-1234"}, [raw])])
        with server.open() as url:
            error = self.assert_code(connect(url, "old", FP).subscribe_read(QUERY, validate_rows=valid),
                                     "WIRE.UNAUTHENTICATED")
            self.assertEqual(error.request_id, "body-1234")
            self.assertEqual(error.retry, "reauthenticate")

    def test_http200_admission_refusal_and_revoked_cached_principal(self):
        raw = json.dumps({"ok": False, "code": "WIRE.UNAUTHENTICATED", "retry": "reauthenticate",
                          "requestId": "revoked-1234"}).encode()
        refusal = (200, {"content-type": "application/json", "content-length": len(raw)}, [raw])
        success = json.dumps({"ok": True, "rows": ROWS}).encode()
        invalid_success = (200, {"content-type": "application/json", "content-length": len(success)}, [success])
        short = (200, {"content-type": "application/json", "content-length": len(raw)+1}, [raw])
        server = Server([sse(frame("snapshot", ROWS) + b'event: error\ndata: {"code":"WIRE.UNAUTHENTICATED"}\n\n'),
                         refusal, invalid_success, short])
        with server.open() as url:
            client = connect(url, "old", FP)
            stream = client.subscribe_read(QUERY, validate_rows=valid)
            self.assertEqual(next(stream)["rows"], ROWS)
            self.assert_code(stream, "WIRE.UNAUTHENTICATED")
            error = self.assert_code(client.subscribe_read(QUERY, validate_rows=valid), "WIRE.UNAUTHENTICATED")
            self.assertEqual(error.request_id, "revoked-1234")
            self.assertEqual(error.retry, "reauthenticate")
            self.assert_code(client.subscribe_read(QUERY, validate_rows=valid), "CLIENT.PROTOCOL_ERROR")
            self.assert_code(client.subscribe_read(QUERY, validate_rows=valid), "CLIENT.NETWORK_ERROR")
        self.assertEqual([p for p, _, _ in server.calls],
                         ["/session", "/events/subscribe", "/events/subscribe", "/events/subscribe", "/events/subscribe"])

    def test_redirect_not_followed(self):
        server = Server([(307, {"location": "/evil", "content-length": 0}, [])])
        with server.open() as url:
            self.assert_code(connect(url, "old", FP).subscribe_read(QUERY, validate_rows=valid),
                             "CLIENT.PROTOCOL_ERROR")
        self.assertEqual(len(server.calls), 2)

    def test_protocol_errors_and_limits(self):
        oversized_line = b":" + b"x" * (64 * 1024) + b"\n\n"
        oversized_event = (b"data: " + b"x" * 60000 + b"\n") * 5 + b"\n"
        bad_rows = frame("snapshot", [{"id": 7, "body": "눈"}])
        cases = [
            sse(b""), sse(frame("changed", ROWS)), sse(b"data: {}\n\n"),
            sse(b"id: " + b"b" * 64 + b"\ndata: {\n\n"),
            sse(b"id: " + b"b" * 64 + b"\ndata: {\"type\":\"snapshot\",\"rows\":[{\"id\":NaN}]}\n\n"),
            sse(b"\xff\n"), sse(oversized_line), sse(oversized_event), sse(bad_rows),
            (200, {"content-type": "application/json", "x-request-id": "bad-media"}, [b"{}"]),
            sse(frame("snapshot", ROWS), **{"content-encoding": "gzip"}),
        ]
        for response in cases:
            with self.subTest(response=response[0], length=len(response[2][0]) if response[2] else 0):
                server = Server([response])
                with server.open() as url:
                    self.assert_code(connect(url, "old", FP).subscribe_read(QUERY, validate_rows=valid),
                                     "CLIENT.PROTOCOL_ERROR")

    def test_repeated_digest_and_truncated_tail(self):
        server = Server([sse(frame("snapshot", ROWS) + frame("changed", CHANGED)),
                         sse(frame("snapshot", ROWS) + frame("changed", CHANGED, "c")[:-1])])
        with server.open() as url:
            client = connect(url, "old", FP)
            duplicate = client.subscribe_read(QUERY, validate_rows=valid)
            self.assertEqual(next(duplicate)["rows"], ROWS)
            self.assert_code(duplicate, "CLIENT.PROTOCOL_ERROR")
            # Clean EOF is not a frame delimiter; previous full snapshot only.
            self.assertEqual(list(client.subscribe_read(QUERY, validate_rows=valid)),
                             [{"type": "snapshot", "rows": ROWS}])

    def test_fixed_length_and_chunked_truncation(self):
        complete = frame("snapshot", ROWS)
        fixed = sse(complete, **{"content-length": len(complete) + 1})
        chunked = (200, {"content-type": "text/event-stream", "transfer-encoding": "chunked"},
                   [f"{len(complete):x}\r\n".encode() + complete + b"\r\n"])
        for response in (fixed, chunked):
            server = Server([response])
            with server.open() as url:
                stream = connect(url, "old", FP).subscribe_read(QUERY, validate_rows=valid)
                self.assertEqual(next(stream)["rows"], ROWS)
                self.assert_code(stream, "CLIENT.NETWORK_ERROR")

    def test_chunked_utf8_crlf_fragmentation_and_multiline_data(self):
        body = b"\xef\xbb\xbf: keepalive\r\n\r\n" + frame("snapshot", ROWS, sep=b"\r\n")
        # Real HTTP chunk framing, each chunk one byte, including split UTF-8
        # and CRLF. Final zero chunk is required for a clean EOF.
        wire = b"".join(b"1\r\n" + bytes([byte]) + b"\r\n" for byte in body) + b"0\r\n\r\n"
        server = Server([(200, {"content-type": "text/event-stream", "transfer-encoding": "chunked"}, [wire])])
        with server.open() as url:
            self.assertEqual(list(connect(url, "old", FP).subscribe_read(QUERY, validate_rows=valid)),
                             [{"type": "snapshot", "rows": ROWS}])
        raw = b"id: " + b"b" * 64 + b"\ndata: {\n" + b'data: "type":"snapshot","rows":[]}\n\n'
        server = Server([sse(raw)])
        with server.open() as url:
            self.assertEqual(list(connect(url, "old", FP).subscribe_read(QUERY, validate_rows=valid)),
                             [{"type": "snapshot", "rows": []}])

    def test_session_generation_fences_dormant_and_buffered(self):
        server = Server([sse(frame("snapshot", ROWS) + frame("changed", CHANGED, "c"))])
        with server.open() as url:
            client = connect(url, "old", FP)
            dormant = client.subscribe_read(QUERY, validate_rows=valid)
            stream = client.subscribe_read(QUERY, validate_rows=valid)
            self.assertEqual(next(stream)["rows"], ROWS)
            client.replace_session("renewed")
            self.assert_code(dormant, "CLIENT.SCOPE_CHANGED")
            self.assert_code(stream, "CLIENT.SCOPE_CHANGED")
            self.assertEqual(client.pending(), [])
        self.assertEqual([p for p, _, _ in server.calls], ["/session", "/events/subscribe", "/session"])

    def test_cancel_and_explicit_validator_do_not_mutate_result(self):
        server = Server([sse(frame("snapshot", ROWS) + frame("changed", CHANGED, "c"))])
        with server.open() as url:
            client = connect(url, "old", FP)
            stopped = [True]
            self.assertEqual(list(client.subscribe_read(QUERY, validate_rows=valid,
                                                        cancelled=lambda: stopped[0])), [])
            stopped[0] = False

            def validate(query, rows):
                result = valid(query, rows)
                query.clear()
                rows.clear()
                return result

            stream = client.subscribe_read(QUERY, validate_rows=validate, cancelled=lambda: stopped[0])
            self.assertEqual(next(stream)["rows"], ROWS)
            stopped[0] = True
            self.assertEqual(list(stream), [])
        self.assertEqual(len(server.calls), 2)

    def test_first_frame_arrives_while_connection_is_still_open(self):
        release = threading.Event()
        timed_out = []
        def hold_open():
            timed_out.append(not release.wait(2))
        server = Server([(200, {"content-type": "text/event-stream"},
                          [frame("snapshot", ROWS), hold_open, frame("changed", CHANGED, "c")])])
        with server.open() as url:
            stream = connect(url, "old", FP, timeout=1).subscribe_read(QUERY, validate_rows=valid)
            try:
                self.assertEqual(next(stream)["rows"], ROWS)
                self.assertFalse(timed_out, "first full frame must precede response EOF")
                stream.close()
            finally:
                release.set()

    def test_timeout_is_bounded_before_network(self):
        from threading import TIMEOUT_MAX
        server = Server([sse(frame("snapshot", ROWS)), sse(frame("snapshot", ROWS))])
        with server.open() as url:
            for timeout in (None, float("inf"), float("-inf"), float("nan"), -1, 0, "bad", True, False, 10**100, 1e300, TIMEOUT_MAX + 1):
                with self.subTest(timeout=timeout):
                    with self.assertRaises(AipError) as error:
                        connect(url, "old", FP, timeout=timeout).subscribe_read(QUERY, validate_rows=valid)
                    self.assertEqual(error.exception.code, "WIRE.BAD_VALUE")
                    self.assertEqual(server.calls, [])
            for timeout in (1, 0.25):
                with self.subTest(timeout=timeout):
                    stream = connect(url, "old", FP, timeout=timeout).subscribe_read(QUERY, validate_rows=valid)
                    self.assertEqual(list(stream), [{"type": "snapshot", "rows": ROWS}])
        self.assertEqual([p for p, _, _ in server.calls], ["/session", "/events/subscribe"] * 2)

    def test_unpinned_custom_transport_and_bad_values_fail_before_network(self):
        server = Server([])
        with server.open() as url:
            for client in (connect(url, "old"), connect(url, "old", FP, transport=lambda *_: self.fail("sent"))):
                with self.assertRaises(AipError):
                    client.subscribe_read(QUERY, validate_rows=valid)
            with self.assertRaises(AipError):
                connect(url, "old", FP).subscribe_read([], validate_rows=valid)
        self.assertEqual(server.calls, [])


if __name__ == "__main__":
    unittest.main()
