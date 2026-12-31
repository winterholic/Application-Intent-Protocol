"""Python SDK parity additions (OPS-06): objects, messages, rag, extension, aggregate and discard_pending, with an injected transport.

Success paths are compared byte for byte with the TypeScript SDK by `sdk-parity-wire.test.mjs`; this file holds the refusals:
bad input never reaches the transport, and a forged or malformed reply is a protocol error, not a result."""
import json
import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "python"))

from aip_sdk import AipError, WriteUnsettled, connect  # noqa: E402

FP = "a" * 64
ID = "9d05f3a0-29ef-4efc-9000-4c5e3f3eb10d"


class Server:
    def __init__(self, *replies):
        self.replies = list(replies)
        self.calls = []

    def __call__(self, url, headers, body, timeout):
        path = url.split("http://aip", 1)[1]
        self.calls.append((path, json.loads(body)))
        if path == "/session":
            return json.dumps({"ok": True, "principal": {"actorId": "7"}, "remainingMs": 1000}).encode()
        reply = self.replies.pop(0) if self.replies else {"ok": False, "code": "WIRE.INTERNAL"}
        if isinstance(reply, Exception):
            raise reply
        return json.dumps(reply).encode()

    def managed(self):
        return [call for call in self.calls if call[0] != "/session"]


def ok(**fields):
    return {"ok": True, "contractFingerprint": FP, **fields}


def client(*replies):
    server = Server(*replies)
    return connect("http://aip", "t", FP, transport=server), server


class InputNeverReachesTheTransport(unittest.TestCase):
    def refuse(self, call, code="WIRE.BAD_VALUE"):
        c, server = client()
        with self.assertRaises(AipError) as raised:
            call(c)
        self.assertEqual(raised.exception.code, code)
        self.assertEqual(server.managed(), [])

    def test_objects(self):
        for bad in (
            lambda c: c.objects.sign("PATCH"),
            lambda c: c.objects.sign("PUT", size=-1, content_type="text/plain"),
            lambda c: c.objects.sign("PUT", size=5, content_type="text"),
            lambda c: c.objects.sign("PUT", size=5, content_type="text/plain", id="nope"),
            lambda c: c.objects.sign("GET"),
            lambda c: c.objects.sign("GET", id=ID, size=1),
            lambda c: c.objects.sign("PUT", size=True, content_type="text/plain"),
            lambda c: c.objects.confirm("nope"),
            lambda c: c.objects.multipart_start("not a type"),
            lambda c: c.objects.part(ID, "u", 0, 5),
            lambda c: c.objects.part(ID, "u", 10_001, 5),
            lambda c: c.objects.part(ID, "", 1, 5),
            lambda c: c.objects.complete(ID, "u", []),
            lambda c: c.objects.complete(ID, "u", [{"number": 2, "etag": "a"}, {"number": 1, "etag": "b"}]),
            lambda c: c.objects.complete(ID, "u", [{"number": 1, "etag": "bad\netag"}]),
            lambda c: c.objects.abort("x", "u"),
        ):
            with self.subTest(bad=bad):
                self.refuse(bad)

    def test_messages(self):
        for bad in (
            lambda c: c.messages.enqueue("bad queue", "k", {}),
            lambda c: c.messages.enqueue("q", "", {}),
            lambda c: c.messages.enqueue("q", "k", {}, delay_ms=86_400_001),
            lambda c: c.messages.enqueue("q", "k", {}, ttl_ms=0),
            lambda c: c.messages.enqueue("q", "k", {}, max_deliveries=101),
            lambda c: c.messages.enqueue("q", "k", {"n": float("nan")}),
            lambda c: c.messages.enqueue("q", "k", {"blob": "x" * (512 << 10)}),
            lambda c: c.messages.claim("q", "w", lease_ms=99),
            lambda c: c.messages.claim("q", "", lease_ms=1000),
            lambda c: c.messages.ack("q", {"id": ID}),
            lambda c: c.messages.nack("q", {}, error="x"),
            lambda c: c.messages.dead("q", limit=51),
            lambda c: c.messages.dead("q", cursor="not-a-uuid"),
            lambda c: c.messages.redrive("q", "nope"),
            lambda c: c.messages.redrive("q", ID, max_deliveries=0),
        ):
            with self.subTest(bad=bad):
                self.refuse(bad)

    def test_rag_native_whitespace_corpus(self):
        with open(os.path.join(os.path.dirname(__file__), "fixtures", "rag-whitespace-parity.json"), encoding="utf-8") as file:
            rows = json.load(file)
        for value, valid in rows:
            with self.subTest(value=value):
                if valid:
                    c, server = client(ok(hits=[]), ok(answer="answer", citations=[]), ok(chunks=1))
                    c.rag.search("manuals", value)
                    c.rag.answer("manuals", value)
                    c.rag.index("manuals", "doc", "source", value)
                    self.assertEqual(server.managed(), [
                        ("/rag/search", {"corpus": "manuals", "query": value}),
                        ("/rag/answer", {"corpus": "manuals", "question": value}),
                        ("/rag/index", {"corpus": "manuals", "documentId": "doc", "source": "source", "text": value}),
                    ])
                else:
                    self.refuse(lambda c: c.rag.search("manuals", value))
                    self.refuse(lambda c: c.rag.answer("manuals", value))
                    self.refuse(lambda c: c.rag.index("manuals", "doc", "source", value))

    def test_rag(self):
        for bad in (
            lambda c: c.rag.search("bad corpus!", "q"),
            lambda c: c.rag.search("kb", "   "),
            lambda c: c.rag.search("kb", "q", top_k=101),
            lambda c: c.rag.search("kb", "q", min_score=1.5),
            lambda c: c.rag.search("kb", "q", min_score=True),
            lambda c: c.rag.answer("kb", ""),
            lambda c: c.rag.index("kb", "", "s", "text"),
            lambda c: c.rag.index("kb", "d", "s", " "),
            lambda c: c.rag.index("kb", "d", "s", "x" * (900 * 1024 + 1)),
            lambda c: c.rag.delete("kb", ""),
            lambda c: c.rag.search("kb", "nul\0byte"),
        ):
            with self.subTest(bad=bad):
                self.refuse(bad)

    def test_extension_and_aggregate(self):
        for bad in (
            lambda c: c.extension("lowercase.name", {}),
            lambda c: c.extension("Item.score", [1]),
            lambda c: c.aggregate("count", {}),
            lambda c: c.aggregate_decimal("Item"),
            lambda c: c.extension("Item.score", {"n": float("inf")}),
        ):
            with self.subTest(bad=bad):
                self.refuse(bad)


class ForgedRepliesAreProtocolErrors(unittest.TestCase):
    def protocol_error(self, reply, call):
        c, server = client(reply)
        with self.assertRaises(AipError) as raised:
            call(c)
        self.assertEqual(raised.exception.code, "CLIENT.PROTOCOL_ERROR", reply)

    def test_shared_signed_receipt_corpus(self):
        with open(os.path.join(os.path.dirname(__file__), "fixtures", "object-receipt-parity.json"), encoding="utf-8") as file:
            cases = json.load(file)
        for url, valid in cases["urls"] + [["/" + "😀" * 4096, False], ["/" + "😀" * 4095, True]]:
            with self.subTest(url=url):
                reply = ok(id=ID, method="GET", url=url, expiresIn=300)
                if valid:
                    c, _ = client(reply)
                    self.assertEqual(c.objects.sign("GET", id=ID)["url"], url)
                else:
                    self.protocol_error(reply, lambda c: c.objects.sign("GET", id=ID))
                part = ok(id=ID, method="PUT", url=url, expiresIn=300, partNumber=1, headers={"content-length": "1"})
                if valid:
                    c, _ = client(part)
                    self.assertEqual(c.objects.part(ID, "u", 1, 1)["url"], url)
                else:
                    self.protocol_error(part, lambda c: c.objects.part(ID, "u", 1, 1))
        for headers, valid in cases["headers"] + [[{"x-meta": "😀" * 2049}, False], [{"x-meta": "😀" * 2048}, True]]:
            with self.subTest(headers=headers):
                reply = ok(id=ID, method="GET", url="/file", expiresIn=300, headers=headers)
                if valid:
                    c, _ = client(reply)
                    self.assertEqual(c.objects.sign("GET", id=ID)["headers"], {key.lower(): value for key, value in headers.items()})
                else:
                    self.protocol_error(reply, lambda c: c.objects.sign("GET", id=ID))
        c, _ = client(ok(id=ID, method="GET", url="/file", expiresIn=300))
        self.assertEqual(c.objects.sign("GET", id=ID)["headers"], {})

    def test_signed_urls_are_checked(self):
        base = {"id": ID, "method": "PUT", "headers": {"content-length": "5", "content-type": "text/plain"}, "expiresIn": 300}
        for url in ("http://store.example/x", "//evil.example/x", "https://user:pw@store.example/x", "/ok#frag", "javascript:1", "/a b", "/x\\y"):
            with self.subTest(url=url):
                self.protocol_error(ok(**base, url=url), lambda c: c.objects.sign("PUT", size=5, content_type="text/plain"))
        for headers in ({"authorization": "Bearer x", "content-length": "5", "content-type": "text/plain"},
                        {"Cookie": "a=b", "content-length": "5", "content-type": "text/plain"},
                        {"content-length": "6", "content-type": "text/plain"}, {"content-length": "5", "content-type": "text/html"}):
            with self.subTest(headers=headers):
                self.protocol_error(ok(**{**base, "headers": headers}, url="https://store.example/x"),
                                    lambda c: c.objects.sign("PUT", size=5, content_type="text/plain"))
        self.protocol_error(ok(**{**base, "id": "00000000-0000-4000-8000-000000000000"}, url="/x"),
                            lambda c: c.objects.sign("PUT", size=5, content_type="text/plain", id=ID))

    def test_lease_and_message_shapes(self):
        lease = {"id": ID, "owner": "7", "queue": "q", "payload": {}, "deliveries": 1, "max_deliveries": 5, "epoch": 1,
                 "token": ID, "worker": "w", "lease_until": "2026-12-27T00:00:00Z"}
        for broken in ({**lease, "queue": "other"}, {**lease, "deliveries": 6}, {**lease, "worker": "someone-else"},
                       {**lease, "token": "x"}, {**lease, "epoch": 0}):
            with self.subTest(broken=broken):
                self.protocol_error(ok(lease=broken), lambda c: c.messages.claim("q", "w"))
        message = {"id": ID, "owner": "7", "queue": "q", "payload": {}, "state": "READY", "deliveries": 0, "max_deliveries": 5, "last_error": None}
        for broken in ({**message, "state": "ODD"}, {**message, "queue": "x"}, {**message, "deliveries": 9}):
            with self.subTest(broken=broken):
                self.protocol_error(ok(message=broken), lambda c: c.messages.enqueue("q", "k", {}))
        self.protocol_error(ok(acknowledged="yes"), lambda c: c.messages.ack("q", {
            "id": ID, "owner": "7", "queue": "q", "payload": {}, "deliveries": 1, "maxDeliveries": 5, "epoch": 1, "token": ID,
            "worker": "w", "leaseUntil": "2026-12-27T00:00:00Z"}))

    def test_dead_letter_pages_must_be_ordered_and_consistent(self):
        def item(i):
            return {"id": i, "owner": "7", "queue": "q", "payload": {}, "deliveries": 5, "max_deliveries": 5, "last_error": None,
                    "created_at": "2026-12-27T00:00:00Z"}
        a, b = "00000000-0000-4000-8000-000000000001", "00000000-0000-4000-8000-000000000002"
        self.protocol_error(ok(items=[item(b), item(a)], next_cursor=None), lambda c: c.messages.dead("q"))
        self.protocol_error(ok(items=[item(a)], next_cursor=b), lambda c: c.messages.dead("q"))
        self.protocol_error(ok(items=[item(a), item(b)], next_cursor=None), lambda c: c.messages.dead("q", limit=1))

    def test_rag_citations_and_scores(self):
        cite = {"sourceId": "S1", "documentId": "d", "chunkIndex": 0, "source": "s"}
        hit = {"text": "t", "score": 0.5, "citation": cite}
        for hits in ([{**hit, "score": 2}], [hit, {**hit, "score": 0.9, "citation": {**cite, "sourceId": "S2", "chunkIndex": 1}}],
                     [{**hit, "citation": {**cite, "sourceId": "S9"}}], [hit, {**hit, "citation": {**cite, "sourceId": "S2"}}]):
            with self.subTest(hits=hits):
                self.protocol_error(ok(hits=hits), lambda c: c.rag.search("kb", "q"))
        self.protocol_error(ok(hits=[hit]), lambda c: c.rag.search("kb", "q", min_score=0.9))
        self.protocol_error(ok(answer="", citations=[]), lambda c: c.rag.answer("kb", "q"))
        self.protocol_error(ok(chunks=0), lambda c: c.rag.index("kb", "d", "s", "t"))
        self.protocol_error(ok(deleted=-1), lambda c: c.rag.delete("kb", "d"))

    def test_aggregate_replies(self):
        self.protocol_error(ok(rows=[1, 2]), lambda c: c.aggregate("Item.count"))
        self.protocol_error(ok(rows=[True]), lambda c: c.aggregate("Item.count"))
        self.protocol_error(ok(rows=[1.5]), lambda c: c.aggregate("Item.count"))
        self.protocol_error(ok(rows=["12.5"]), lambda c: c.aggregate("Item.count"))
        self.protocol_error(ok(rows=[3]), lambda c: c.aggregate_decimal("Item.total"))
        self.protocol_error(ok(rows=["1e3"]), lambda c: c.aggregate_decimal("Item.total"))
        c, _ = client(ok(rows=[None]))
        self.assertIsNone(c.aggregate("Item.count"))

    def test_dynamic_decimal_aggregate_precision_is_representable(self):
        # The dynamic API cannot know the declared scale, but every supported
        # Decimal(p,s) has total precision <= 38. Leading zero before fractions
        # is not an integer digit; both signs and exact scale extremes survive.
        for scale in range(39):
            integer = "9" * (38 - scale) or "0"
            fraction = "." + "9" * scale if scale else ""
            for sign in ("", "-"):
                valid = sign + integer + fraction
                with self.subTest(valid=valid):
                    c, server = client(ok(rows=[valid]))
                    self.assertEqual(c.aggregate_decimal("Item.total"), valid)
                    self.assertEqual(server.managed(), [("/read", {"query": {"aggregate": "Item.total", "input": {}}})])
                too_wide = sign + "9" * (39 - scale) + fraction
                with self.subTest(too_wide=too_wide):
                    c, server = client(ok(rows=[too_wide]))
                    with self.assertRaises(AipError) as raised:
                        c.aggregate_decimal("Item.total")
                    self.assertEqual(raised.exception.code, "CLIENT.PROTOCOL_ERROR")
                    self.assertEqual(server.managed(), [("/read", {"query": {"aggregate": "Item.total", "input": {}}})])
        for value in ("0", "-0", "0.00", "-0.00", "12.30", "-12.30"):
            c, _ = client(ok(rows=[value]))
            self.assertEqual(c.aggregate_decimal("Item.total"), value)
        for value in ("00", "01", "-00.0", "+1", "1e3", "1.", ".1", "1\n", "0." + "0" * 39,
                      "9" * 38 + "." + "9" * 38, "-" + "9" * 38 + "." + "9" * 38):
            with self.subTest(malformed=value):
                self.protocol_error(ok(rows=[value]), lambda c: c.aggregate_decimal("Item.total"))

    def test_extension_output_is_required(self):
        self.protocol_error(ok(), lambda c: c.extension("Item.score", {}))



class ManagedResponseTypeParity(unittest.TestCase):
    REQUEST_ID = "ordinary-receipt-001"

    def connect_reply(self, reply):
        server = Server(reply)

        def transport(url, headers, body, timeout):
            result = server(url, headers, body, timeout)
            return result, {"x-request-id": self.REQUEST_ID}

        return connect("http://aip", "t", FP, transport=transport), server

    def assert_protocol_error(self, call):
        with self.assertRaises(AipError) as raised:
            call()
        self.assertEqual(raised.exception.code, "CLIENT.PROTOCOL_ERROR")
        self.assertEqual(raised.exception.request_id, self.REQUEST_ID)
        self.assertEqual(raised.exception.retry, "check-first")

    def test_message_state_requires_known_string_and_preserves_error_receipt(self):
        message = {"id": ID, "owner": "7", "queue": "q", "payload": {"item": "sample"},
                   "state": "READY", "deliveries": 0, "max_deliveries": 5, "last_error": None}
        for state in ("READY", "CLAIMED", "ACKED", "DEAD"):
            with self.subTest(valid=state):
                c, server = self.connect_reply(ok(message={**message, "state": state}))
                result = c.messages.enqueue("q", "work-item", message["payload"])
                self.assertEqual(result, {"id": ID, "owner": "7", "queue": "q", "payload": {"item": "sample"},
                                          "state": state, "deliveries": 0, "maxDeliveries": 5, "lastError": None})
                self.assertEqual(server.managed(), [("/messages/enqueue", {"queue": "q", "key": "work-item",
                                                                          "payload": {"item": "sample"}})])
        for state in ([], {}, ["READY"], {"name": "READY"}, True, 1, None, "OTHER"):
            with self.subTest(invalid=state):
                c, _ = self.connect_reply(ok(message={**message, "state": state}, retry="check-first"))
                self.assert_protocol_error(lambda: c.messages.enqueue("q", "work-item", {"item": "sample"}))

    def test_part_number_requires_numeric_response_not_python_boolean(self):
        reply = {"id": ID, "method": "PUT", "url": "/part", "headers": {"content-length": "5"}, "expiresIn": 300}
        for number in (1, 1.0):
            with self.subTest(valid=number):
                c, server = self.connect_reply(ok(**reply, partNumber=number))
                result = c.objects.part(ID, "upload", 1, 5)
                self.assertEqual(result, {"id": ID, "uploadId": "upload", "partNumber": 1, "size": 5, "method": "PUT",
                                          "url": "/part", "headers": {"content-length": "5"}, "expiresIn": 300})
                self.assertEqual(server.managed(), [("/objects/multipart/part", {"id": ID, "uploadId": "upload",
                                                                                 "partNumber": 1, "size": 5})])
        for number in (True, False, "1", 0, 1.5, 2, None, [], {}):
            with self.subTest(invalid=number):
                c, _ = self.connect_reply(ok(**reply, partNumber=number, retry="check-first"))
                self.assert_protocol_error(lambda: c.objects.part(ID, "upload", 1, 5))


class ContractIsPinned(unittest.TestCase):
    def test_a_reply_for_another_contract_is_never_a_result(self):
        other = {"ok": True, "contractFingerprint": "b" * 64}
        calls = (
            lambda c: c.objects.confirm(ID), lambda c: c.messages.claim("q", "w"), lambda c: c.rag.delete("kb", "d"),
            lambda c: c.extension("Item.score", {}),
        )
        for call in calls:
            c, _ = client({**other, "id": ID, "size": 1, "lease": None, "deleted": 0, "output": {}})
            with self.assertRaises(AipError) as raised:
                call(c)
            self.assertEqual(raised.exception.code, "WIRE.CONTRACT_MISMATCH")

    def test_a_server_refusal_keeps_its_code_and_retry_guidance(self):
        c, _ = client({"ok": False, "code": "WIRE.RATE_LIMITED", "msg": "slow down", "retry": "later"})
        with self.assertRaises(AipError) as raised:
            c.messages.enqueue("q", "k", {})
        self.assertEqual((raised.exception.code, raised.exception.retry), ("WIRE.RATE_LIMITED", "later"))


class DiscardPending(unittest.TestCase):
    def test_only_an_idle_unsettled_write_can_be_discarded(self):
        c, server = client(ConnectionError("lost"), ConnectionError("lost"))
        request = {"apply": "Item.archive", "target": {"ids": [1]}}
        with self.assertRaises(WriteUnsettled):
            c.apply(request, key="k1", retries=0)
        self.assertEqual(c.pending(), ["k1"])
        self.assertFalse(c.discard_pending("unknown"))
        self.assertTrue(c.discard_pending("k1"))
        self.assertEqual(c.pending(), [])
        self.assertFalse(c.discard_pending("k1"))
        # Nothing is retried for a discarded key.
        before = len(server.managed())
        self.assertEqual(c.retry_pending(), [])
        self.assertEqual(len(server.managed()), before)



class InfrastructureObservationScope(unittest.TestCase):
    def test_read_observations_discard_old_scope_without_replaying_mutations(self):
        for route, method, response, observational in (
            ("/objects/sign", lambda c: c.objects.sign("GET", id=ID), {"id": ID, "method": "GET", "url": "/file", "expiresIn": 300}, True),
            ("/objects/sign", lambda c: c.objects.sign("HEAD", id=ID), {"id": ID, "method": "HEAD", "url": "/file", "expiresIn": 300}, True),
            ("/objects/sign", lambda c: c.objects.sign("PUT", size=1, content_type="text/plain"),
             {"id": ID, "method": "PUT", "url": "/file", "expiresIn": 300, "headers": {"content-length": "1", "content-type": "text/plain"}}, False),
            ("/objects/sign", lambda c: c.objects.sign("DELETE", id=ID), {"id": ID, "method": "DELETE", "url": "/file", "expiresIn": 300}, False),
            ("/rag/search", lambda c: c.rag.search("kb", "question"), {"hits": []}, True),
            ("/rag/answer", lambda c: c.rag.answer("kb", "question"), {"answer": "answer", "citations": []}, True),
            ("/rag/index", lambda c: c.rag.index("kb", "doc", "source", "text"), {"chunks": 1}, False),
            ("/rag/delete", lambda c: c.rag.delete("kb", "doc"), {"deleted": 1}, False),
        ):
            for change in ("session", "contract", "none"):
                with self.subTest(route=route, method=response.get("method"), change=change):
                    calls = []
                    served = FP
                    armed = True

                    def transport(url, headers, body, timeout):
                        nonlocal armed, served
                        path = url.split("http://aip", 1)[1]
                        if path == "/session":
                            return json.dumps({"ok": True, "principal": {"actorId": "7"}, "remainingMs": 1000}).encode()
                        if path == "/capabilities":
                            return json.dumps({"ok": True, "contractFingerprint": served}).encode()
                        self.assertEqual(path, route)
                        calls.append((headers.get("authorization"), headers.get("x-aip-contract")))
                        receipt = {"ok": True, "contractFingerprint": served, **response}
                        if armed:
                            armed = False
                            if change == "session":
                                self.assertEqual(c.replace_session("t2"), [])
                            elif change == "contract":
                                served = "b" * 64
                                c.discover()
                        return json.dumps(receipt).encode()

                    c = connect("http://aip", "t1", None if change == "contract" else FP, transport=transport)
                    if observational and change != "none":
                        with self.assertRaises(AipError) as caught:
                            method(c)
                        self.assertEqual(caught.exception.code, "CLIENT.SCOPE_CHANGED" if change == "session" else "WIRE.CONTRACT_MISMATCH")
                    else:
                        self.assertIsNotNone(method(c))
                    self.assertEqual(calls, [("Bearer t1", FP)], "no automatic managed retry")
                    self.assertIsNotNone(method(c))
                    self.assertEqual(calls[-1], ("Bearer t2" if change == "session" else "Bearer t1", served))
                    self.assertEqual(len(calls), 2)


if __name__ == "__main__":
    unittest.main()
