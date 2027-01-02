"""Protocol tests for the Python caller SDK with an injected transport (no network)."""
import http.server
import json
import os
import re
from pathlib import Path
import sys
import threading
import typing
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "python"))

from aip_sdk import AipError, ExtensionRejected, ScopeConflict, WriteUnsettled, connect, extension_rejection  # noqa: E402

FP = "a" * 64
OTHER = "b" * 64


class FakeServer:
    """Records requests and answers from a scripted queue per path."""

    def __init__(self, actors=None):
        self.calls = []
        self.queue = {}
        self.actors = actors or {"t1": "42", "t2": "42", "x": "7"}

    def script(self, path, *responses):
        self.queue.setdefault(path, []).extend(responses)

    def __call__(self, url, headers, body, timeout):
        path = url.split("http://aip", 1)[1]
        self.calls.append((path, dict(headers), json.loads(body)))
        if path == "/session":
            token = headers.get("authorization", "").removeprefix("Bearer ")
            return json.dumps({"ok": True, "principal": {"actorId": self.actors[token]}, "remainingMs": 1000}).encode()
        item = self.queue[path].pop(0)
        if isinstance(item, Exception):
            raise item
        return json.dumps(item).encode()


class PythonSdkTest(unittest.TestCase):
    def test_client_timeout_is_bounded_before_transport(self):
        calls = []
        def transport(url, headers, body, timeout):
            calls.append(timeout)
            return b'{"ok":true,"principal":{"actorId":"42"},"remainingMs":1000}'

        for bad in (None, True, False, 0, -1, "bad", float("nan"), float("inf"),
                    float("-inf"), 10**100, 1e100, threading.TIMEOUT_MAX + 1):
            for injected in (None, transport):
                with self.subTest(bad=bad, injected=injected is not None):
                    with self.assertRaises(AipError) as failure:
                        connect("http://aip", "t1", FP, timeout=bad, transport=injected)
                    self.assertEqual(failure.exception.code, "WIRE.BAD_VALUE")
                    self.assertEqual(calls, [])
        for options, expected in (({}, 30.0), ({"timeout": 1}, 1), ({"timeout": 0.25}, 0.25),
                                  ({"timeout": threading.TIMEOUT_MAX}, threading.TIMEOUT_MAX)):
            with self.subTest(options=options):
                calls.clear()
                client = connect("http://aip", "t1", FP, transport=transport, **options)
                self.assertEqual(client.session(), {"actorId": "42"})
                self.assertEqual(calls, [expected])

    def test_custom_json_containers_do_not_run_encoding_callbacks(self):
        calls = []

        class CustomDict(dict):
            def items(self):
                calls.append("items")
                return super().items()

        class CustomList(list):
            def __iter__(self):
                calls.append("iter")
                return super().__iter__()

        class CustomKey(str):
            pass

        for value in (CustomDict(x=1), CustomList([1]), {CustomKey("x"): 1}):
            server = FakeServer()
            client = connect("http://aip", "t1", FP, transport=server)
            with self.assertRaises(AipError) as failure:
                client.operation("inspect", {"value": value})
            self.assertEqual(failure.exception.code, "WIRE.BAD_VALUE")
            self.assertEqual(server.calls, [])
        self.assertEqual(calls, [])

    def test_read_and_aggregate_protocol_errors_keep_safe_response_diagnostics(self):
        cases = (
            ("read", {"rows": {"private-output-value": 1}}, [{"id": "1"}]),
            ("aggregate", {"rows": []}, [None]),
            ("aggregate", {"rows": [1, 2]}, [7]),
            ("aggregate", {"rows": [True]}, [0]),
            ("aggregate", {"rows": [2**53]}, [-7]),
            ("aggregate", {"rows": ["private-output-value"]}, [1]),
            ("aggregate_decimal", {"rows": None}, ["0.00"]),
            ("aggregate_decimal", {"rows": []}, ["1.00"]),
            ("aggregate_decimal", {"rows": ["1.00", "2.00"]}, ["1.00"]),
            ("aggregate_decimal", {"rows": [None]}, ["-0.01"]),
            ("aggregate_decimal", {"rows": [1]}, ["1.00"]),
            ("aggregate_decimal", {"rows": ["9" * 38 + ".1"]}, ["9" * 38]),
            ("aggregate_decimal", {"rows": ["private-output-value"]}, ["0.00"]),
        )
        for method, bad, good in cases:
            for body_id, header_id, expected_id, retry, expected_retry in (
                ("trace-read-123", None, "trace-read-123", "check-first", "check-first"),
                ("bad", "trace-header-123", "trace-header-123", "later", "later"),
                ("bad", None, None, "unrecognized", None),
            ):
                with self.subTest(method=method, bad=bad, body_id=body_id, header_id=header_id):
                    server = FakeServer()
                    server.script("/read",
                                  {"ok": True, "contractFingerprint": FP, "requestId": body_id, "retry": retry, **bad},
                                  {"ok": True, "contractFingerprint": FP, "rows": good})

                    def transport(url, headers, body, timeout):
                        raw = server(url, headers, body, timeout)
                        return (raw, {"x-request-id": header_id}) if url.endswith("/read") and header_id else raw

                    client = connect("http://aip", "t1", FP, transport=transport)
                    argument = {"read": "Task", "select": ["id"]} if method == "read" else "Task.total"
                    invoke = lambda: getattr(client, method)(argument)
                    with self.assertRaises(AipError) as caught:
                        invoke()
                    self.assertEqual((caught.exception.code, caught.exception.request_id, caught.exception.retry),
                                     ("CLIENT.PROTOCOL_ERROR", expected_id, expected_retry))
                    self.assertNotIn("private-output-value", str(caught.exception))
                    self.assertEqual(sum(path == "/read" for path, _, _ in server.calls), 1)
                    self.assertEqual(invoke(), good if method == "read" else good[0])
                    self.assertEqual(sum(path == "/read" for path, _, _ in server.calls), 2)

    def test_aggregate_keeps_server_refusal_classification_and_query_shape(self):
        for method in ("aggregate", "aggregate_decimal"):
            with self.subTest(method=method):
                server = FakeServer()
                server.script("/read", {"ok": False, "code": "WIRE.RATE_LIMITED", "retry": "later",
                                        "requestId": "trace-refusal-123"})
                client = connect("http://aip", "t1", FP, transport=server)
                with self.assertRaises(AipError) as caught:
                    getattr(client, method)("Task.total", {"owner": "7"}, [])
                self.assertEqual((caught.exception.code, caught.exception.request_id, caught.exception.retry),
                                 ("WIRE.RATE_LIMITED", "trace-refusal-123", "later"))
                self.assertEqual([body for path, _, body in server.calls if path == "/read"],
                                 [{"query": {"aggregate": "Task.total", "input": {"owner": "7"}, "filter": []}}])

    def test_read_and_write_helpers_validate_original_json_before_copy(self):
        callbacks = []

        class Custom:
            def __deepcopy__(self, memo):
                callbacks.append("deepcopy")
                return {"coerced": True}

        server = FakeServer()
        client = connect("http://aip", "t1", FP, transport=server)
        for value in (Custom(), {"nested": Custom()}):
            for invoke in (
                lambda: client.read({"read": "Task", "value": value}),
                lambda: client.create("Task", {"value": value}, key="create"),
                lambda: client.write_extension("Task.update", {"value": value}, key="extension"),
            ):
                with self.assertRaises(AipError) as caught:
                    invoke()
                self.assertEqual(caught.exception.code, "WIRE.BAD_VALUE")
        self.assertEqual(callbacks, [])
        self.assertEqual(server.calls, [])
        self.assertEqual(client.pending(), [])

    def test_bundle_compose_reject_custom_sequences_before_callbacks_or_transport(self):
        callbacks = []
        operation = {"apply": "Project.archive", "target": {"ids": ["10"]}}
        step = {"transition": "archive"}

        class CustomList(list):
            def __iter__(self):
                callbacks.append("list iter")
                return super().__iter__()

            def __len__(self):
                callbacks.append("list len")
                return super().__len__()

        class CustomTuple(tuple):
            def __iter__(self):
                callbacks.append("tuple iter")
                return super().__iter__()

            def __len__(self):
                callbacks.append("tuple len")
                return super().__len__()

        class CustomIterable:
            def __iter__(self):
                callbacks.append("arbitrary iter")
                return iter(["11"])

        for label, call in (
            ("bundle list subclass", lambda c: c.bundle(CustomList([operation]), key="b")),
            ("bundle tuple subclass", lambda c: c.bundle(CustomTuple((operation,)), key="b")),
            ("compose steps list subclass", lambda c: c.compose("Project", ["11"], CustomList([step]), key="c")),
            ("compose steps tuple subclass", lambda c: c.compose("Project", ["11"], CustomTuple((step,)), key="c")),
            ("compose ids list subclass", lambda c: c.compose("Project", CustomList(["11"]), [step], key="c")),
            ("compose ids tuple subclass", lambda c: c.compose("Project", CustomTuple(("11",)), [step], key="c")),
            ("compose ids arbitrary iterable", lambda c: c.compose("Project", CustomIterable(), [step], key="c")),
            ("compose ids string", lambda c: c.compose("Project", "11", [step], key="c")),
            ("compose ids mapping", lambda c: c.compose("Project", {"11": "other"}, [step], key="c")),
        ):
            with self.subTest(label=label):
                callbacks.clear()
                server = FakeServer()
                server.script("/apply", {"ok": False, "code": "WIRE.INVALID_STATE"})
                client = connect("http://aip", "t1", FP, transport=server)
                with self.assertRaises(AipError) as failure:
                    call(client)
                self.assertEqual(failure.exception.code, "WIRE.BAD_REQUEST")
                self.assertEqual(callbacks, [])
                self.assertEqual(server.calls, [])
                self.assertEqual(client.pending(), [])

    def test_sequence_type_admission_does_not_compare_custom_metaclasses(self):
        callbacks = []

        class CallbackMeta(type):
            def __eq__(self, other):
                callbacks.append("type equality")
                return False

        class CustomList(list, metaclass=CallbackMeta):
            def __iter__(self):
                callbacks.append("iter")
                return super().__iter__()

        server = FakeServer()
        client = connect("http://aip", "t1", FP, transport=server)
        custom = CustomList([1])
        with self.assertRaises(AipError) as failure:
            client.apply({"apply": "Project.archive", "input": {"value": custom}}, key="raw")
        self.assertEqual(failure.exception.code, "WIRE.BAD_VALUE")
        self.assertEqual(callbacks, [])
        self.assertEqual(server.calls, [])
        self.assertEqual(client.pending(), [])

    def test_json_admission_does_not_consult_custom_class_property(self):
        callbacks = []

        class FalseDict:
            @property
            def __class__(self):
                callbacks.append("class property")
                return dict

        server = FakeServer()
        client = connect("http://aip", "t1", FP, transport=server)
        for invoke in (lambda: client.apply(FalseDict(), key="a"),
                       lambda: client.status(FalseDict(), key="a"),
                       lambda: client.operation("inspect", FalseDict()),
                       lambda: client.jobs.enqueue("inspect", FalseDict(), key="j")):
            with self.assertRaises(AipError) as failure:
                invoke()
            self.assertEqual(failure.exception.code, "WIRE.BAD_VALUE")
        self.assertEqual(callbacks, [])
        self.assertEqual(server.calls, [])
        self.assertEqual(client.pending(), [])

    def test_bundle_compose_native_tuple_convenience_and_nested_json_validation(self):
        operation = {"apply": "Project.archive", "target": {"ids": ["10"]}}
        step = {"transition": "archive"}
        server = FakeServer()
        stored = {"ok": True, "applied": [{"changed": ["10"], "unchanged": []}], "created": [], "tags": ["Project"]}
        server.script("/apply", stored, {**stored, "applied": [{"changed": ["11"], "unchanged": []}]})
        client = connect("http://aip", "t1", FP, transport=server)
        self.assertTrue(client.bundle((operation,), key="b")["ok"])
        self.assertTrue(client.compose("Project", ("11",), (step,), key="c")["ok"])
        self.assertEqual([c[2]["request"] for c in server.calls if c[0] == "/apply"], [
            {"atomic": [operation]},
            {"compose": "Project", "targets": {"ids": ["11"]}, "steps": [step]},
        ])
        self.assertEqual(client.pending(), [])
        before = list(server.calls)
        # Native tuple is allowed only as the helper's explicitly documented
        # outer sequence, not silently converted at arbitrary JSON nesting.
        for invoke in (lambda: client.bundle(({"apply": "Project.archive", "target": {"ids": ("10",)}},), key="bad"),
                       lambda: client.compose("Project", ("11",), ({"transition": "archive", "input": {"x": (1, 2)}},), key="bad")):
            with self.assertRaises(AipError) as failure:
                invoke()
            self.assertEqual(failure.exception.code, "WIRE.BAD_VALUE")
        self.assertEqual(server.calls, before)
        self.assertEqual(client.pending(), [])

    def test_public_output_validator_rejects_custom_containers_without_callbacks(self):
        from aip_sdk import validate_operation_output
        calls = []

        class CustomDict(dict):
            def items(self):
                calls.append("items")
                return super().items()

            def keys(self):
                calls.append("keys")
                return super().keys()

        class CustomList(list):
            def __iter__(self):
                calls.append("iter")
                return super().__iter__()

        fields = {"value": {"type": "Json"}}
        for value, descriptors in (
            (CustomDict(value=1), fields),
            ({"value": CustomDict(x=1)}, fields),
            ({"value": CustomList([1])}, fields),
            ({"value": 1}, CustomDict(fields)),
            ({"value": 1}, {"value": CustomDict(type="Json")}),
        ):
            with self.subTest(value_type=type(value), descriptor_type=type(descriptors)):
                with self.assertRaises(AipError) as caught:
                    validate_operation_output(value, descriptors, "legacy")
                self.assertEqual(caught.exception.code, "CLIENT.PROTOCOL_ERROR")
        self.assertEqual(calls, [])
        shared = {"count": 1}
        good = {"value": [shared, shared]}
        self.assertEqual(validate_operation_output(good, fields, "legacy"), good)

    def test_escaped_surrogate_in_json_response_is_protocol_error(self):
        server = FakeServer()
        server.script("/read", {"ok": True, "contractFingerprint": FP, "rows": ["\ud800"]})
        client = connect("http://aip", "t1", FP, transport=server)
        with self.assertRaises(AipError) as failure:
            client.read({"read": "Event"})
        self.assertEqual(failure.exception.code, "CLIENT.PROTOCOL_ERROR")

    def test_discovery_rejects_malformed_catalog_before_operation_dispatch(self):
        for operations in (None, [], {"inspect": None}, {"inspect": {"output": []}},
                           {"inspect": {"output": {}, "input": None}},
                           {"inspect": {"output": {}, "lifetime": "unknown"}}):
            with self.subTest(operations=operations):
                server = FakeServer()
                server.script("/capabilities",
                              {"ok": True, "contractFingerprint": OTHER, "operations": operations},
                              {"ok": True, "contractFingerprint": FP, "operations": {"inspect": {"output": {}}}})
                server.script("/operation", {"ok": True, "contractFingerprint": FP, "output": {}})
                client = connect("http://aip", "t1", transport=server)
                with self.assertRaises(AipError) as failure:
                    client.operation("inspect", {})
                self.assertEqual(failure.exception.code, "CLIENT.PROTOCOL_ERROR")
                self.assertIsNone(client.contract_fingerprint)
                self.assertEqual([call[0] for call in server.calls], ["/session", "/capabilities"])
                self.assertEqual(client.operation("inspect", {}), {})

    def test_legacy_operation_requires_present_output_even_when_null(self):
        server = FakeServer()
        server.script("/capabilities", {"ok": True, "contractFingerprint": FP})
        server.script("/operation", {"ok": True, "contractFingerprint": FP},
                      {"ok": True, "contractFingerprint": FP, "output": None})
        client = connect("http://aip", "t1", FP, transport=server)
        with self.assertRaises(AipError) as failure:
            client.operation("inspect", {})
        self.assertEqual(failure.exception.code, "CLIENT.PROTOCOL_ERROR")
        self.assertIsNone(client.operation("inspect", {}))

    def test_non_json_requests_do_not_dispatch_or_create_pending_writes(self):
        server = FakeServer()
        client = connect("http://aip", "t1", FP, transport=server)
        cycle = []
        cycle.append(cycle)
        for value in (float("inf"), {1: "coerced"}, (1, 2), cycle, "\ud800"):
            for call in (lambda: client.read({"read": "Event", "value": value}),
                         lambda: client.apply({"apply": "Event.mark", "input": {"value": value}}, key="k"),
                         lambda: client.status({"apply": "Event.mark", "input": {"value": value}}, key="k")):
                with self.assertRaises(AipError) as caught:
                    call()
                self.assertEqual(caught.exception.code, "WIRE.BAD_VALUE")
            self.assertEqual(client.pending(), [])
        self.assertEqual(server.calls, [])
        shared = {"x": [1]}
        server.script("/read", {"ok": True, "contractFingerprint": FP, "rows": []})
        self.assertEqual(client.read({"read": "Event", "a": shared, "b": shared}), [])

    def test_nonfinite_response_is_protocol_error_and_write_remains_pending(self):
        for number in ("NaN", "Infinity", "-Infinity", "1e999"):
            def transport(url, *_):
                if url.endswith("/session"):
                    return json.dumps({"ok": True, "principal": {"actorId": "42"}, "remainingMs": 1000}).encode()
                return ('{"ok":true,"contractFingerprint":"' + FP + '","rows":[' + number + ']}').encode(), {"x-request-id": "req_nonfinite"}
            client = connect("http://aip", "t1", FP, transport=transport)
            with self.assertRaises(AipError) as caught:
                client.read({"read": "Event"})
            self.assertEqual((caught.exception.code, caught.exception.request_id), ("CLIENT.PROTOCOL_ERROR", "req_nonfinite"))
            with self.assertRaises(WriteUnsettled) as caught:
                client.apply({"apply": "Event.mark"}, key="k", retries=0)
            self.assertEqual(caught.exception.request_id, "req_nonfinite")
            self.assertEqual(client.pending(), ["k"])

    def test_email_whitespace_matches_unicode_white_space_contract(self):
        from aip_sdk import validate_operation_output

        fields = {"email": {"type": "Email"}}
        # Python str.isspace additionally includes U+001C..U+001F; Rust/JS use Unicode White_Space.
        good = {"email": "a\x1cb@example.test"}
        self.assertEqual(validate_operation_output(good, fields, "legacy"), good)
        for separator in ("\t", "\u0085", "\u00a0", "\u2003", "\u202f", "\u3000"):
            with self.assertRaises(AipError):
                validate_operation_output({"email": f"a{separator}b@example.test"}, fields, "legacy")

    def test_worker_numeric_contract_preserves_int64_and_rejects_nonfinite(self):
        from aip_sdk import validate_operation_output

        fields = {"exact": {"type": "Int64"}, "approx": {"type": "Float", "nullable": True}}
        for exact in ("-9223372036854775808", "9223372036854775807", "9007199254740993", "0"):
            good = {"exact": exact, "approx": 0.125}
            self.assertEqual(validate_operation_output(good, fields, "safe-number-v13"), good)
        for exact in ("9223372036854775808", "-9223372036854775809", "-0", "01", "+1", 1):
            with self.assertRaises(AipError):
                validate_operation_output({"exact": exact, "approx": None}, fields, "safe-number-v13")
        for approx in (float("nan"), float("inf"), float("-inf"), "NaN", True, 10**1000):
            with self.assertRaises(AipError):
                validate_operation_output({"exact": "1", "approx": approx}, fields, "safe-number-v13")

    def test_nested_record_optional_and_nullable_are_independent(self):
        from aip_sdk import validate_operation_output

        fields = {"result": {"type": "Record", "nullable": False, "fields": {
            "name": {"type": "Text", "nullable": True},
            "note": {"type": "Text", "nullable": False, "optional": True},
            "detail": {"type": "Record", "nullable": False, "fields": {
                "active": {"type": "Bool", "nullable": False},
                "scores": {"type": "List<Int,2>", "nullable": False},
            }},
        }}}
        good = {"result": {"name": None, "detail": {"active": True, "scores": [1, 2]}}}
        self.assertEqual(validate_operation_output(good, fields, "safe-number-v13"), good)
        for bad in [
            {"result": {"detail": {"active": True, "scores": []}}},
            {"result": {"name": None, "note": None, "detail": {"active": True, "scores": []}}},
            {"result": {"name": None, "detail": {"active": True, "scores": [1, 2, 3]}}},
            {"result": {"name": None, "detail": {"active": 1, "scores": []}}},
            {"result": {"name": None, "detail": {"active": True, "scores": [], "extra": True}}},
            {"result": {"name": "x" * 4097, "detail": {"active": True, "scores": []}}},
        ]:
            with self.assertRaises(AipError):
                validate_operation_output(bad, fields, "safe-number-v13")

    def test_absent_record_values_cannot_hide_invalid_descriptors(self):
        from aip_sdk import validate_operation_output
        leaf = {"type": "Text", "optional": True}
        valid = {"type": "Record", "nullable": True, "fields": {"note": leaf}}
        invalid = [
            {**valid, "fields": {"note": {"type": "List<Text,9>", "optional": True}}},
            {**valid, "fields": {"note": {"type": "Float", "optional": True}}},
            {**valid, "fields": {"note\n": leaf}},
            {**valid, "fields": {"note": {"type": "Record", "optional": True, "fields": {
                "deeper": {"type": "Record", "optional": True, "fields": {"leaf": leaf}}}}}},
            {**valid, "fields": {f"k{i}": leaf for i in range(9)}},
        ]
        for wire in ("legacy", "safe-number-v13", "decimal-string-v13"):
            for value in (None, {}):
                self.assertEqual(validate_operation_output({"data": value}, {"data": valid}, wire), {"data": value})
                for descriptor in invalid:
                    with self.subTest(wire=wire, descriptor=descriptor), self.assertRaises(AipError):
                        validate_operation_output({"data": value}, {"data": descriptor}, wire)

    def test_combined_typed_output_boundaries_on_every_id_wire(self):
        from aip_sdk import validate_operation_output

        fields = {
            "exact": {"type": "Int64"},
            "approx": {"type": "Float", "nullable": True},
            "items": {"type": "List<Int,2>"},
            "detail": {"type": "Record", "fields": {
                "name": {"type": "Text", "nullable": True},
                "note": {"type": "Text", "optional": True},
                "labels": {"type": "List<Text,2>"},
            }},
        }
        good = {"exact": "9223372036854775807", "approx": None,
                "items": [-9007199254740991, 9007199254740991],
                "detail": {"name": None, "labels": ["가" * 1365 + "a", "😀"]}}
        for wire in ("legacy", "safe-number-v13", "decimal-string-v13"):
            self.assertEqual(validate_operation_output(good, fields, wire), good)
            for bad in [
                {**good, "exact": "9223372036854775808"},
                {**good, "exact": 1},
                {**good, "approx": float("inf")},
                {**good, "items": [9007199254740992]},
                {**good, "items": [None]},
                {**good, "items": [1, 2, 3]},
                {**good, "detail": {"labels": []}},
                {**good, "detail": {**good["detail"], "note": None}},
                {**good, "detail": {**good["detail"], "extra": True}},
                {**good, "detail": {"name": None, "labels": ["가" * 1366]}},
                {**good, "detail": {"name": None, "labels": ["\x00"]}},
                {**good, "detail": {"name": None, "labels": ["\ud800"]}},
            ]:
                with self.subTest(wire=wire, bad=bad), self.assertRaises(AipError):
                    validate_operation_output(bad, fields, wire)

    def test_session_returns_the_verified_actor_id_from_aip(self):
        server = FakeServer()
        client = connect("http://aip", "t1", transport=server)

        self.assertEqual(client.session(), {"actorId": "42"})
        self.assertEqual([call[0] for call in server.calls], ["/session"])

    def test_session_identity_and_expiry_metadata_match_authenticated_scope(self):
        def client_for(token, actor, remaining):
            return connect("http://aip", token, FP, transport=lambda *_: json.dumps({
                "ok": True, "principal": {"actorId": actor}, "remainingMs": remaining
            }).encode())
        for actor in ("-9223372036854775808", "9223372036854775807", "00000000-0000-0000-0000-000000000001"):
            self.assertEqual(client_for("t1", actor, 1).session(), {"actorId": actor})
        self.assertEqual(client_for(None, None, None).session(), {"actorId": None})
        for token, actor, remaining in [
            (None, "42", None), (None, None, 1), ("t1", None, 1),
            ("t1", "9223372036854775808", 1), ("t1", "-9223372036854775809", 1),
            ("t1", "9" * 36, 1), ("t1", "42", None), ("t1", "42", 0),
            ("t1", "42", True), ("t1", "42", float("inf")),
        ]:
            with self.assertRaises(AipError) as failure:
                client_for(token, actor, remaining).session()
            self.assertEqual(failure.exception.code, "CLIENT.PROTOCOL_ERROR")

    def test_capability_rediscovery_does_not_retain_previous_id_wire_or_token_catalog(self):
        server = FakeServer()
        fields = {"value": {"type": "Id"}}
        catalog = {"ok": True, "contractFingerprint": FP, "operations": {
            "inspect": {"input": {}, "output": fields, "lifetime": "sync"}
        }}
        server.script("/capabilities", {**catalog, "idWire": "safe-number-v13"},
                      {**catalog, "idWire": "unknown"}, catalog,
                      {**catalog, "operations": {"inspect": {"input": {}, "output": {"value": {"type": "Text"}}, "lifetime": "sync"}}})
        server.script("/operation", {"ok": True, "contractFingerprint": FP, "output": {"value": 42}},
                      {"ok": True, "contractFingerprint": FP, "output": {"value": "42"}},
                      {"ok": True, "contractFingerprint": FP, "output": {"value": "renewed"}})
        client = connect("http://aip", "t1", FP, transport=server)
        self.assertEqual(client.operation("inspect", {}), {"value": 42})
        with self.assertRaises(AipError) as failure:
            client.discover()
        self.assertEqual(failure.exception.code, "CLIENT.PROTOCOL_ERROR")
        self.assertEqual(client.operation("inspect", {}), {"value": "42"})
        self.assertEqual(client.replace_session("t2"), [])
        self.assertEqual(client.operation("inspect", {}), {"value": "renewed"})
        discoveries = [call[1]["authorization"] for call in server.calls if call[0] == "/capabilities"]
        self.assertEqual(discoveries, ["Bearer t1", "Bearer t1", "Bearer t1", "Bearer t2"])

    def test_every_request_declares_the_sdk_identity_header_and_the_version_is_exposed(self):
        import aip_sdk

        self.assertEqual(aip_sdk.SDK_IDENTITY, f"python/{aip_sdk.__version__}")
        self.assertRegex(aip_sdk.SDK_IDENTITY, r"^python/\d+\.\d+\.\d+(rc\d+)?$")
        server = FakeServer()
        server.script("/capabilities", {"ok": True, "contractFingerprint": FP, "operations": {}})
        server.script("/read", {"ok": True, "rows": [], "deps": [], "contractFingerprint": FP})
        client = connect("http://aip", "t1", transport=server)
        client.session()
        client.read({"read": "Event", "select": ["id"]})
        self.assertGreaterEqual(len(server.calls), 3)
        for path, headers, _body in server.calls:
            self.assertEqual(headers.get("x-aip-sdk"), aip_sdk.SDK_IDENTITY, path)

    def test_a_different_server_protocol_major_warns_but_discovery_still_works(self):
        import warnings

        import aip_sdk

        def discover(extra):
            server = FakeServer()
            server.script("/capabilities", {"ok": True, "contractFingerprint": FP, "operations": {}, **extra})
            client = connect("http://aip", "t1", transport=server)
            with warnings.catch_warnings(record=True) as caught:
                warnings.simplefilter("always")
                response = client.discover()
            self.assertEqual(client.contract_fingerprint, FP, "the contract check is unchanged")
            return response, [w for w in caught if issubclass(w.category, aip_sdk.AipProtocolWarning)]

        same_minor_newer = f"aip-protocol/{aip_sdk.PROTOCOL.split('/')[1].split('.')[0]}.9"
        for label, extra in (("same major", {"protocol": aip_sdk.PROTOCOL}), ("same major, newer minor", {"protocol": same_minor_newer}), ("older engine without the field", {})):
            _, warned = discover(extra)
            self.assertEqual(warned, [], label)
        for label, value in (("other major", "aip-protocol/9.0"), ("0.x engine", "aip-protocol/0.1"), ("garbage", "not-a-protocol"), ("non string", 7)):
            response, warned = discover({"protocol": value})
            self.assertEqual(len(warned), 1, label)
            self.assertIn("major", str(warned[0].message))
            self.assertEqual(response["protocol"], value)

    def test_discovers_fingerprint_and_sends_it_on_contract_paths(self):
        server = FakeServer()
        server.script("/capabilities", {"ok": True, "contractFingerprint": FP, "operations": {}})
        server.script("/read", {"ok": True, "rows": [{"id": "11"}], "deps": [], "contractFingerprint": FP})
        client = connect("http://aip", "t1", transport=server)
        self.assertEqual(client.read({"read": "Event", "select": ["id"]}), [{"id": "11"}])
        capabilities = next(c for c in server.calls if c[0] == "/capabilities")
        read = next(c for c in server.calls if c[0] == "/read")
        self.assertNotIn("x-aip-contract", capabilities[1])
        self.assertEqual(read[1]["x-aip-contract"], FP)
        self.assertEqual(read[1]["authorization"], "Bearer t1")

    def test_unsettled_write_cannot_be_retargeted_by_discovery(self):
        server = FakeServer()
        server.script("/capabilities", {"ok": True, "contractFingerprint": FP},
                      {"ok": True, "contractFingerprint": OTHER})
        server.script("/apply", ConnectionResetError(),
                      {"ok": True, "changed": ["11"], "unchanged": [], "tags": ["Event"], "replayed": True})
        client = connect("http://aip", "t1", transport=server)
        request = {"apply": "Event.mark", "target": {"ids": ["11"]}}
        with self.assertRaises(WriteUnsettled):
            client.apply(request, key="pending-contract", retries=0)
        with self.assertRaises(AipError) as caught:
            client.discover()
        self.assertEqual(caught.exception.code, "WIRE.CONTRACT_MISMATCH")
        self.assertEqual(client.contract_fingerprint, FP)
        self.assertEqual(client.pending(), ["pending-contract"])
        self.assertEqual(client.retry_pending()[0]["key"], "pending-contract")
        self.assertTrue(all(call[1]["x-aip-contract"] == FP for call in server.calls if call[0] == "/apply"))

    def test_bounded_http_response_checks_header_and_actual_bytes(self):
        from io import BytesIO
        from unittest.mock import patch
        from aip_sdk import _read_bounded_response

        class Reply(BytesIO):
            def __init__(self, body, headers):
                super().__init__(body)
                self.headers = headers

        with patch("aip_sdk._MAX_RESPONSE_BYTES", 8):
            self.assertEqual(_read_bounded_response(Reply(b'{}', {"content-type": "application/json"})), b'{}')
            chunked = Reply(b'{}', {"content-length": "4", "transfer-encoding": "chunked"})
            self.assertEqual(_read_bounded_response(chunked), b'{}')
            bodyless = Reply(b'', {"content-length": "4"})
            bodyless.status = 304
            self.assertEqual(_read_bounded_response(bodyless), b'')
            with self.assertRaises(AipError) as truncated:
                _read_bounded_response(Reply(b'{}', {"content-length": "4"}))
            self.assertEqual(truncated.exception.code, "CLIENT.NETWORK_ERROR")
            for body, headers in ((b'{}', {"content-type": "text/html"}),
                                  (b'{}', {"content-length": "9"}),
                                  (b'{}', {"content-length": "9" * 5000}),
                                  (b'123456789', {})):
                with self.assertRaises(AipError) as caught:
                    _read_bounded_response(Reply(body, headers))
                self.assertEqual(caught.exception.code, "CLIENT.PROTOCOL_ERROR")

    def test_fingerprint_requires_exact_string_without_trailing_newline(self):
        for malformed in (FP + "\n", 123, True):
            with self.assertRaises(AipError) as caught:
                connect("http://aip", "t1", malformed)
            self.assertEqual(caught.exception.code, "CLIENT.PROTOCOL_ERROR")

    def test_pinned_fingerprint_detects_a_different_deployment(self):
        server = FakeServer()
        server.script("/capabilities", {"ok": True, "contractFingerprint": OTHER})
        server.script("/operation", {"ok": True, "output": {"length": 3}, "contractFingerprint": OTHER})
        client = connect("http://aip", "t1", FP, transport=server)
        with self.assertRaises(AipError) as caught:
            client.discover()
        self.assertEqual(caught.exception.code, "WIRE.CONTRACT_MISMATCH")
        server.script("/capabilities", {"ok": True, "contractFingerprint": OTHER, "operations": {}})
        with self.assertRaises(AipError) as caught:
            client.operation("textLength", {"text": "abc"})
        self.assertEqual(caught.exception.code, "WIRE.CONTRACT_MISMATCH")

    def test_operation_rejects_output_that_does_not_match_discovered_contract(self):
        server = FakeServer()
        server.script("/capabilities", {
            "ok": True,
            "contractFingerprint": FP,
            "operations": {
                "textLength": {
                    "input": {"text": {"type": "Text", "nullable": False}},
                    "output": {"length": {"type": "Int", "nullable": False}},
                },
            },
        })
        server.script("/operation", {"ok": True, "output": {"length": "three"}, "contractFingerprint": FP})
        client = connect("http://aip", "t1", transport=server)
        with self.assertRaises(AipError) as caught:
            client.operation("textLength", {"text": "abc"})
        self.assertEqual(caught.exception.code, "CLIENT.PROTOCOL_ERROR")

    def test_declared_structured_operation_input_is_bounded_before_transport(self):
        server = FakeServer()
        fields = {
            "detail": {"type": "Record", "fields": {
                "labels": {"type": "List<Text,2>"},
                "note": {"type": "Text", "optional": True, "nullable": True},
            }},
            "exact": {"type": "Int64"},
            "approx": {"type": "Float", "nullable": True},
        }
        server.script("/capabilities", {
            "ok": True, "contractFingerprint": FP,
            "operations": {"measure": {"input": fields, "output": {"ok": {"type": "Bool"}}}},
        })
        server.script("/operation", {"ok": True, "output": {"ok": True}, "contractFingerprint": FP})
        client = connect("http://aip", "t1", FP, transport=server)
        valid = {"detail": {"labels": ["가" * 1365 + "x"]}, "exact": "-9223372036854775808", "approx": None}
        invalid = [
            {**valid, "detail": {"labels": ["가" * 1366]}},
            {**valid, "detail": {"labels": ["a", "b", "c"]}},
            {**valid, "detail": {"labels": [], "extra": True}},
            {**valid, "exact": "9223372036854775808"},
            {**valid, "approx": float("inf")},
            {"exact": "1", "approx": None},
        ]
        for value in invalid:
            with self.assertRaises(AipError) as failure:
                client.operation("measure", value)
            self.assertEqual(failure.exception.code, "WIRE.BAD_VALUE")
        self.assertEqual([call[0] for call in server.calls], ["/session", "/capabilities"])
        self.assertEqual(client.operation("measure", valid), {"ok": True})
        self.assertEqual([call[0] for call in server.calls], ["/session", "/capabilities", "/operation"])

    def test_pinned_operation_discovers_before_rejecting_malformed_output(self):
        server = FakeServer()
        server.script("/capabilities", {
            "ok": True,
            "contractFingerprint": FP,
            "operations": {
                "textLength": {
                    "output": {"length": {"type": "Int", "nullable": False}},
                },
            },
        })
        server.script("/operation", {"ok": True, "output": {"length": "three"}, "contractFingerprint": FP})
        client = connect("http://aip", "t1", FP, transport=server)
        with self.assertRaises(AipError) as caught:
            client.operation("textLength", {"text": "abc"})
        self.assertEqual(caught.exception.code, "CLIENT.PROTOCOL_ERROR")
        self.assertEqual([call[0] for call in server.calls], ["/session", "/capabilities", "/operation"])

    def test_discovered_operation_descriptors_are_isolated_from_returned_catalog(self):
        server = FakeServer()
        capabilities = {
            "ok": True,
            "contractFingerprint": FP,
            "operations": {
                "textLength": {
                    "output": {"length": {"type": "Int", "nullable": False}},
                },
            },
        }
        server.script("/capabilities", capabilities)
        server.script("/operation", {"ok": True, "output": {"length": "three"}, "contractFingerprint": FP})
        client = connect("http://aip", "t1", transport=server)
        catalog = client.discover()
        catalog["operations"]["textLength"]["output"]["length"]["type"] = "Text"
        with self.assertRaises(AipError) as caught:
            client.operation("textLength", {"text": "abc"})
        self.assertEqual(caught.exception.code, "CLIENT.PROTOCOL_ERROR")

    def test_invalid_operation_output_keeps_request_id_without_echoing_payload(self):
        for body_id, header_id, expected in (("trace-operation-123", None, "trace-operation-123"),
                                            ("bad", "trace-header-123", "trace-header-123"),
                                            ("bad", None, None)):
            with self.subTest(body_id=body_id, header_id=header_id):
                server = FakeServer()
                server.script("/capabilities", {"ok": True, "contractFingerprint": FP,
                              "operations": {"inspect": {"output": {"count": {"type": "Int", "nullable": False}}}}})
                server.script("/operation", {"ok": True, "contractFingerprint": FP, "requestId": body_id,
                                             "output": {"count": "private-output-value"}})
                def transport(url, headers, body, timeout):
                    raw = server(url, headers, body, timeout)
                    return (raw, {"x-request-id": header_id}) if url.endswith("/operation") and header_id else raw
                client = connect("http://aip", "t1", FP, transport=transport)
                with self.assertRaises(AipError) as caught:
                    client.operation("inspect", {})
                self.assertEqual((caught.exception.code, caught.exception.request_id),
                                 ("CLIENT.PROTOCOL_ERROR", expected))
                self.assertNotIn("private-output-value", str(caught.exception))

    def test_failed_capability_refresh_does_not_leave_stale_operation_descriptors(self):
        server = FakeServer()
        server.script("/capabilities",
                      {"ok": True, "contractFingerprint": FP, "operations": {
                          "textLength": {"output": {"length": {"type": "Int", "nullable": False}}},
                      }},
                      {"ok": False, "code": "WIRE.DB_UNAVAILABLE"},
                      {"ok": True, "contractFingerprint": FP, "operations": {
                          "textLength": {"output": {"length": {"type": "Text", "nullable": False}}},
                      }})
        server.script("/operation", {"ok": True, "output": {"length": "three"}, "contractFingerprint": FP})
        client = connect("http://aip", "t1", transport=server)
        client.discover()
        with self.assertRaises(AipError) as caught:
            client.discover()
        self.assertEqual(caught.exception.code, "WIRE.DB_UNAVAILABLE")
        self.assertEqual(client.operation("textLength", {"text": "abc"}), {"length": "three"})
        self.assertEqual([call[0] for call in server.calls].count("/capabilities"), 3)

    def test_lost_response_is_resent_with_the_same_key_and_body(self):
        server = FakeServer()
        server.script("/apply", ConnectionResetError(), {"ok": False, "code": "WIRE.COMMIT_UNKNOWN"},
                      {"ok": True, "changed": ["11"], "unchanged": [], "tags": ["Event"], "replayed": True})
        client = connect("http://aip", "t1", FP, transport=server)
        result = client.apply({"apply": "Event.mark", "target": {"ids": ["11"]}}, key="k1")
        self.assertTrue(result["recovered"])
        bodies = [c[2] for c in server.calls if c[0] == "/apply"]
        self.assertEqual(len(bodies), 3)
        self.assertTrue(all(body == bodies[0] and body["key"] == "k1" for body in bodies))
        self.assertEqual(client.pending(), [])

    def test_malformed_write_error_code_keeps_the_implicit_pending_key(self):
        request = {"apply": "Event.mark", "target": {"ids": ["11"]}}
        for code in ("", " ", "BAD_VALUE", "CLIENT.PROTOCOL_ERROR", "WIRE.", "WIRE.1BAD", "WIRE.bad",
                     "WIRE.BAD_VALUE\n", "WIRE.BAD VALUE", "WIRE.BAD.VALUE", None, 123):
            with self.subTest(code=code):
                server = FakeServer()
                server.script("/apply", OSError("response lost after commit"), {"ok": False, "code": code},
                              {"ok": True, "changed": ["11"], "unchanged": [], "tags": ["Event"], "replayed": True})
                client = connect("http://aip", "t1", FP, transport=server)
                with self.assertRaises(WriteUnsettled) as first:
                    client.apply(request, retries=0)
                key = first.exception.key
                with self.assertRaises(WriteUnsettled) as second:
                    client.apply(request, retries=0)
                self.assertEqual(second.exception.key, key)
                self.assertEqual(client.pending(), [key])
                result = client.apply(request, retries=0)
                self.assertTrue(result["recovered"] and result["replayed"])
                self.assertEqual(client.pending(), [])
                bodies = [c[2] for c in server.calls if c[0] == "/apply"]
                self.assertEqual(bodies, [{"request": request, "key": key}] * 3)

    def test_valid_write_error_codes_still_settle_implicit_pending_keys(self):
        request = {"apply": "Event.mark", "target": {"ids": ["11"]}}
        # The SDK validates the documented wire-code grammar, not a closed list.
        for code in ("WIRE.INVALID_STATE", "WIRE.FUTURE_REFUSAL_2"):
            with self.subTest(code=code):
                server = FakeServer()
                server.script("/apply", OSError("response lost after commit"), {"ok": False, "code": code})
                client = connect("http://aip", "t1", FP, transport=server)
                with self.assertRaises(WriteUnsettled) as first:
                    client.apply(request, retries=0)
                self.assertEqual(client.apply(request, retries=0)["code"], code)
                self.assertEqual(client.pending(), [])
                bodies = [c[2] for c in server.calls if c[0] == "/apply"]
                self.assertEqual(bodies, [{"request": request, "key": first.exception.key}] * 2)

    def test_pending_write_survives_a_later_preexecution_rejection(self):
        request = {"apply": "Event.mark", "target": {"ids": ["11"]}}
        server = FakeServer()
        server.script("/apply", TimeoutError(), {"ok": False, "code": "WIRE.DB_UNAVAILABLE"},
                      {"ok": True, "changed": ["11"], "unchanged": [], "tags": ["Event"], "replayed": True})
        client = connect("http://aip", "t1", FP, transport=server)
        with self.assertRaises(WriteUnsettled):
            client.apply(request, key="pending", retries=0)
        self.assertEqual(client.retry_pending(), [])
        self.assertEqual(client.pending(), ["pending"])
        result = client.apply(request, retries=0)
        self.assertTrue(result["recovered"] and result["replayed"])
        self.assertEqual(client.pending(), [])
        self.assertEqual({c[2]["key"] for c in server.calls if c[0] == "/apply"}, {"pending"})

    def test_retry_rejected_before_execution_stays_unsettled(self):
        server = FakeServer()
        server.script("/apply", TimeoutError(), {"ok": False, "code": "WIRE.DB_UNAVAILABLE"}, {"ok": False, "code": "WIRE.DB_UNAVAILABLE"})
        client = connect("http://aip", "t1", FP, transport=server)
        with self.assertRaises(WriteUnsettled) as caught:
            client.apply({"apply": "Event.mark", "target": {"ids": ["11"]}}, key="k2")
        self.assertEqual(caught.exception.key, "k2")
        self.assertEqual(client.pending(), ["k2"])
        mismatch = client.apply({"apply": "Event.mark", "target": {"ids": ["12"]}}, key="k2")
        self.assertEqual(mismatch["code"], "WIRE.IDEMPOTENCY_MISMATCH")

    def test_first_attempt_business_rejection_is_final(self):
        server = FakeServer()
        server.script("/apply", {"ok": False, "code": "WIRE.INVALID_STATE"})
        client = connect("http://aip", "t1", FP, transport=server)
        self.assertEqual(client.apply({"apply": "Event.mark", "target": {"ids": ["11"]}}, key="k3")["code"], "WIRE.INVALID_STATE")
        self.assertEqual(client.pending(), [])

    def test_fresh_session_observation_preserves_bound_actor(self):
        server = FakeServer()
        client = connect("http://aip", "t1", FP, transport=server)
        self.assertEqual(client.check_session(), {"actorId": "42", "remainingMs": 1000})
        self.assertEqual(client.session(), {"actorId": "42"})
        self.assertEqual(len(server.calls), 1)
        server.actors["t1"] = "7"
        with self.assertRaises(AipError) as failure:
            client.check_session()
        self.assertEqual(failure.exception.code, "WIRE.UNAUTHENTICATED")
        before = len(server.calls)
        for invoke in (lambda: client.read({"read": "Event"}),
                       lambda: client.apply({"apply": "Event.mark", "target": {"ids": ["11"]}}, key="not-dispatched")):
            with self.assertRaises(AipError) as rejected:
                invoke()
            self.assertEqual(rejected.exception.code, "WIRE.UNAUTHENTICATED")
        self.assertEqual(len(server.calls), before)
        self.assertEqual(client.pending(), [])
        self.assertEqual(client.session(), {"actorId": "42"})
        self.assertEqual(client.replace_session("t2"), [])
        self.assertEqual(client.check_session()["actorId"], "42")

    def test_fresh_session_rejects_fractional_and_unsafe_lifetimes(self):
        for remaining in (1.5, (1 << 53), True, 0, None):
            with self.subTest(remaining=remaining):
                client = connect("http://aip", "t1", FP, transport=lambda *_: json.dumps(
                    {"ok": True, "principal": {"actorId": "42"}, "remainingMs": remaining}).encode())
                with self.assertRaises(AipError) as failure:
                    client.check_session()
                self.assertEqual(failure.exception.code, "CLIENT.PROTOCOL_ERROR")

    def test_observed_principal_change_keeps_active_write_unsettled(self):
        server = FakeServer()
        request = {"apply": "Event.mark", "target": {"ids": ["11"]}}
        receipt = {"ok": True, "changed": [], "unchanged": ["11"], "tags": [], "replayed": True}
        server.script("/apply", receipt, receipt)

        def transport(url, headers, body, timeout):
            reply = server(url, headers, body, timeout)
            if url.endswith("/apply") and headers["authorization"] == "Bearer t1":
                server.actors["t1"] = "7"
                with self.assertRaises(AipError) as changed:
                    client.check_session()
                self.assertEqual(changed.exception.code, "WIRE.UNAUTHENTICATED")
            return reply

        client = connect("http://aip", "t1", FP, transport=transport)
        with self.assertRaises(WriteUnsettled):
            client.apply(request, key="actor-fence", retries=2)
        self.assertEqual(client.pending(), ["actor-fence"])
        self.assertEqual([h["authorization"] for path, h, _ in server.calls if path == "/apply"], ["Bearer t1"])
        self.assertEqual([r["key"] for r in client.replace_session("t2")], ["actor-fence"])
        self.assertEqual(client.pending(), [])

    def test_write_retries_do_not_cross_reentrant_session_renewal(self):
        server = FakeServer()
        request = {"apply": "Event.mark", "target": {"ids": ["11"]}}
        receipt = {"ok": True, "changed": [], "unchanged": ["11"], "tags": [], "replayed": True}
        server.script("/apply", OSError("lost"), receipt)

        def transport(url, headers, body, timeout):
            if url.endswith("/apply") and headers["authorization"] == "Bearer t1":
                client.replace_session("t2")
            return server(url, headers, body, timeout)

        client = connect("http://aip", "t1", FP, transport=transport)
        with self.assertRaises(WriteUnsettled):
            client.apply(request, key="fenced", retries=2)
        self.assertEqual(client.pending(), ["fenced"])
        self.assertEqual([h["authorization"] for path, h, _ in server.calls if path == "/apply"], ["Bearer t1"])
        self.assertEqual([r["key"] for r in client.retry_pending()], ["fenced"])
        self.assertEqual([h["authorization"] for path, h, _ in server.calls if path == "/apply"],
                         ["Bearer t1", "Bearer t2"])

    def test_session_renewal_keeps_principal_scope(self):
        server = FakeServer()
        server.script("/apply", OSError(), OSError(), OSError(), {"ok": True, "changed": [], "unchanged": ["11"], "tags": [], "replayed": True})
        client = connect("http://aip", "t1", FP, transport=server)
        with self.assertRaises(WriteUnsettled):
            client.apply({"apply": "Event.mark", "target": {"ids": ["11"]}}, key="k4")
        with self.assertRaises(ScopeConflict):
            client.replace_session("x")
        settled = client.replace_session("t2")
        self.assertEqual([item["key"] for item in settled], ["k4"])
        self.assertEqual(server.calls[-1][1]["authorization"], "Bearer t2")

    def test_overlapping_session_renewal_does_not_restore_older_credential(self):
        for has_pending in (False, True):
            with self.subTest(has_pending=has_pending):
                server = FakeServer(actors={"t1": "42", "t2": "42", "t3": "42"})
                nested = []

                def transport(url, headers, body, timeout):
                    reply = server(url, headers, body, timeout)
                    if url.endswith("/session") and headers.get("authorization") == "Bearer t2":
                        nested.extend(client.replace_session("t3"))
                    return reply

                client = connect("http://aip", "t1", FP, transport=transport)
                request = {"apply": "Event.mark", "target": {"ids": ["11"]}}
                if has_pending:
                    server.script("/apply", OSError("lost acknowledgement"),
                                  {"ok": True, "changed": [], "unchanged": ["11"], "tags": [], "replayed": True})
                    with self.assertRaises(WriteUnsettled):
                        client.apply(request, key="pending", retries=0)
                else:
                    self.assertEqual(client.session(), {"actorId": "42"})

                with self.assertRaises(AipError) as failure:
                    client.replace_session("t2")
                self.assertEqual(failure.exception.code, "CLIENT.SCOPE_CHANGED")
                self.assertEqual([entry["key"] for entry in nested], ["pending"] if has_pending else [])
                self.assertEqual(client.pending(), [])
                server.script("/read", {"ok": True, "contractFingerprint": FP, "rows": []})
                self.assertEqual(client.read({"read": "Event"}), [])
                self.assertEqual(server.calls[-1][1]["authorization"], "Bearer t3")
                self.assertEqual([call[1]["authorization"] for call in server.calls if call[0] == "/apply"],
                                 ["Bearer t1", "Bearer t3"] if has_pending else [])

    def test_renewal_during_apply_does_not_reenter_active_pending_key(self):
        for lose_reply in (False, True):
            with self.subTest(lose_reply=lose_reply):
                server = FakeServer()
                nested = []
                request = {"apply": "Event.mark", "target": {"ids": ["11"]}}
                receipt = {"ok": True, "changed": [], "unchanged": ["11"], "tags": [], "replayed": True}
                server.script("/apply", receipt, receipt)

                def transport(url, headers, body, timeout):
                    reply = server(url, headers, body, timeout)
                    if url.endswith("/apply") and headers.get("authorization") == "Bearer t1":
                        nested.extend(client.replace_session("t2"))
                        with self.assertRaises(WriteUnsettled):
                            client.apply(request, key="active", retries=0)
                        if lose_reply:
                            raise OSError("lost acknowledgement")
                    return reply

                client = connect("http://aip", "t1", FP, transport=transport)
                if lose_reply:
                    with self.assertRaises(WriteUnsettled):
                        client.apply(request, key="active", retries=0)
                    self.assertEqual(client.pending(), ["active"])
                else:
                    self.assertTrue(client.apply(request, key="active", retries=0)["ok"])
                    self.assertEqual(client.pending(), [])
                self.assertEqual(nested, [])
                self.assertEqual([call[1]["authorization"] for call in server.calls if call[0] == "/apply"],
                                 ["Bearer t1"])
                recovered = client.retry_pending()
                self.assertEqual([item["key"] for item in recovered], ["active"] if lose_reply else [])
                self.assertEqual(client.pending(), [])
                self.assertEqual([call[1]["authorization"] for call in server.calls if call[0] == "/apply"],
                                 ["Bearer t1", "Bearer t2"] if lose_reply else ["Bearer t1"])

    def test_nested_pending_recovery_skips_already_settled_snapshot_entries(self):
        server = FakeServer()
        request = {"apply": "Event.mark", "target": {"ids": ["11"]}}
        receipt = {"ok": True, "changed": [], "unchanged": ["11"], "tags": [], "replayed": True}
        server.script("/apply", OSError("lost a"), OSError("lost b"), receipt, receipt)
        nested = []
        renew = False

        def transport(url, headers, body, timeout):
            nonlocal renew
            reply = server(url, headers, body, timeout)
            if url.endswith("/apply") and renew:
                renew = False
                nested.extend(client.replace_session("t2"))
            return reply

        client = connect("http://aip", "t1", FP, transport=transport)
        for key in ("a", "b"):
            with self.assertRaises(WriteUnsettled):
                client.apply(request, key=key, retries=0)
        renew = True
        outer = client.retry_pending()
        self.assertEqual([entry["key"] for entry in outer], ["a"])
        self.assertEqual([entry["key"] for entry in nested], ["b"])
        self.assertEqual(client.pending(), [])
        self.assertEqual([(call[2]["key"], call[1]["authorization"])
                          for call in server.calls if call[0] == "/apply"],
                         [("a", "Bearer t1"), ("b", "Bearer t1"),
                          ("a", "Bearer t1"), ("b", "Bearer t2")])

    def test_jobs_files_and_events_use_managed_routes(self):
        server = FakeServer()
        server.script("/capabilities", {"ok": True, "contractFingerprint": FP, "operations": {}})
        server.script("/jobs/enqueue", {"ok": True, "run": {"id": "j1", "state": "QUEUED"}, "contractFingerprint": FP})
        server.script("/files/put", {"ok": True, "file": {"id": "f1", "bucket": "reports", "name": "a.txt", "mediaType": "text/plain", "size": 2}, "contractFingerprint": FP})
        server.script("/files/get", {"ok": True, "file": {"id": "f1", "bucket": "reports", "name": "a.txt", "mediaType": "text/plain", "size": 2}, "base64": "aGk=", "contractFingerprint": FP})
        server.script("/events/read", {"ok": True, "events": [{"cursor": "1", "payload": {}}], "cursor": "1", "contractFingerprint": FP})
        client = connect("http://aip", "t1", FP, transport=server)
        self.assertEqual(client.jobs.enqueue("report", {"text": "x"}, key="r1")["id"], "j1")
        self.assertEqual(client.files.put("reports", "a.txt", b"hi", "text/plain")["id"], "f1")
        self.assertEqual(client.files.get("f1"), b"hi")
        self.assertEqual(client.events.read("notifications")["cursor"], "1")
        enqueue = next(c for c in server.calls if c[0] == "/jobs/enqueue")
        self.assertEqual(enqueue[2], {"operation": "report", "input": {"text": "x"}, "key": "r1", "delayMs": 0})
        self.assertEqual(enqueue[1]["x-aip-contract"], FP)

    def test_event_head_is_the_resume_point_after_expiry_and_validates_its_input(self):
        server = FakeServer()
        server.script("/capabilities", {"ok": True, "contractFingerprint": FP, "operations": {}})
        server.script("/events/head", {"ok": True, "cursor": "41", "contractFingerprint": FP})
        client = connect("http://aip", "t1", FP, transport=server)
        self.assertEqual(client.events.head("notifications"), "41")
        call = next(c for c in server.calls if c[0] == "/events/head")
        self.assertEqual((call[2], call[1]["x-aip-contract"]), ({"stream": "notifications"}, FP))
        for bad in ("", "1bad", "a" * 129, 5):
            with self.assertRaises(AipError) as caught:
                client.events.head(bad)
            self.assertEqual(caught.exception.code, "WIRE.BAD_VALUE")
        server.script("/events/head", {"ok": True, "cursor": 41, "contractFingerprint": FP})
        with self.assertRaises(AipError) as caught:
            client.events.head("notifications")
        self.assertEqual(caught.exception.code, "CLIENT.PROTOCOL_ERROR")

    def test_user_oauth_calls_send_only_the_provider_name_or_the_callback_values_and_never_surface_tokens(self):
        server = FakeServer()
        state = "A" * 43
        link = {"provider": "acme", "scopes": ["read"], "expiresAt": 1900000000, "needsReauthorization": False}
        server.script("/capabilities", {"ok": True, "contractFingerprint": FP, "operations": {}})
        server.script("/oauth/begin", {"ok": True, "authorizeUrl": "https://idp.example/authorize?state=" + state, "expiresInSeconds": 600, "contractFingerprint": FP})
        server.script("/oauth/complete", {"ok": True, "link": link, "contractFingerprint": FP})
        server.script("/oauth/status", {"ok": True, "link": link, "contractFingerprint": FP})
        server.script("/oauth/unlink", {"ok": True, "unlinked": True, "revoked": None, "contractFingerprint": FP})
        client = connect("http://aip", "t1", FP, transport=server)
        self.assertEqual(client.oauth.begin("acme")["expiresInSeconds"], 600)
        self.assertEqual(client.oauth.complete(state, "code-1"), link)
        self.assertEqual(client.oauth.status("acme"), link)
        self.assertEqual(client.oauth.unlink("acme"), {"unlinked": True, "revoked": None})
        sent = {c[0]: c[2] for c in server.calls if c[0].startswith("/oauth/")}
        self.assertEqual(sent, {"/oauth/begin": {"provider": "acme"}, "/oauth/complete": {"state": state, "code": "code-1"},
                                "/oauth/status": {"provider": "acme"}, "/oauth/unlink": {"provider": "acme"}})
        self.assertTrue(all(c[1]["x-aip-contract"] == FP for c in server.calls if c[0].startswith("/oauth/")))
        calls = len(server.calls)
        for bad in (lambda: client.oauth.begin("bad provider"), lambda: client.oauth.begin(5), lambda: client.oauth.status(""),
                    lambda: client.oauth.complete("short", "c"), lambda: client.oauth.complete(state, ""),
                    lambda: client.oauth.complete(state, "has space"), lambda: client.oauth.unlink("a/b")):
            with self.assertRaises(AipError) as caught:
                bad()
            self.assertEqual(caught.exception.code, "WIRE.BAD_VALUE")
        self.assertEqual(len(server.calls), calls, "malformed input never reaches the server")
        server.script("/oauth/status", {"ok": True, "link": None, "contractFingerprint": FP})
        self.assertIsNone(client.oauth.status("acme"))
        # A link for another provider, extra fields (a token) or a javascript: URL are protocol errors.
        for path, reply, call in (
            ("/oauth/status", {"ok": True, "link": {**link, "provider": "other"}, "contractFingerprint": FP}, lambda: client.oauth.status("acme")),
            ("/oauth/complete", {"ok": True, "link": {**link, "accessToken": "at-1"}, "contractFingerprint": FP}, lambda: client.oauth.complete(state, "c")),
            ("/oauth/begin", {"ok": True, "authorizeUrl": "javascript:alert(1)", "expiresInSeconds": 5, "contractFingerprint": FP}, lambda: client.oauth.begin("acme")),
        ):
            server.script(path, reply)
            with self.assertRaises(AipError) as caught:
                call()
            self.assertEqual(caught.exception.code, "CLIENT.PROTOCOL_ERROR")
        server.script("/oauth/complete", {"ok": False, "code": "WIRE.OAUTH_STATE_INVALID", "retry": "never", "requestId": "req_oauth"})
        with self.assertRaises(AipError) as caught:
            client.oauth.complete(state, "c")
        self.assertEqual((caught.exception.code, caught.exception.request_id), ("WIRE.OAUTH_STATE_INVALID", "req_oauth"))
        self.assertEqual([c[0] for c in server.calls].count("/oauth/complete"), 3, "one call per attempt: a refused callback is never retried")

    def test_a_refused_upload_surfaces_file_rejected_with_its_request_id_and_is_not_retried(self):
        server = FakeServer()
        server.script("/capabilities", {"ok": True, "contractFingerprint": FP, "operations": {}})
        server.script("/files/put", {"ok": False, "code": "WIRE.FILE_REJECTED", "retry": "never", "requestId": "req_file_policy"})
        client = connect("http://aip", "t1", FP, transport=server)
        with self.assertRaises(AipError) as caught:
            client.files.put("reports", "shell.php.png", b"\x01\x02", "image/png")
        self.assertEqual(caught.exception.code, "WIRE.FILE_REJECTED")
        self.assertEqual(caught.exception.request_id, "req_file_policy")
        self.assertEqual([call[0] for call in server.calls].count("/files/put"), 1)

    def test_zero_byte_managed_files_preserve_metadata_and_empty_bytes(self):
        server = FakeServer()
        metadata = {"id": "file-empty", "bucket": "reports", "name": "empty.txt", "mediaType": "text/plain", "size": 0}
        server.script("/capabilities", {"ok": True, "contractFingerprint": FP, "operations": {}})
        server.script("/files/put", {"ok": True, "file": metadata, "contractFingerprint": FP})
        server.script("/files/get", {"ok": True, "file": metadata, "base64": "", "contractFingerprint": FP})
        client = connect("http://aip", "t1", FP, transport=server)
        self.assertEqual(client.files.put("reports", "empty.txt", b"", "text/plain"), metadata)
        self.assertEqual(client.files.get("file-empty"), b"")
        self.assertEqual([(call[0], call[2]) for call in server.calls if call[0] in ("/files/put", "/files/get")], [
            ("/files/put", {"bucket": "reports", "name": "empty.txt", "mediaType": "text/plain", "base64": ""}),
            ("/files/get", {"id": "file-empty"}),
        ])

    def test_job_signal_sends_a_scalar_payload_under_a_key_and_validates_the_receipt(self):
        job = "9d05f3a0-29ef-4efc-9000-4c5e3f3eb10d"
        server = FakeServer()
        server.script("/jobs/signal",
                      {"ok": True, "accepted": True, "replayed": False, "contractFingerprint": FP},
                      {"ok": True, "accepted": True, "replayed": True, "contractFingerprint": FP},
                      {"ok": True, "accepted": True, "contractFingerprint": FP},
                      {"ok": False, "code": "WIRE.NOT_FOUND", "contractFingerprint": FP})
        client = connect("http://aip", "t1", FP, transport=server)
        self.assertEqual(client.jobs.signal(job, "approve", {"approved": True, "note": "ok", "none": None}, key="s1"),
                         {"accepted": True, "replayed": False})
        self.assertEqual(client.jobs.signal(job, "approve", {"approved": True, "note": "ok", "none": None}, key="s1"),
                         {"accepted": True, "replayed": True})
        sent = [c for c in server.calls if c[0] == "/jobs/signal"]
        self.assertEqual(sent[0][2], {"id": job, "signal": "approve", "key": "s1", "payload": {"approved": True, "note": "ok", "none": None}})
        self.assertEqual(sent[0][1]["x-aip-contract"], FP)
        with self.assertRaises(AipError) as malformed:
            client.jobs.signal(job, "approve", {"approved": True}, key="s2")
        self.assertEqual(malformed.exception.code, "CLIENT.PROTOCOL_ERROR")
        with self.assertRaises(AipError) as refused:
            client.jobs.signal(job, "approve", {"approved": True}, key="s3")
        self.assertEqual(refused.exception.code, "WIRE.NOT_FOUND")
        before = len(server.calls)
        for args in ((job, "bad name", {}, "k"), ("", "approve", {}, "k"), (job, "approve", {"a": {"b": 1}}, "k"),
                     (job, "approve", [], "k"), (job, "approve", {}, "")):
            with self.subTest(args=args):
                with self.assertRaises(AipError) as bad:
                    client.jobs.signal(args[0], args[1], args[2], key=args[3])
                self.assertEqual(bad.exception.code, "WIRE.BAD_VALUE")
        self.assertEqual(len(server.calls), before, "a malformed signal never reaches the transport")

    def test_lost_enqueue_acknowledgement_requires_explicit_same_key_retry(self):
        server = FakeServer()
        server.script("/capabilities", {"ok": True, "contractFingerprint": FP, "operations": {}})
        receipt = {"id": "9d05f3a0-29ef-4efc-9000-4c5e3f3eb10d",
                   "operation": "report", "state": "RUNNING", "attempt": 1}
        server.script("/jobs/enqueue", OSError("lost acknowledgement"),
                      {"ok": True, "run": receipt, "contractFingerprint": FP})
        client = connect("http://aip", "t1", FP, transport=server)
        with self.assertRaises(OSError):
            client.jobs.enqueue("report", {"text": "x"}, key="stable-key", delay_ms=50)
        self.assertEqual(sum(c[0] == "/jobs/enqueue" for c in server.calls), 1)
        self.assertEqual(client.jobs.enqueue("report", {"text": "x"}, key="stable-key", delay_ms=50), receipt)
        submissions = [c[2] for c in server.calls if c[0] == "/jobs/enqueue"]
        self.assertEqual(submissions, [{"operation": "report", "input": {"text": "x"},
                                        "key": "stable-key", "delayMs": 50}] * 2)

    def test_durable_structured_input_and_result_share_operation_validator(self):
        server = FakeServer()
        fields = {
            "detail": {"type": "Record", "fields": {"labels": {"type": "List<Text,2>"}}},
            "exact": {"type": "Int64"},
            "approx": {"type": "Float", "nullable": True},
        }
        server.script("/capabilities", {"ok": True, "contractFingerprint": FP, "operations": {
            "report": {"input": fields, "output": fields, "lifetime": "durable"},
            "sync": {"input": fields, "output": fields, "lifetime": "sync"},
        }})
        client = connect("http://aip", "t1", FP, transport=server)
        valid = {"detail": {"labels": ["가" * 1365 + "x"]}, "exact": "-9223372036854775808", "approx": None}
        invalid = [
            {**valid, "detail": {"labels": ["가" * 1366]}},
            {**valid, "detail": {"labels": ["a", "b", "c"]}},
            {**valid, "exact": "9223372036854775808"},
            {**valid, "approx": float("inf")},
        ]
        for value in invalid:
            with self.assertRaises(AipError) as failure:
                client.jobs.enqueue("report", value, key="bad")
            self.assertEqual(failure.exception.code, "WIRE.BAD_VALUE")
        with self.assertRaises(AipError) as failure:
            client.jobs.enqueue("sync", valid, key="sync")
        self.assertEqual(failure.exception.code, "CLIENT.NOT_DURABLE")
        self.assertEqual([call[0] for call in server.calls], ["/session", "/capabilities"])
        receipt = {"id": "j1", "operation": "report", "state": "QUEUED", "attempt": 0}
        invalid_receipts = [
            {k: v for k, v in receipt.items() if k != missing}
            for missing in ("operation", "state", "attempt")
        ] + [{**receipt, "operation": "sync"}, {**receipt, "attempt": True},
             {**receipt, "attempt": 1 << 53}, {**receipt, "status": "SUCCEEDED"}]
        server.script("/jobs/enqueue", {"ok": True, "contractFingerprint": FP, "run": receipt}, *[
            {"ok": True, "contractFingerprint": FP, "run": bad} for bad in invalid_receipts
        ])
        self.assertEqual(client.jobs.enqueue("report", valid, key="good"), receipt)
        for i, bad in enumerate(invalid_receipts):
            with self.subTest(receipt=bad):
                with self.assertRaises(AipError) as failure:
                    client.jobs.enqueue("report", valid, key=f"bad-receipt-{i}")
                self.assertEqual(failure.exception.code, "CLIENT.PROTOCOL_ERROR")
        envelope = {"ok": True, "contractFingerprint": FP, "id": "j1", "operation": "report", "output": valid}
        invalid_results = [{**envelope, "output": v} for v in invalid] + [
            {**envelope, "id": "other"}, {**envelope, "operation": "sync"},
            {**envelope, "operation": "unknown"},
            {k: v for k, v in envelope.items() if k != "id"},
            {k: v for k, v in envelope.items() if k != "operation"},
            {k: v for k, v in envelope.items() if k not in ("id", "operation")},
            {**{k: v for k, v in envelope.items() if k != "operation"}, "output": {"unexpected": True}},
        ]
        server.script("/jobs/result", envelope, *invalid_results)
        self.assertEqual(client.jobs.result("j1"), valid)
        for bad in invalid_results:
            with self.subTest(result=bad):
                with self.assertRaises(AipError) as failure:
                    client.jobs.result("j1")
                self.assertEqual(failure.exception.code, "CLIENT.PROTOCOL_ERROR")

    def test_generated_job_result_snapshot_preserves_dispatch_descriptor(self):
        from aip_sdk import _generated_job_result
        for wire in ("decimal-string-v13", "safe-number-v13"):
            for phase in ("/session", "/capabilities", "/jobs/result"):
                with self.subTest(wire=wire, phase=phase):
                    owner = 7 if wire == "safe-number-v13" else "7"
                    output = {"detail": {"count": 2}, "owner": owner}
                    fields = {"detail": {"type": "Record", "fields": {"count": {"type": "Int"}}},
                              "owner": {"type": "Id"}}
                    other_fields = {"detail": {"type": "Record", "fields": {"count": {"type": "Text"}}},
                                    "owner": {"type": "Id"}}
                    server = FakeServer()
                    server.script("/capabilities", {"ok": True, "contractFingerprint": FP, "idWire": wire})
                    server.script("/jobs/result",
                                  {"ok": True, "contractFingerprint": FP, "id": "j1",
                                   "operation": "report", "output": output},
                                  {"ok": True, "contractFingerprint": FP, "id": "j2",
                                   "operation": "other", "output": {"detail": {"count": "two"}, "owner": owner}},
                                  {"ok": True, "contractFingerprint": FP, "id": "j1",
                                   "operation": "report", "output": output})
                    refreshed = False
                    def transport(url, headers, body, timeout):
                        nonlocal refreshed
                        if not refreshed and url.endswith(phase):
                            refreshed = True
                            fields["detail"]["fields"]["count"] = {"type": "Text"}
                        return server(url, headers, body, timeout)
                    client = connect("http://aip", "t1", FP, transport=transport)
                    self.assertEqual(_generated_job_result(client, "j1", "report", fields, wire), output)
                    self.assertEqual(_generated_job_result(client, "j2", "other", other_fields, wire),
                                     {"detail": {"count": "two"}, "owner": owner})
                    # A later call admits the newly refreshed descriptor; it
                    # must not silently reuse the earlier call's snapshot.
                    with self.assertRaises(AipError) as failure:
                        _generated_job_result(client, "j1", "report", fields, wire)
                    self.assertEqual(failure.exception.code, "CLIENT.PROTOCOL_ERROR")
                    self.assertEqual([c[0] for c in server.calls],
                                     ["/session", "/capabilities", "/jobs/result", "/jobs/result", "/jobs/result"])

    def test_generated_job_result_snapshots_are_independent(self):
        from concurrent.futures import ThreadPoolExecutor
        from aip_sdk import _generated_job_result
        for wire in ("decimal-string-v13", "safe-number-v13"):
            with self.subTest(wire=wire):
                fields = {"count": {"type": "Int"}}
                admitted = threading.Event()
                resume = threading.Event()
                server = FakeServer()
                server.script("/capabilities", {"ok": True, "contractFingerprint": FP, "idWire": wire})
                server.script("/jobs/result", {"ok": True, "contractFingerprint": FP, "id": "j1",
                                               "operation": "report", "output": {"count": 2}})
                second = FakeServer()
                second.script("/capabilities", {"ok": True, "contractFingerprint": FP, "idWire": wire})
                second.script("/jobs/result", {"ok": True, "contractFingerprint": FP, "id": "j2",
                                               "operation": "report", "output": {"count": "two"}})
                def transport(url, headers, body, timeout):
                    if url.endswith("/jobs/result"):
                        admitted.set()
                        self.assertTrue(resume.wait(5))
                    return server(url, headers, body, timeout)
                first_client = connect("http://aip", "t1", FP, transport=transport)
                second_client = connect("http://aip", "t1", FP, transport=second)
                with ThreadPoolExecutor(max_workers=1) as executor:
                    active = executor.submit(_generated_job_result, first_client, "j1", "report", fields, wire)
                    try:
                        self.assertTrue(admitted.wait(5))
                        fields["count"] = {"type": "Text"}
                        self.assertEqual(_generated_job_result(second_client, "j2", "report", fields, wire), {"count": "two"})
                    finally:
                        resume.set()
                    self.assertEqual(active.result(timeout=5), {"count": 2})
                self.assertEqual([c[0] for c in server.calls], ["/session", "/capabilities", "/jobs/result"])
                self.assertEqual([c[0] for c in second.calls], ["/session", "/capabilities", "/jobs/result"])
                before = len(server.calls)
                for invalid in (None, [], {"count": object()}):
                    with self.assertRaises(AipError) as failure:
                        _generated_job_result(first_client, "j1", "report", invalid, wire)
                    self.assertEqual(failure.exception.code, "CLIENT.PROTOCOL_ERROR")
                with self.assertRaises(AipError) as failure:
                    _generated_job_result(first_client, "", "report", None, wire)
                self.assertEqual(failure.exception.code, "WIRE.BAD_VALUE")
                self.assertEqual(len(server.calls), before)

    def test_descriptorless_job_catalog_retains_legacy_result_compatibility(self):
        server = FakeServer()
        server.script("/capabilities", {"ok": True, "contractFingerprint": FP, "operations": {}})
        server.script("/jobs/result",
                      {"ok": True, "contractFingerprint": FP, "output": {"legacy": 1}},
                      {"ok": True, "contractFingerprint": FP, "id": "wrong", "output": {"legacy": 1}})
        client = connect("http://aip", "t1", FP, transport=server)
        self.assertEqual(client.jobs.result("j1"), {"legacy": 1})
        with self.assertRaises(AipError) as failure:
            client.jobs.result("j1")
        self.assertEqual(failure.exception.code, "CLIENT.PROTOCOL_ERROR")

    def test_job_status_cancel_and_wait_validate_response_identity_and_state(self):
        server = FakeServer()
        client = connect("http://aip", "t1", FP, transport=server)
        for bad in (None, {"id": "other", "state": "RUNNING"}, {"id": "j1", "state": "invalid"},
                    {"id": "j1", "state": "RUNNING", "operation": " "},
                    {"id": "j1", "state": "RUNNING", "operation": "x\0y"},
                    {"id": "j1", "state": []}, {"id": "j1", "state": "RUNNING", "status": "SUCCEEDED"},
                    {"id": "j1", "state": "RUNNING", "attempt": True}):
            for route, method in (("/jobs/status", client.jobs.status), ("/jobs/cancel", client.jobs.cancel)):
                server.script(route, {"ok": True, "contractFingerprint": FP, "run": bad})
                with self.assertRaises(AipError) as failure:
                    method("j1")
                self.assertEqual(failure.exception.code, "CLIENT.PROTOCOL_ERROR")
        server.script("/jobs/status", {"ok": True, "contractFingerprint": FP, "run": {"id": "j1", "status": "SUCCEEDED"}})
        self.assertEqual(client.jobs.wait("j1")["status"], "SUCCEEDED")
        before = len(server.calls)
        for timeout, interval in ((-1, 1), (1, 0), (float("inf"), 1), (1, float("nan")), (True, 1),
                                  (10 ** 400, 1), (1, 10 ** 400)):
            with self.assertRaises(AipError) as failure:
                client.jobs.wait("j1", timeout=timeout, interval=interval)
            self.assertEqual(failure.exception.code, "WIRE.BAD_VALUE")
        self.assertEqual(len(server.calls), before)

    def test_job_invalid_input_and_identity_never_dispatch(self):
        server = FakeServer()
        client = connect("http://aip", "t1", FP, transport=server)
        for bad in (None, [], {}, 1, "", " ", "x\0y", "\ud800"):
            for call in (lambda: client.jobs.enqueue(bad, {}, key="valid"),
                         lambda: client.jobs.status(bad),
                         lambda: client.jobs.cancel(bad),
                         lambda: client.jobs.result(bad),
                         lambda: client.jobs.wait(bad, timeout=0)):
                with self.assertRaises(AipError) as failure:
                    call()
                self.assertEqual(failure.exception.code, "WIRE.BAD_VALUE")
        cycle = {}
        cycle["self"] = cycle
        for bad in (None, [], {"x": float("inf")}, {"x": "\ud800"}, cycle, {1: "bad"}):
            with self.assertRaises(AipError) as failure:
                client.jobs.enqueue("report", bad, key="valid")
            self.assertEqual(failure.exception.code, "WIRE.BAD_VALUE")
        self.assertEqual(server.calls, [])

    def test_managed_observations_reject_stale_same_principal_session_responses(self):
        for path, invoke, payload in (
            ("/verify/status", lambda c: c.privacy.verify_status(), {"state": "ACTIVE", "verified": []}),
            ("/privacy/consents", lambda c: c.privacy.consents(), {"consents": []}),
            ("/privacy/export/get", lambda c: c.privacy.get_export("export-id"), {"export": {}, "expiresAt": "2030-01-01"}),
            ("/privacy/erase/status", lambda c: c.privacy.erase_status(), {"request": {"state": "DONE"}}),
            ("/messages/dead", lambda c: c.messages.dead("mail"), {"items": [], "next_cursor": None}),
        ):
            with self.subTest(path=path):
                server = FakeServer()
                client = connect("http://aip", "t1", FP, transport=server)
                server.script(path, {"ok": True, "contractFingerprint": FP, **payload})
                def transport(url, headers, body, timeout):
                    if url.endswith(path):
                        self.assertEqual(headers["authorization"], "Bearer t1")
                        client.replace_session("t2")
                    return server(url, headers, body, timeout)
                client._transport = transport
                with self.assertRaises(AipError) as failure:
                    invoke(client)
                self.assertEqual(failure.exception.code, "CLIENT.SCOPE_CHANGED")
                self.assertEqual(sum(call[0] == path for call in server.calls), 1)

    def test_oauth_requires_explicit_nullable_receipt_fields_and_safe_integers(self):
        server = FakeServer()
        client = connect("http://aip", "t1", FP, transport=server)
        link = {"provider": "acme", "scopes": [], "expiresAt": 100, "needsReauthorization": False}
        for path, method, payload in (
            ("/oauth/status", client.oauth.status, {}),
            ("/oauth/status", client.oauth.status, {"link": {**link, "expiresAt": 2 ** 53}}),
            ("/oauth/unlink", client.oauth.unlink, {"unlinked": True}),
            ("/oauth/begin", client.oauth.begin, {"authorizeUrl": "https://idp.example/authorize", "expiresInSeconds": 2 ** 53}),
        ):
            with self.subTest(path=path, payload=payload):
                server.script(path, {"ok": True, "contractFingerprint": FP, **payload})
                with self.assertRaises(AipError) as failure:
                    method("acme")
                self.assertEqual(failure.exception.code, "CLIENT.PROTOCOL_ERROR")
        server.script("/oauth/status", {"ok": True, "contractFingerprint": FP, "link": None})
        self.assertIsNone(client.oauth.status("acme"))
        server.script("/oauth/unlink", {"ok": True, "contractFingerprint": FP, "unlinked": True, "revoked": None})
        self.assertEqual(client.oauth.unlink("acme"), {"unlinked": True, "revoked": None})

    def test_job_status_reads_the_undo_of_a_failed_workflow_strictly(self):
        """FLOW-02: `run["compensation"]` is additive (an old response is unchanged), carries codes and ids only, and anything outside
        the server's vocabulary is CLIENT.PROTOCOL_ERROR."""
        failed = {"id": "j1", "operation": "placeOrder", "state": "FAILED", "attempt": 1, "error": "WIRE.JOB_FAILED"}
        halted = {"state": "HALTED", "reason": "UNKNOWN", "code": "WIRE.EFFECT_UNKNOWN", "steps": [
            {"step": "ship", "state": "SUCCEEDED", "job": "u1"},
            {"step": "charge", "state": "UNKNOWN", "unknown": "step", "job": None},
            {"step": "reserve", "state": "PENDING", "job": None},
            {"step": "audit", "state": "SKIPPED", "reason": "when_false", "job": None}]}

        def status(run):
            server = FakeServer()
            client = connect("http://aip", "t1", FP, transport=server)
            server.script("/jobs/status", {"ok": True, "contractFingerprint": FP, "run": run})
            return client.jobs.status("j1")

        self.assertEqual(status({**failed, "compensation": halted})["compensation"], halted)
        self.assertNotIn("compensation", status(failed))
        self.assertEqual(status({"id": "j1", "state": "QUEUED"}), {"id": "j1", "state": "QUEUED"})
        for reason, code in (("UNKNOWN", "WIRE.EFFECT_UNKNOWN"), ("FAILED", "WIRE.COMPENSATION_FAILED"), ("HELD", "WIRE.UNAUTHENTICATED")):
            one = {"state": "HALTED", "reason": reason, "code": code,
                   "steps": [{"step": "charge", "state": "FAILED", "error": "WIRE.JOB_FAILED", "job": "u1"}]}
            self.assertEqual(status({**failed, "compensation": one})["compensation"]["code"], code)
        running = {"state": "RUNNING", "steps": [{"step": "ship", "state": "RUNNING", "job": "u1"}]}
        self.assertEqual(status({**failed, "compensation": running})["compensation"], running)
        done = {"state": "COMPLETED", "steps": [{"step": "ship", "state": "SUCCEEDED", "job": "u1"}, {"step": "charge", "state": "WAIVED", "job": None}]}
        self.assertEqual(status({**failed, "state": "CANCELLED", "error": None, "compensation": done})["compensation"], done)

        def step(**extra):
            return {"step": "charge", "state": "PENDING", "job": None, **extra}

        bad = [
            {**halted, "state": "PAUSED"}, {**halted, "extra": "stack at /srv/app.js:1"}, {**halted, "steps": "none"},
            {**halted, "steps": [step(state="DISPATCHED")]}, {**halted, "steps": [step(input={"orderId": 12})]},
            {**halted, "steps": [step(output={"chargeId": 7})]}, {**halted, "steps": [step(step="")]},
            {**halted, "steps": [step(), step()]}, {**halted, "steps": [step(error="WIRE.JOB_FAILED")]},
            {**halted, "steps": [step(unknown="step")]}, {**halted, "steps": [step(state="UNKNOWN")]},
            {**halted, "steps": [step(state="UNKNOWN", unknown="provider")]}, {**halted, "steps": [step(reason="when_false")]},
            {**halted, "steps": [None]}, {**halted, "reason": "PAUSED"}, {**halted, "code": "WIRE.COMPENSATION_FAILED"},
            {key: value for key, value in halted.items() if key != "code"}, {key: value for key, value in halted.items() if key != "reason"},
            {"state": "RUNNING", "reason": "UNKNOWN", "steps": []}, {"state": "RUNNING", "code": "WIRE.EFFECT_UNKNOWN", "steps": []},
            {"state": "COMPLETED", "steps": [step()]}, {"steps": []}, None, [], "HALTED",
            {**halted, "steps": [step(step=f"s{i}") for i in range(257)]},
        ]
        for compensation in bad:
            with self.assertRaises(AipError, msg=repr(compensation)) as raised:
                status({**failed, "compensation": compensation})
            self.assertEqual(raised.exception.code, "CLIENT.PROTOCOL_ERROR")
        for state in ("QUEUED", "RUNNING", "CANCEL_REQUESTED", "SUCCEEDED"):
            with self.assertRaises(AipError, msg=state) as raised:
                status({"id": "j1", "state": state, "compensation": running})
            self.assertEqual(raised.exception.code, "CLIENT.PROTOCOL_ERROR")

    def test_job_wait_does_not_poll_again_after_sleep_exhausts_budget(self):
        from unittest.mock import patch
        server = FakeServer()
        client = connect("http://aip", "t1", FP, transport=server)
        run = {"id": "j1", "state": "RUNNING"}
        server.script("/jobs/status", {"ok": True, "contractFingerprint": FP, "run": run})
        with patch("time.monotonic", side_effect=[100.0, 100.1, 101.0]), patch("time.sleep") as sleep:
            self.assertEqual(client.jobs.wait("j1", timeout=1, interval=2), run)
        self.assertAlmostEqual(sleep.call_args.args[0], 0.9)
        self.assertEqual(sum(call[0] == "/jobs/status" for call in server.calls), 1)

    def test_job_wait_stops_at_session_renewal_between_polls(self):
        from unittest.mock import patch
        server = FakeServer()
        client = connect("http://aip", "t1", FP, transport=server)
        server.script("/jobs/status", {"ok": True, "contractFingerprint": FP,
                                      "run": {"id": "j1", "state": "RUNNING"}})
        with patch("time.sleep", side_effect=lambda _: client.replace_session("t2")):
            with self.assertRaises(AipError) as caught:
                client.jobs.wait("j1")
        self.assertEqual(caught.exception.code, "CLIENT.SCOPE_CHANGED")
        self.assertEqual([headers["authorization"] for path, headers, _ in server.calls
                          if path == "/jobs/status"], ["Bearer t1"])

    def test_managed_reads_discard_response_after_session_renewal(self):
        for path, invoke, payload in (
            ("/jobs/status", lambda c: c.jobs.status("j1"), {"run": {"id": "j1", "state": "SUCCEEDED"}}),
            ("/jobs/result", lambda c: c.jobs.result("j1"), {"output": {"value": 1}}),
            ("/files/get", lambda c: c.files.get("f1"), {"file": {}, "base64": ""}),
        ):
            with self.subTest(path=path):
                server = FakeServer()
                client = connect("http://aip", "t1", FP, transport=server)
                server.script("/capabilities", {"ok": True, "contractFingerprint": FP})
                server.script(path, {"ok": True, "contractFingerprint": FP, **payload})

                def transport(url, headers, body, timeout):
                    if url.endswith(path):
                        self.assertEqual(headers["authorization"], "Bearer t1")
                        client.replace_session("t2")
                    return server(url, headers, body, timeout)

                client._transport = transport
                with self.assertRaises(AipError) as caught:
                    invoke(client)
                self.assertEqual(caught.exception.code, "CLIENT.SCOPE_CHANGED")
                self.assertEqual(sum(call[0] == path for call in server.calls), 1)

    def test_data_and_committed_status_reads_discard_old_session_reply(self):
        request = {"apply": "Event.mark", "input": {"value": 1}}
        for path, invoke, reply in (
            ("/read", lambda c: c.read({"read": "Event"}),
             {"ok": True, "contractFingerprint": FP, "rows": [{"id": 1}]}),
            ("/status", lambda c: c.status(request, "k"),
             {"ok": False, "code": "WIRE.NOT_FOUND"}),
        ):
            with self.subTest(path=path):
                server = FakeServer()
                client = connect("http://aip", "t1", FP, transport=server)
                server.script(path, reply)

                def transport(url, headers, body, timeout):
                    if url.endswith(path):
                        self.assertEqual(headers["authorization"], "Bearer t1")
                        client.replace_session("t2")
                    return server(url, headers, body, timeout)

                client._transport = transport
                with self.assertRaises(AipError) as caught:
                    invoke(client)
                self.assertEqual(caught.exception.code, "CLIENT.SCOPE_CHANGED")
                self.assertEqual(client.pending(), [])
                self.assertEqual(sum(call[0] == path for call in server.calls), 1)

    def test_scoped_write_status_preserves_rejection_envelope(self):
        server = FakeServer()
        client = connect("http://aip", "t1", FP, transport=server)
        reply = {"ok": False, "code": "WIRE.NOT_FOUND"}
        server.script("/status", reply)
        self.assertEqual(client.status({"apply": "Event.mark"}, "k"), reply)

    def test_discovery_does_not_publish_catalog_from_replaced_session(self):
        server = FakeServer()
        client = connect("http://aip", "t1", FP, transport=server)
        server.script("/capabilities",
                      {"ok": True, "contractFingerprint": FP, "operations": {"old": {"output": {}}}},
                      {"ok": True, "contractFingerprint": FP, "operations": {"new": {"output": {}}}})
        renewed = False

        def transport(url, headers, body, timeout):
            nonlocal renewed
            if url.endswith("/capabilities") and not renewed:
                renewed = True
                client.replace_session("t2")
            return server(url, headers, body, timeout)

        client._transport = transport
        with self.assertRaises(AipError) as caught:
            client.jobs.result("j1")
        self.assertEqual(caught.exception.code, "CLIENT.SCOPE_CHANGED")
        self.assertFalse(client._capabilities_loaded)
        self.assertEqual(client._operations, {})
        self.assertFalse(any(call[0] == "/jobs/result" for call in server.calls))
        client.discover()
        self.assertEqual(set(client._operations), {"new"})

    def test_operation_snapshots_nested_input_before_discovery_callbacks(self):
        for stage in ("/session", "/capabilities"):
            with self.subTest(stage=stage):
                server = FakeServer()
                server.script("/capabilities", {"ok": True, "contractFingerprint": FP})
                server.script("/operation", {"ok": True, "contractFingerprint": FP, "output": None})
                request = {"detail": {"values": ["original"]}}

                def transport(url, headers, body, timeout):
                    reply = server(url, headers, body, timeout)
                    if url.endswith(stage):
                        request["detail"]["values"][0] = "changed"
                    return reply

                client = connect("http://aip", "t1", FP, transport=transport)
                self.assertIsNone(client.operation("inspect", request))
                self.assertEqual(request["detail"]["values"], ["changed"])
                self.assertEqual(server.calls[-1][2],
                                 {"operation": "inspect", "input": {"detail": {"values": ["original"]}}})

    def test_operation_invalid_json_and_name_do_not_start_discovery(self):
        server = FakeServer()
        client = connect("http://aip", "t1", FP, transport=server)
        cycle = []
        cycle.append(cycle)
        for name, input in [
            (None, {}), ("", {}), ("bad\0name", {}), ("inspect", []),
            ("inspect", {"nested": cycle}), ("inspect", {"nested": float("inf")}),
            ("inspect", {"nested": {1: "not a JSON key"}}),
        ]:
            with self.assertRaises(AipError) as failure:
                client.operation(name, input)
            self.assertEqual(failure.exception.code, "WIRE.BAD_VALUE")
        self.assertEqual(server.calls, [])

    def test_pure_operation_is_scoped_across_discovery_and_response(self):
        for stage in ("/capabilities", "/operation"):
            with self.subTest(stage=stage):
                server = FakeServer()
                catalog = {"ok": True, "contractFingerprint": FP,
                           "operations": {"inspect": {"input": {}, "output": {"value": {"type": "Text", "nullable": False}}}}}
                server.script("/capabilities", catalog, catalog)
                server.script("/operation",
                              {"ok": True, "contractFingerprint": FP, "output": {"value": "old"}},
                              {"ok": True, "contractFingerprint": FP, "output": {"value": "new"}})
                renewed = False

                def transport(url, headers, body, timeout):
                    nonlocal renewed
                    reply = server(url, headers, body, timeout)
                    if url.endswith(stage) and not renewed:
                        renewed = True
                        client.replace_session("t2")
                    return reply

                client = connect("http://aip", "t1", FP, transport=transport)
                with self.assertRaises(AipError) as failure:
                    client.operation("inspect", {})
                self.assertEqual(failure.exception.code, "CLIENT.SCOPE_CHANGED")
                self.assertEqual([call[1]["authorization"] for call in server.calls if call[0] == "/operation"],
                                 [] if stage == "/capabilities" else ["Bearer t1"])
                if stage == "/capabilities":
                    # No operation was dispatched under the stale credential.
                    server.queue["/operation"].pop(0)
                self.assertEqual(client.operation("inspect", {}), {"value": "new"})
                self.assertEqual(server.calls[-1][1]["authorization"], "Bearer t2")

    def test_job_receipts_use_dispatch_catalog_during_reentrant_discovery(self):
        for path, response in [
            ("/jobs/status", {"run": {"id": "j1", "state": "SUCCEEDED"}}),
            ("/jobs/result", {"output": {"n": "invalid"}}),
        ]:
            with self.subTest(path=path):
                server = FakeServer()
                server.script("/capabilities",
                              {"ok": True, "contractFingerprint": FP, "operations": {
                                  "report": {"lifetime": "durable", "input": {}, "output": {"n": {"type": "Int"}}}}},
                              {"ok": True, "contractFingerprint": FP, "operations": {}})
                server.script(path, {"ok": True, "contractFingerprint": FP, **response})
                def transport(url, headers, body, timeout):
                    reply = server(url, headers, body, timeout)
                    if url.endswith(path):
                        client.discover()
                    return reply
                client = connect("http://aip", "t1", FP, transport=transport)
                client.discover()
                with self.assertRaises(AipError) as caught:
                    (client.jobs.status if path == "/jobs/status" else client.jobs.result)("j1")
                self.assertEqual(caught.exception.code, "CLIENT.PROTOCOL_ERROR")
                self.assertEqual([call[0] for call in server.calls].count(path), 1)

    def test_operation_receipt_uses_dispatch_id_wire_during_reentrant_discovery(self):
        server = FakeServer()
        operation = {"input": {}, "output": {"id": {"type": "Id"}}}
        server.script("/capabilities",
                      {"ok": True, "contractFingerprint": FP, "idWire": "decimal-string-v13", "operations": {"inspect": operation}},
                      {"ok": True, "contractFingerprint": FP, "idWire": "safe-number-v13", "operations": {"inspect": operation}})
        server.script("/operation", {"ok": True, "contractFingerprint": FP, "output": {"id": 42}})
        def transport(url, headers, body, timeout):
            reply = server(url, headers, body, timeout)
            if url.endswith("/operation"):
                client.discover()
            return reply
        client = connect("http://aip", "t1", FP, transport=transport)
        with self.assertRaises(AipError) as caught:
            client.operation("inspect", {})
        self.assertEqual(caught.exception.code, "CLIENT.PROTOCOL_ERROR")

    def test_job_wait_platform_sleep_overflow_is_a_stable_error(self):
        from unittest.mock import patch
        server = FakeServer()
        client = connect("http://aip", "t1", FP, transport=server)
        server.script("/jobs/status", {"ok": True, "contractFingerprint": FP,
                                      "run": {"id": "j1", "state": "RUNNING"}})
        with patch("time.sleep", side_effect=OverflowError), self.assertRaises(AipError) as caught:
            client.jobs.wait("j1", timeout=1e100, interval=1e100)
        self.assertEqual(caught.exception.code, "WIRE.BAD_VALUE")
        self.assertEqual(sum(call[0] == "/jobs/status" for call in server.calls), 1)

    def test_discovered_job_lookup_receipts_share_durable_contract(self):
        server = FakeServer()
        server.script("/capabilities", {"ok": True, "contractFingerprint": FP, "operations": {
            "report": {"input": {}, "output": {}, "lifetime": "durable"},
            "sync": {"input": {}, "output": {}, "lifetime": "sync"},
            "old": {"input": {}, "output": {}},
        }})
        client = connect("http://aip", "t1", FP, transport=server)
        client.discover()
        good = {"id": "j1", "operation": "report", "state": "RUNNING", "attempt": 0}
        bads = [
            {k: v for k, v in good.items() if k != missing}
            for missing in ("operation", "attempt", "state")
        ] + [{**good, "operation": value} for value in ("sync", "unknown", "", [], None)] + [
            {**good, "attempt": value} for value in (True, -1, 1 << 53)
        ] + [{**good, "id": "other"}, {**good, "status": "SUCCEEDED"}]
        old = {"id": "j1", "operation": "old", "status": "SUCCEEDED"}
        for route, method in (("/jobs/status", client.jobs.status), ("/jobs/cancel", client.jobs.cancel)):
            for receipt in (good, old):
                server.script(route, {"ok": True, "contractFingerprint": FP, "run": receipt})
                self.assertEqual(method("j1"), receipt)
            for bad in bads:
                with self.subTest(route=route, receipt=bad):
                    server.script(route, {"ok": True, "contractFingerprint": FP, "run": bad})
                    with self.assertRaises(AipError) as failure:
                        method("j1")
                    self.assertEqual(failure.exception.code, "CLIENT.PROTOCOL_ERROR")
        server.script("/jobs/status", {"ok": True, "contractFingerprint": FP, "run": {**good, "operation": "unknown"}})
        with self.assertRaises(AipError) as failure:
            client.jobs.wait("j1", timeout=0)
        self.assertEqual(failure.exception.code, "CLIENT.PROTOCOL_ERROR")
        self.assertEqual(sum(call[0] == "/capabilities" for call in server.calls), 1)

    def test_managed_read_rejects_reentrant_contract_switch_even_when_reply_matches_new_contract(self):
        server = FakeServer()
        server.script("/capabilities", {"ok": True, "contractFingerprint": FP},
                      {"ok": True, "contractFingerprint": OTHER})
        server.script("/events/read", {"ok": True, "contractFingerprint": OTHER, "events": [], "cursor": "0"})

        def transport(url, headers, body, timeout):
            response = server(url, headers, body, timeout)
            if url.endswith("/events/read"):
                client.discover()
            return response

        client = connect("http://aip", "t1", transport=transport)
        client.discover()
        with self.assertRaises(AipError) as failure:
            client.events.read("audit")
        self.assertEqual(failure.exception.code, "WIRE.CONTRACT_MISMATCH")
        self.assertEqual(client.contract_fingerprint, OTHER)
        sent = [call for call in server.calls if call[0] == "/events/read"]
        self.assertEqual(sent[0][1]["x-aip-contract"], FP)

    def test_cancel_receipt_uses_dispatch_catalog_after_renewal(self):
        for malformed in (False, True):
            with self.subTest(malformed=malformed):
                server = FakeServer()
                old_catalog = {"report": {"input": {}, "output": {}, "lifetime": "durable"}}
                new_catalog = {"other": {"input": {}, "output": {}, "lifetime": "durable"}}
                server.script("/capabilities",
                              {"ok": True, "contractFingerprint": FP, "operations": old_catalog},
                              {"ok": True, "contractFingerprint": OTHER, "operations": new_catalog})
                run = {"id": "j1", "state": "CANCEL_REQUESTED"}
                if not malformed:
                    run.update(operation="report", attempt=1)
                server.script("/jobs/cancel", {"ok": True, "contractFingerprint": FP, "run": run})

                def transport(url, headers, body, timeout):
                    reply = server(url, headers, body, timeout)
                    if url.endswith("/jobs/cancel"):
                        client.replace_session("t2")
                        client.discover()
                    return reply

                client = connect("http://aip", "t1", transport=transport)
                client.discover()
                if malformed:
                    with self.assertRaises(AipError) as failure:
                        client.jobs.cancel("j1")
                    self.assertEqual(failure.exception.code, "CLIENT.PROTOCOL_ERROR")
                else:
                    self.assertEqual(client.jobs.cancel("j1"), run)
                self.assertEqual(client.contract_fingerprint, OTHER)
                self.assertEqual(set(client._operations), {"other"})
                cancel_calls = [call for call in server.calls if call[0] == "/jobs/cancel"]
                self.assertEqual(len(cancel_calls), 1)
                self.assertEqual(cancel_calls[0][1]["authorization"], "Bearer t1")
                self.assertEqual(cancel_calls[0][1]["x-aip-contract"], FP)

    def test_cancel_cannot_downgrade_typed_receipt_on_renewal_without_discovery(self):
        server = FakeServer()
        server.script("/capabilities", {"ok": True, "contractFingerprint": FP, "operations": {
            "report": {"input": {}, "output": {}, "lifetime": "durable"},
        }})
        server.script("/jobs/cancel", {"ok": True, "contractFingerprint": FP,
                                       "run": {"id": "j1", "state": "CANCEL_REQUESTED"}})

        def transport(url, headers, body, timeout):
            reply = server(url, headers, body, timeout)
            if url.endswith("/jobs/cancel"):
                client.replace_session("t2")
            return reply

        client = connect("http://aip", "t1", FP, transport=transport)
        client.discover()
        with self.assertRaises(AipError) as failure:
            client.jobs.cancel("j1")
        self.assertEqual(failure.exception.code, "CLIENT.PROTOCOL_ERROR")
        self.assertEqual(client._operations, {})

    def test_job_lookup_recovers_catalog_after_failed_refresh_before_receipt(self):
        for route in ("/jobs/status", "/jobs/cancel"):
            for refresh in ({"ok": False, "code": "WIRE.DB_UNAVAILABLE"},
                            {"ok": True, "contractFingerprint": FP, "operations": []}):
                with self.subTest(route=route, refresh=refresh):
                    server = FakeServer()
                    catalog = {"ok": True, "contractFingerprint": FP, "operations": {
                        "report": {"input": {}, "output": {}, "lifetime": "durable"},
                    }}
                    server.script("/capabilities", catalog, refresh, catalog)
                    server.script(route, {"ok": True, "contractFingerprint": FP,
                                          "requestId": "job-receipt-1", "retry": "check-first",
                                          "run": {"id": "j1", "state": "SUCCEEDED"}})
                    client = connect("http://aip", "t1", FP, transport=server)
                    client.discover()
                    with self.assertRaises(AipError):
                        client.discover()
                    method = client.jobs.status if route == "/jobs/status" else client.jobs.cancel
                    with self.assertRaises(AipError) as failure:
                        method("j1")
                    self.assertEqual((failure.exception.code, failure.exception.request_id, failure.exception.retry),
                                     ("CLIENT.PROTOCOL_ERROR", "job-receipt-1", "check-first"))
                    self.assertEqual([c[0] for c in server.calls if c[0] != "/session"],
                                     ["/capabilities", "/capabilities", "/capabilities", route])

    def test_job_lookup_does_not_dispatch_when_catalog_refresh_still_fails(self):
        for route in ("/jobs/status", "/jobs/cancel"):
            with self.subTest(route=route):
                server = FakeServer()
                catalog = {"ok": True, "contractFingerprint": FP, "operations": {
                    "report": {"input": {}, "output": {}, "lifetime": "durable"},
                }}
                unavailable = {"ok": False, "code": "WIRE.DB_UNAVAILABLE"}
                server.script("/capabilities", catalog, unavailable, unavailable)
                server.script(route, {"ok": True, "contractFingerprint": FP,
                                      "run": {"id": "j1", "status": "SUCCEEDED"}})
                client = connect("http://aip", "t1", FP, transport=server)
                client.discover()
                with self.assertRaises(AipError):
                    client.discover()
                method = client.jobs.status if route == "/jobs/status" else client.jobs.cancel
                with self.assertRaises(AipError) as failure:
                    method("j1")
                self.assertEqual(failure.exception.code, "WIRE.DB_UNAVAILABLE")
                self.assertFalse(any(c[0] == route for c in server.calls))

    def test_job_lookup_refreshes_previous_typed_catalog_on_session_renewal(self):
        server = FakeServer()
        catalog = {"ok": True, "contractFingerprint": FP, "operations": {
            "report": {"input": {}, "output": {}, "lifetime": "durable"},
        }}
        server.script("/capabilities", catalog, catalog)
        server.script("/jobs/status", {"ok": True, "contractFingerprint": FP,
                                       "run": {"id": "j1", "state": "SUCCEEDED"}})
        client = connect("http://aip", "t1", FP, transport=server)
        client.discover()
        self.assertEqual(client.replace_session("t2"), [])
        with self.assertRaises(AipError) as failure:
            client.jobs.status("j1")
        self.assertEqual(failure.exception.code, "CLIENT.PROTOCOL_ERROR")
        self.assertEqual([c[1]["authorization"] for c in server.calls if c[0] == "/capabilities"],
                         ["Bearer t1", "Bearer t2"])
        self.assertEqual([c[1]["authorization"] for c in server.calls if c[0] == "/jobs/status"],
                         ["Bearer t2"])

    def test_job_lookup_reentrant_during_catalog_refresh_refuses_without_dispatch(self):
        server = FakeServer()
        catalog = {"ok": True, "contractFingerprint": FP, "operations": {
            "report": {"input": {}, "output": {}, "lifetime": "durable"},
        }}
        server.script("/capabilities", catalog, catalog)
        server.script("/jobs/status", {"ok": True, "contractFingerprint": FP,
                                       "run": {"id": "j1", "state": "SUCCEEDED"}})
        reentered = False

        def transport(url, headers, body, timeout):
            nonlocal reentered
            reply = server(url, headers, body, timeout)
            if url.endswith("/capabilities") and reentered:
                with self.assertRaises(AipError) as failure:
                    client.jobs.status("j1")
                self.assertEqual(failure.exception.code, "CLIENT.PROTOCOL_ERROR")
            return reply

        client = connect("http://aip", "t1", FP, transport=transport)
        client.discover()
        reentered = True
        client.discover()
        self.assertFalse(any(c[0] == "/jobs/status" for c in server.calls))

    def test_legacy_job_lookup_rejects_malformed_optional_operation(self):
        server = FakeServer()
        client = connect("http://aip", "t1", FP, transport=server)
        good = {"id": "j1", "status": "SUCCEEDED"}
        for route, method in (("/jobs/status", client.jobs.status), ("/jobs/cancel", client.jobs.cancel)):
            server.script(route, {"ok": True, "contractFingerprint": FP, "run": good})
            self.assertEqual(method("j1"), good)
            for value in (None, [], 1, ""):
                server.script(route, {"ok": True, "contractFingerprint": FP, "run": {**good, "operation": value}})
                with self.assertRaises(AipError) as failure:
                    method("j1")
                self.assertEqual(failure.exception.code, "CLIENT.PROTOCOL_ERROR")
        self.assertFalse(any(call[0] == "/capabilities" for call in server.calls))

    def test_event_pages_enforce_opaque_cursor_and_polling_bounds(self):
        server = FakeServer()
        client = connect("http://aip", "t1", FP, transport=server)
        for stream, after, limit in [
            ("notifications\n", "0", 1), ("", "0", 1), ("notifications", "😀" * 513, 1),
            ("notifications", "\ud800", 1), ("notifications", "0", True), ("notifications", "0", 101),
        ]:
            with self.assertRaises(AipError) as failure:
                client.events.read(stream, after, limit)
            self.assertEqual(failure.exception.code, "WIRE.BAD_VALUE")
        for interval in (0, 0.049, 30.001, float("nan"), float("inf"), True):
            with self.assertRaises(AipError) as failure:
                next(client.events.watch("notifications", interval=interval))
            self.assertEqual(failure.exception.code, "WIRE.BAD_VALUE")
        self.assertEqual(server.calls, [])
        envelope = {"ok": True, "contractFingerprint": FP, "cursor": "opaque:next"}
        valid = {"cursor": "😀" * 512, "payload": None}
        server.script("/events/read", {**envelope, "events": [valid]},
                      {**envelope, "events": [valid, valid]},
                      {**envelope, "events": [{"cursor": "1"}]},
                      {**envelope, "events": [{"cursor": "😀" * 513, "payload": {}}]},
                      {**envelope, "events": [], "cursor": 3})
        self.assertEqual(client.events.read("notifications", "opaque:start", 1),
                         {"events": [valid], "cursor": "opaque:next"})
        for _ in range(4):
            with self.assertRaises(AipError) as failure:
                client.events.read("notifications", limit=1)
            self.assertEqual(failure.exception.code, "CLIENT.PROTOCOL_ERROR")

    def test_opaque_event_page_replay_is_rejected_before_delivery(self):
        server = FakeServer()
        client = connect("http://aip", "t1", FP, transport=server)
        def event(cursor):
            return {"cursor": cursor, "payload": None}
        envelope = {"ok": True, "contractFingerprint": FP, "requestId": "trace-event-123"}
        for events, cursor in [
            ([event("start")], "next"),
            ([event("one"), event("one")], "next"),
            ([event("one")], "start"),
            ([event("one"), event("two")], "one"),
        ]:
            server.script("/events/read", {**envelope, "events": events, "cursor": cursor})
            with self.assertRaises(AipError) as caught:
                next(client.events.watch("notifications", after="start", interval=0.05))
            self.assertEqual((caught.exception.code, caught.exception.request_id),
                             ("CLIENT.PROTOCOL_ERROR", "trace-event-123"))
        self.assertEqual(sum(path == "/events/read" for path, _, _ in server.calls), 4)
        server.script("/events/read", {**envelope, "events": [event("one"), event("two")], "cursor": "opaque:next"},
                      {**envelope, "events": [], "cursor": "start"})
        self.assertEqual(client.events.read("notifications", "start")["cursor"], "opaque:next")
        self.assertEqual(client.events.read("notifications", "start"), {"events": [], "cursor": "start"})

    def test_managed_file_ids_use_scalar_text_and_utf16_bounds(self):
        server = FakeServer()
        client = connect("http://aip", "t1", FP, transport=server)
        for id in ("\ud800", "😀" * 257, "a\x00b"):
            for method in (client.files.get, client.files.delete):
                with self.assertRaises(AipError) as caught:
                    method(id)
                self.assertEqual(caught.exception.code, "WIRE.BAD_VALUE")
        self.assertEqual(server.calls, [])
        server.script("/files/delete", {"ok": True, "contractFingerprint": FP, "deleted": True})
        self.assertTrue(client.files.delete("😀" * 256))

    def test_event_watch_created_before_session_renewal_never_uses_new_session(self):
        server = FakeServer()
        client = connect("http://aip", "t1", FP, transport=server)
        old = client.events.watch("notifications")
        client.replace_session("t2")
        with self.assertRaises(StopIteration):
            next(old)
        self.assertFalse(any(path == "/events/read" for path, _, _ in server.calls))
        event = {"cursor": "1", "payload": None}
        server.script("/events/read", {"ok": True, "contractFingerprint": FP, "events": [event], "cursor": "1"})
        current = client.events.watch("notifications")
        self.assertEqual(next(current), event)
        current.close()

    def test_event_read_rejects_response_after_session_replacement(self):
        server = FakeServer()
        client = connect("http://aip", "t1", FP, transport=server)
        original = client._transport

        def renew_during_read(url, headers, body, timeout):
            if url.endswith("/events/read"):
                self.assertEqual(headers.get("authorization"), "Bearer t1")
                client.replace_session("t2")
            return original(url, headers, body, timeout)

        client._transport = renew_during_read
        server.script("/events/read", {"ok": True, "contractFingerprint": FP, "events": [{"cursor": "1", "payload": None}], "cursor": "1"})
        with self.assertRaises(AipError) as caught:
            client.events.read("notifications")
        self.assertEqual(caught.exception.code, "CLIENT.SCOPE_CHANGED")

    def test_event_watch_stops_buffered_delivery_on_session_renewal(self):
        server = FakeServer()
        client = connect("http://aip", "t1", FP, transport=server)
        first = {"cursor": "1", "payload": {"n": 1}}
        second = {"cursor": "2", "payload": {"n": 2}}
        server.script("/events/read", {"ok": True, "contractFingerprint": FP, "events": [first, second], "cursor": "2"},
                      {"ok": True, "contractFingerprint": FP, "events": [second], "cursor": "2"})
        watch = client.events.watch("notifications")
        self.assertEqual(next(watch), first)
        self.assertEqual(client.replace_session("t2"), [])
        with self.assertRaises(StopIteration):
            next(watch)
        reopened = client.events.watch("notifications", after="1")
        self.assertEqual(next(reopened), second)
        reopened.close()
        reads = [(headers["authorization"], body["after"]) for path, headers, body in server.calls if path == "/events/read"]
        self.assertEqual(reads, [("Bearer t1", "0"), ("Bearer t2", "1")])

    def test_event_watch_retries_transient_failures_without_resetting_cursor(self):
        from unittest.mock import patch

        server = FakeServer()
        client = connect("http://aip", "t1", FP, transport=server)
        event = {"cursor": "next", "payload": None}
        server.script("/events/read", TimeoutError(), {"ok": False, "code": "WIRE.DB_UNAVAILABLE"},
                      {"ok": True, "contractFingerprint": FP, "events": [event], "cursor": "next"},
                      {"ok": False, "code": "WIRE.CURSOR_EXPIRED"})
        watch = client.events.watch("notifications", after="start", interval=0.05)
        with patch("time.sleep") as sleep:
            self.assertEqual(next(watch), event)
            self.assertEqual([call.args[0] for call in sleep.call_args_list], [0.05, 0.1])
            with self.assertRaises(AipError) as caught:
                next(watch)
            self.assertEqual(caught.exception.code, "WIRE.CURSOR_EXPIRED")
        self.assertEqual([body["after"] for path, _, body in server.calls if path == "/events/read"],
                         ["start", "start", "start", "next"])

    def test_event_watch_limits_consecutive_retry_attempts(self):
        from unittest.mock import patch

        server = FakeServer()
        client = connect("http://aip", "t1", FP, transport=server)
        server.script("/events/read", *[{"ok": False, "code": "WIRE.DB_UNAVAILABLE"} for _ in range(6)])
        with patch("time.sleep") as sleep, self.assertRaises(AipError) as caught:
            next(client.events.watch("notifications", interval=30))
        self.assertEqual(caught.exception.code, "WIRE.DB_UNAVAILABLE")
        self.assertEqual(sleep.call_count, 5)
        self.assertTrue(all(call.args == (5,) for call in sleep.call_args_list))
        self.assertEqual(sum(path == "/events/read" for path, _, _ in server.calls), 6)

    def test_event_polling_honors_explicit_stop_guidance(self):
        from unittest.mock import patch

        for code, retry in (("WIRE.DB_UNAVAILABLE", "never"), ("WIRE.DB_UNAVAILABLE", "check-first"),
                            ("WIRE.DB_UNAVAILABLE", "reauthenticate"), ("WIRE.CURSOR_EXPIRED", "later")):
            server = FakeServer()
            client = connect("http://aip", "t1", FP, transport=server)
            server.script("/events/read", {"ok": False, "code": code, "retry": retry, "requestId": "trace-event-123"})
            with patch("time.sleep") as sleep, self.assertRaises(AipError) as caught:
                next(client.events.watch("notifications", interval=0.05))
            self.assertEqual((caught.exception.code, caught.exception.retry, caught.exception.request_id),
                             (code, retry, "trace-event-123"))
            self.assertEqual(sum(path == "/events/read" for path, _, _ in server.calls), 1)
            sleep.assert_not_called()

    def test_invalid_managed_success_receipts_preserve_request_id(self):
        server = FakeServer()
        server.script("/capabilities", {"ok": True, "contractFingerprint": FP, "operations": {
            "report": {"input": {}, "output": {"length": {"type": "Int", "nullable": False}}, "lifetime": "durable"},
        }})
        client = connect("http://aip", "t1", FP, transport=server)
        client.discover()
        cases = [
            ("/jobs/status", {"run": {"id": "j1", "operation": "report", "state": "UNKNOWN", "attempt": 0}}, lambda: client.jobs.status("j1")),
            ("/jobs/cancel", {"run": {"id": "wrong", "state": "RUNNING"}}, lambda: client.jobs.cancel("j1")),
            ("/jobs/enqueue", {"run": None}, lambda: client.jobs.enqueue("report", {}, key="stable")),
            ("/jobs/result", {"id": "j1", "operation": "report", "output": {"length": "bad"}}, lambda: client.jobs.result("j1")),
            ("/events/read", {"events": [], "cursor": 3}, lambda: client.events.read("notifications")),
            ("/files/get", {"file": {"id": "f1", "bucket": "reports", "name": "a.txt", "mediaType": "text/plain", "size": 1},
                            "base64": "YR=="}, lambda: client.files.get("f1")),
            ("/files/put", {"file": None}, lambda: client.files.put("reports", "a.txt", b"x", "text/plain")),
            ("/files/delete", {"deleted": False}, lambda: client.files.delete("f1")),
        ]
        for route, fields, invoke in cases:
            with self.subTest(route=route):
                server.script(route, {"ok": True, "contractFingerprint": FP, "requestId": "trace-managed-123", "retry": "check-first", **fields})
                with self.assertRaises(AipError) as caught:
                    invoke()
                self.assertEqual((caught.exception.code, caught.exception.request_id, caught.exception.retry),
                                 ("CLIENT.PROTOCOL_ERROR", "trace-managed-123", "check-first"))
                self.assertEqual(sum(path == route for path, _, _ in server.calls), 1)

    def test_job_malformed_receipts_preserve_safe_recovery_guidance(self):
        server = FakeServer()
        server.script("/capabilities", {"ok": True, "contractFingerprint": FP, "operations": {
            "report": {"input": {}, "output": {"length": {"type": "Int", "nullable": False}}, "lifetime": "durable"},
        }})
        client = connect("http://aip", "t1", FP, transport=server)
        client.discover()
        for route, fields, invoke in [
            ("/jobs/status", {"run": {"id": "wrong", "state": "RUNNING"}}, lambda: client.jobs.status("j1")),
            ("/jobs/cancel", {"run": None}, lambda: client.jobs.cancel("j1")),
            ("/jobs/enqueue", {"run": None}, lambda: client.jobs.enqueue("report", {}, key="stable")),
            ("/jobs/result", {"id": "j1", "operation": "report", "output": {"length": "private"}}, lambda: client.jobs.result("j1")),
        ]:
            server.script(route, {"ok": True, "contractFingerprint": FP, "requestId": "trace-job-123",
                                  "retry": "check-first", **fields})
            with self.assertRaises(AipError) as caught:
                invoke()
            self.assertEqual((caught.exception.code, caught.exception.request_id, caught.exception.retry),
                             ("CLIENT.PROTOCOL_ERROR", "trace-job-123", "check-first"))
            self.assertNotIn("private", str(caught.exception))
            self.assertEqual(sum(path == route for path, _, _ in server.calls), 1)

    def test_job_terminal_receipts_reject_contradictory_success_and_malformed_diagnostics(self):
        server = FakeServer()
        client = connect("http://aip", "t1", FP, transport=server)
        run = {"id": "j1", "operation": "report", "state": "SUCCEEDED", "attempt": 1}
        for bad in ({**run, "error": "WIRE.COMMIT_UNKNOWN"},
                    *({**run, "state": "FAILED", "error": value} for value in ("", " \t", "bad\0code", "\ud800")),
                    {**run, "operation": ""}):
            server.script("/jobs/status", {"ok": True, "contractFingerprint": FP, "run": bad,
                                          "requestId": "trace-job-123", "retry": "check-first"})
            with self.assertRaises(AipError) as caught:
                client.jobs.status("j1")
            self.assertEqual((caught.exception.code, caught.exception.request_id, caught.exception.retry),
                             ("CLIENT.PROTOCOL_ERROR", "trace-job-123", "check-first"))
        for valid in ({**run, "error": None}, {**run, "state": "CANCELLED", "error": "WIRE.RETRY_LATER"}):
            server.script("/jobs/status", {"ok": True, "contractFingerprint": FP, "run": valid})
            self.assertEqual(client.jobs.status("j1"), valid)

    def test_job_status_exposes_a_business_rejection_and_refuses_one_it_cannot_trust(self):
        server = FakeServer()
        client = connect("http://aip", "t1", FP, transport=server)
        failed = {"id": "j1", "operation": "report", "state": "FAILED", "attempt": 1, "error": "WIRE.EXTENSION_REJECTED"}
        reason = {"appCode": "NOT_ALLOWED", "message": "business rule refused"}
        server.script("/jobs/status", {"ok": True, "contractFingerprint": FP, "run": {**failed, "rejection": reason}})
        self.assertEqual(client.jobs.status("j1")["rejection"], reason)
        # The longest allowed reason counts characters, not bytes.
        longest = {"appCode": "A" * 48, "message": "\ud55c" * 200}
        server.script("/jobs/status", {"ok": True, "contractFingerprint": FP, "run": {**failed, "rejection": longest}})
        self.assertEqual(client.jobs.status("j1")["rejection"], longest)
        # A failure that was not a rejection carries no reason; a run that has none keeps its shape.
        server.script("/jobs/status", {"ok": True, "contractFingerprint": FP, "run": {**failed, "error": "WIRE.EXTENSION_ERROR"}})
        self.assertNotIn("rejection", client.jobs.status("j1"))
        for bad in ({"appCode": "lower", "message": "x"}, {"appCode": "A" * 49, "message": "x"},
                    {"appCode": "NOT_ALLOWED", "message": ""}, {"appCode": "NOT_ALLOWED", "message": "x" * 201},
                    {"appCode": "NOT_ALLOWED", "message": "bad\x07bell"}, {"appCode": "NOT_ALLOWED", "message": "hidden\u200bmark"},
                    {"appCode": "NOT_ALLOWED", "message": "ok", "extra": "stack at /srv/app.py:1"}, {"appCode": "NOT_ALLOWED"},
                    "NOT_ALLOWED: business rule refused", None):
            server.script("/jobs/status", {"ok": True, "contractFingerprint": FP, "run": {**failed, "rejection": bad}})
            with self.assertRaises(AipError) as caught:
                client.jobs.status("j1")
            self.assertEqual(caught.exception.code, "CLIENT.PROTOCOL_ERROR", bad)
        for contradiction in ({**failed, "state": "SUCCEEDED", "error": None, "rejection": reason},
                              {**failed, "error": "WIRE.EXTENSION_ERROR", "rejection": reason}):
            server.script("/jobs/status", {"ok": True, "contractFingerprint": FP, "run": contradiction})
            with self.assertRaises(AipError) as caught:
                client.jobs.status("j1")
            self.assertEqual(caught.exception.code, "CLIENT.PROTOCOL_ERROR", contradiction)

    def test_managed_files_reject_bad_metadata_and_noncanonical_base64(self):
        server = FakeServer()
        client = connect("http://aip", "t1", FP, transport=server)
        for bucket, name, media_type in (("..", "a.txt", "text/plain"), ("reports", "a/b", "text/plain"),
                                         ("reports", "a.txt", "text/plain\n"), ("reports", "a.txt", "text/plain/extra")):
            with self.assertRaises(AipError) as error:
                client.files.put(bucket, name, b"hi", media_type)
            self.assertEqual(error.exception.code, "WIRE.BAD_VALUE")
        self.assertFalse(any(call[0] == "/files/put" for call in server.calls))
        metadata = {"id": "f1", "bucket": "reports", "name": "a.txt", "mediaType": "text/plain", "size": 2}
        for file, encoded in ((metadata, "aGl="), (metadata, "aGk=\n"), (metadata, "YQ=="),
                              ({**metadata, "mediaType": "text/plain/extra"}, "aGk="),
                              ({**metadata, "size": True}, "aGk=")):
            server.script("/files/get", {"ok": True, "file": file, "base64": encoded, "contractFingerprint": FP})
            with self.assertRaises(AipError) as error:
                client.files.get("f1")
            self.assertEqual(error.exception.code, "CLIENT.PROTOCOL_ERROR")

    def test_bundle_sends_one_atomic_request_and_a_lost_response_replays_the_stored_result(self):
        server = FakeServer()
        stored = {"ok": True, "applied": [{"changed": ["10"], "unchanged": []}], "created": [{"resource": "Task", "id": "5"}],
                  "tags": ["Project", "Task"], "replayed": True}
        server.script("/apply", ConnectionResetError(), stored)
        client = connect("http://aip", "t1", FP, transport=server)
        operations = [{"create": "Task", "values": {"project": "10", "title": "t"}}, {"apply": "Project.archive", "target": {"ids": ["10"]}}]
        result = client.bundle(operations, key="b1")
        self.assertTrue(result["recovered"] and result["replayed"])
        self.assertEqual(result["created"], [{"resource": "Task", "id": "5"}])
        bodies = [c[2] for c in server.calls if c[0] == "/apply"]
        self.assertEqual([b["request"] for b in bodies], [{"atomic": operations}] * 2)
        self.assertEqual({b["key"] for b in bodies}, {"b1"})
        self.assertEqual(client.pending(), [])
        with self.assertRaises(AipError) as caught:
            client.bundle([])
        self.assertEqual(caught.exception.code, "WIRE.BAD_REQUEST")

    def test_write_result_rejects_invalid_and_overlapping_ids_before_settlement(self):
        good = {"ok": True, "tags": ["Event"], "changed": [1], "unchanged": []}
        request = {"apply": "Event.mark", "target": {"ids": ["1"]}}
        for invalid in (
            {**good, "changed": [True]}, {**good, "changed": [{}]},
            {**good, "changed": [1, "1"]}, {**good, "unchanged": ["1"]},
            {**good, "changed": ["9223372036854775808"]}, {**good, "changed": [1.5]},
        ):
            server = FakeServer()
            server.script("/apply", invalid, good)
            client = connect("http://aip", "t1", FP, transport=server)
            with self.assertRaises(WriteUnsettled):
                client.apply(request, key="bad-result", retries=0)
            self.assertEqual(client.pending(), ["bad-result"])
            self.assertTrue(client.apply(request, key="bad-result", retries=0)["ok"])
            self.assertEqual(client.pending(), [])
        for invalid_id in ({}, True, "not-id", "9223372036854775808"):
            server = FakeServer()
            server.script("/apply", {"ok": True, "tags": ["Event"], "applied": [],
                                    "created": [{"resource": "Event", "id": invalid_id}]})
            client = connect("http://aip", "t1", FP, transport=server)
            with self.assertRaises(WriteUnsettled):
                client.create("Event", {}, key="bad-create", retries=0)
            self.assertEqual(client.pending(), ["bad-create"])

    def test_a_malformed_bundle_result_is_not_trusted_and_the_key_stays_pending(self):
        server = FakeServer()
        # a success that does not say what it created is unconfirmed; every attempt is the same request
        server.script("/apply", {"ok": True, "changed": ["10"], "unchanged": [], "tags": []}, {"ok": True, "applied": "none", "created": []},
                      {"ok": True, "applied": [], "created": [{"id": "5"}]})
        client = connect("http://aip", "t1", FP, transport=server)
        with self.assertRaises(WriteUnsettled) as caught:
            client.bundle([{"apply": "Project.archive", "target": {"ids": ["10"]}}], key="b2")
        self.assertEqual(caught.exception.key, "b2")
        self.assertEqual(client.pending(), ["b2"])

    def test_bundle_compose_result_must_match_requested_operations(self):
        operations = [
            {"create": "Task", "values": {"title": "t"}},
            {"compose": "Project", "targets": {"ids": ["10", "11"]},
             "steps": [{"transition": "archive"}, {"create": "Log", "values": {}}]},
        ]
        applied = [{"changed": ["10", "11"], "unchanged": []}]
        created_rows = [{"resource": "Task", "id": "5"}, {"resource": "Log", "id": "6"}, {"resource": "Log", "id": "7"}]
        spans = [{"kind": "create", "applied": [0, 0], "created": [0, 1]},
                 {"kind": "compose", "applied": [0, 1], "created": [1, 3]}]
        good = {"ok": True, "tags": ["Task", "Project", "Log"], "applied": applied, "created": created_rows, "ops": spans}
        for bad in [
            {**good, "applied": []},
            {**good, "created": created_rows[:-1]},
            {**good, "created": [{**created_rows[0], "resource": "Log"}, *created_rows[1:]]},
            {**good, "ops": [spans[0], {**spans[1], "created": [1, 10**100]}]},
            {**good, "ops": [spans[0], {**spans[1], "applied": [False, True]}]},
            {k: v for k, v in good.items() if k != "ops"},
            {"code": "WIRE.INVALID_STATE"},
        ]:
            with self.subTest(bad=bad):
                server = FakeServer()
                server.script("/apply", bad, good)
                client = connect("http://aip", "t1", FP, transport=server)
                with self.assertRaises(WriteUnsettled):
                    client.bundle(operations, key="shape", retries=0)
                self.assertEqual(client.pending(), ["shape"])
                self.assertEqual(client.bundle(operations, key="shape", retries=0)["created"], created_rows)
                self.assertEqual(client.pending(), [])

    def test_created_target_receipt_matches_visible_created_id(self):
        operations = [{"create": "Task", "values": {}}, {"apply": "Task.archive", "target": {"created": 0}}]
        good = {"ok": True, "tags": ["Task"], "created": [{"resource": "Task", "id": "5"}],
                "applied": [{"changed": ["5"], "unchanged": []}]}
        server = FakeServer()
        server.script("/apply", {**good, "applied": [{"changed": ["6"], "unchanged": []}]}, good,
                      {**good, "created": [{"resource": "Task", "id": None}]})
        client = connect("http://aip", "t1", FP, transport=server)
        with self.assertRaises(WriteUnsettled):
            client.bundle(operations, key="created", retries=0)
        self.assertEqual(client.pending(), ["created"])
        self.assertTrue(client.bundle(operations, key="created", retries=0)["ok"])
        self.assertEqual(client.pending(), [])
        self.assertTrue(client.bundle(operations, key="hidden", retries=0)["ok"])
        for reference in (True, -1, 1, "0"):
            server.script("/apply", good)
            with self.assertRaises(WriteUnsettled):
                client.bundle([operations[0], {"apply": "Task.archive", "target": {"created": reference}}],
                              key=f"bad-ref-{reference}", retries=0)

    def test_standalone_apply_rejects_bundle_only_receipt_fields(self):
        request = {"apply": "Event.mark", "target": {"ids": ["1"]}}
        good = {"ok": True, "tags": ["Event"], "changed": ["1"], "unchanged": []}
        for extra in ({"applied": []}, {"created": []}, {"ops": []}, {"ops": None}):
            with self.subTest(extra=extra):
                server = FakeServer()
                server.script("/apply", {**good, **extra}, good)
                client = connect("http://aip", "t1", FP, transport=server)
                with self.assertRaises(WriteUnsettled):
                    client.apply(request, key="shape", retries=0)
                self.assertEqual(client.pending(), ["shape"])
                self.assertTrue(client.apply(request, key="shape", retries=0)["ok"])
                self.assertEqual(client.pending(), [])

    def test_operation_json_matches_the_worker_and_ts_domain(self):
        from aip_sdk import validate_operation_output
        fields = {"x": {"type": "Json", "nullable": False}}
        for value in [None, True, 7, "text", [], {}, {"a": [1, 2.5, None]}]:
            self.assertEqual(validate_operation_output({"x": value}, fields, "safe-number-v13"), {"x": value})
        cycle = []
        cycle.append(cycle)
        for value in [float("nan"), {"a": [float("inf")]}, {1: "nonstring"}, (1, 2), cycle]:
            with self.assertRaises(AipError) as caught:
                validate_operation_output({"x": value}, fields, "safe-number-v13")
            self.assertEqual(caught.exception.code, "CLIENT.PROTOCOL_ERROR")

    def test_wire_unicode_scalar_domain_and_json_preflight(self):
        from aip_sdk import validate_operation_output

        for kind, good, bad in [
            ("Text", "가😀", "\ud800"),
            ("Url", "https://example.test/😀", "https://example.test/\udfff"),
            ("Email", "😀@example.test", "\ud800@example.test"),
            ("Json", {"😀": ["가", None]}, {"\ud800": "x"}),
            ("Json", ["😀"], {"nested": ["\udfff"]}),
            ("List<Text,2>", ["😀"], ["\ud800"]),
        ]:
            fields = {"value": {"type": kind, "nullable": False}}
            self.assertEqual(validate_operation_output({"value": good}, fields, "safe-number-v13"), {"value": good})
            with self.assertRaises(AipError) as failure:
                validate_operation_output({"value": bad}, fields, "safe-number-v13")
            self.assertEqual(failure.exception.code, "CLIENT.PROTOCOL_ERROR")

            server = FakeServer()
            server.script("/capabilities", {"ok": True, "contractFingerprint": FP, "operations": {
                "inspect": {"input": fields, "output": fields, "lifetime": "sync"},
                "report": {"input": fields, "output": fields, "lifetime": "durable"},
            }})
            client = connect("http://aip", "t1", FP, transport=server)
            for call in (lambda: client.operation("inspect", {"value": bad}),
                         lambda: client.jobs.enqueue("report", {"value": bad}, key="bad")):
                with self.assertRaises(AipError) as failure:
                    call()
                self.assertEqual(failure.exception.code, "WIRE.BAD_VALUE")
            self.assertFalse(any(c[0] in ("/operation", "/jobs/enqueue") for c in server.calls))
            server.script("/operation", {"ok": True, "contractFingerprint": FP, "output": {"value": good}})
            self.assertEqual(client.operation("inspect", {"value": good}), {"value": good})

    def test_worker_time_domain_does_not_widen_to_postgres_read_output(self):
        from aip_sdk import validate_operation_output
        fields = {"x": {"type": "Time", "nullable": False}}
        for value in ["2000-02-29T23:59:60Z", "0001-01-01T00:00:00+14:00",
                      "9999-12-31T23:59:59-14:00", "2026-12-06t12:30:00.123456789z"]:
            self.assertEqual(validate_operation_output({"x": value}, fields, "safe-number-v13"), {"x": value})
        for value in ["1900-02-29T00:00:00Z", "0000-01-01T00:00:00Z", "10000-01-01T00:00:00+00:00",
                      "0001-12-31T10:00:00+00:00 BC", "2026-12-06T24:00:00Z", "2026-12-06T00:00:00+24:00",
                      "2026-12-06T00:00:00Z\n"]:
            with self.assertRaises(AipError) as caught:
                validate_operation_output({"x": value}, fields, "safe-number-v13")
            self.assertEqual(caught.exception.code, "CLIENT.PROTOCOL_ERROR")

    def test_malformed_session_metadata_raises_protocol_error(self):
        for reply in [[], {"ok": True, "principal": []}, {"ok": True, "principal": {}},
                      {"ok": True, "principal": {"actorId": "42\n"}}]:
            client = connect("http://aip", "t1", transport=lambda *_: json.dumps(reply).encode())
            with self.assertRaises(AipError) as caught:
                client.session()
            self.assertEqual(caught.exception.code, "CLIENT.PROTOCOL_ERROR")

    def test_invalid_operation_descriptors_raise_protocol_error_not_python_exceptions(self):
        from aip_sdk import validate_operation_output, _protocol_major

        for fields in [None, [], {"x": None}, {"x": []},
                       {"x": {"type": "Enum", "values": None}},
                       {"x": {"type": "Enum", "values": "ABC"}},
                       {"x": {"type": "Decimal<05,2>"}},
                       {"x": {"type": "Decimal<" + "9" * 5000 + ",2>"}}]:
            with self.subTest(fields=str(fields)[:100]):
                with self.assertRaises(AipError) as failure:
                    validate_operation_output({"x": "1"}, fields, "decimal-string-v13")
                self.assertEqual(failure.exception.code, "CLIENT.PROTOCOL_ERROR")
        self.assertEqual(validate_operation_output({"x": "1.00"}, {"x": {"type": "Decimal<5,2>"}}, "decimal-string-v13"), {"x": "1.00"})
        self.assertEqual(_protocol_major("aip-protocol/1.0"), 1)
        # Python versions with an integer conversion limit reject this input.
        # Either way, malformed version metadata must not escape as ValueError.
        _protocol_major("aip-protocol/" + "9" * 5000 + ".0")

    def test_pending_json_identity_distinguishes_boolean_and_number(self):
        server = FakeServer()
        server.script("/apply", ConnectionResetError(), {"ok": True, "changed": ["11"], "unchanged": [], "tags": ["Event"]})
        client = connect("http://aip", "t1", FP, transport=server)
        first = {"apply": "Event.mark", "target": {"ids": ["11"]}, "input": {"value": True}}
        second = {**first, "input": {"value": 1}}
        with self.assertRaises(WriteUnsettled):
            client.apply(first, key="same", retries=0)
        self.assertEqual(client.apply(second, key="same", retries=0)["code"], "WIRE.IDEMPOTENCY_MISMATCH")
        self.assertEqual(len([call for call in server.calls if call[0] == "/apply"]), 1)
        self.assertTrue(client.apply(first, key="same", retries=0)["recovered"])

    def test_invalid_retry_and_nonfinite_request_never_create_pending_keys(self):
        server = FakeServer()
        client = connect("http://aip", "t1", FP, transport=server)
        for retries in (-1, 1.5, True, float("inf")):
            with self.assertRaises(AipError) as caught:
                client.apply({"apply": "Event.mark"}, retries=retries)
            self.assertEqual(caught.exception.code, "WIRE.BAD_VALUE")
        with self.assertRaises(AipError) as caught:
            client.apply({"apply": "Event.mark", "input": {"value": float("nan")}})
        self.assertEqual(caught.exception.code, "WIRE.BAD_VALUE")
        self.assertEqual(client.pending(), [])
        self.assertEqual(server.calls, [])

    def test_invalid_write_and_job_keys_never_reach_transport(self):
        server = FakeServer()
        client = connect("http://aip", "t1", FP, transport=server)
        request = {"apply": "Event.mark", "target": {"ids": ["11"]}}
        for key in ("", "😀" * 26, "a\u200b", 1):
            with self.assertRaises(AipError) as failure:
                client.apply(request, key=key)
            self.assertEqual(failure.exception.code, "WIRE.BAD_REQUEST")
            with self.assertRaises(AipError) as failure:
                client.jobs.enqueue("report", {}, key=key)
            self.assertEqual(failure.exception.code, "WIRE.BAD_VALUE")
        for delay in (-1, 86_400_001, True):
            with self.assertRaises(AipError) as failure:
                client.jobs.enqueue("report", {}, key="valid", delay_ms=delay)
            self.assertEqual(failure.exception.code, "WIRE.BAD_VALUE")
        with self.assertRaises(AipError) as failure:
            client.apply({**request, "input": {"text": "\ud800"}})
        self.assertEqual(failure.exception.code, "WIRE.BAD_VALUE")
        self.assertEqual(client.pending(), [])
        self.assertEqual(server.calls, [])

    def test_write_status_checks_receipt_without_discarding_pending_key(self):
        server = FakeServer()
        client = connect("http://aip", "t1", FP, transport=server)
        request = {"apply": "Event.mark", "target": {"ids": ["11"]}}
        server.script("/apply", TimeoutError())
        with self.assertRaises(WriteUnsettled):
            client.apply(request, key="pending", retries=0)
        server.script("/status", {"ok": True, "changed": ["12"], "unchanged": [], "tags": ["Event"]},
                      {"ok": False, "code": "WIRE.NOT_FOUND"},
                      {"ok": True, "changed": ["11"], "unchanged": [], "tags": ["Event"], "replayed": True})
        with self.assertRaises(AipError) as failure:
            client.status(request, "pending")
        self.assertEqual(failure.exception.code, "CLIENT.PROTOCOL_ERROR")
        self.assertEqual(client.status(request, "pending")["code"], "WIRE.NOT_FOUND")
        self.assertTrue(client.status(request, "pending")["replayed"])
        self.assertEqual(client.pending(), ["pending"])

    def test_write_receipt_matches_target_partition_and_deployment(self):
        request = {"apply": "Event.mark", "target": {"ids": ["010", "11"]}}
        good = {"ok": True, "changed": [10], "unchanged": [11], "tags": ["Event"], "contractFingerprint": FP}
        for bad in ({**good, "changed": [12]}, {**good, "changed": []}, {**good, "contractFingerprint": OTHER}):
            server = FakeServer()
            server.script("/apply", bad, good)
            client = connect("http://aip", "t1", FP, transport=server)
            with self.assertRaises(WriteUnsettled):
                client.apply(request, key="partition", retries=0)
            self.assertEqual(client.pending(), ["partition"])
            self.assertTrue(client.apply(request, key="partition", retries=0)["recovered"])
            self.assertEqual(client.pending(), [])
        from aip_sdk import _well_formed_bundle_result
        request = {"atomic": [{"compose": "Event", "targets": {"ids": ["10", "11"]},
                               "steps": [{"transition": "mark"}, {"transition": "mark", "on": "self"}]}]}
        good = {"applied": [{"changed": [10], "unchanged": ["11"]}, {"changed": [42], "unchanged": []}],
                "created": [], "ops": [{"kind": "compose", "applied": [0, 2], "created": [0, 0]}]}
        self.assertTrue(_well_formed_bundle_result(good, request))
        self.assertFalse(_well_formed_bundle_result({**good, "applied": [good["applied"][0], {"changed": [42, 43], "unchanged": []}]}, request))
        self.assertFalse(_well_formed_bundle_result({**good, "applied": [{"changed": [10], "unchanged": [12]}, good["applied"][1]]}, request))

    def test_direct_and_extension_success_shapes_are_required_before_settlement(self):
        cases = [
            ({"apply": "Event.mark", "target": {"ids": ["11"]}},
             {"ok": True, "changed": ["11"], "unchanged": [], "tags": ["Event"]}),
            ({"extension": "Order.place", "input": {"id": "7"}},
             {"ok": True, "output": {"total": "30.00"}, "tags": ["Order"]}),
        ]
        for request, good in cases:
            for bad in [{"ok": True, "tags": []}, {**good, "tags": [1]}, {**good, "replayed": "yes"},
                        {**good, "code": []}, {**good, "code": {}}, {**good, "code": None}]:
                with self.subTest(request=request, bad=bad):
                    server = FakeServer()
                    server.script("/apply", bad, good)
                    client = connect("http://aip", "t1", FP, transport=server)
                    with self.assertRaises(WriteUnsettled):
                        client.apply(request, key="shape", retries=0)
                    self.assertEqual(client.pending(), ["shape"])
                    self.assertTrue(client.apply(request, key="shape", retries=0)["recovered"])
                    self.assertEqual(client.pending(), [])

    def test_bundle_business_rejection_is_final_and_compose_builds_its_request(self):
        server = FakeServer()
        server.script("/apply", {"ok": False, "code": "WIRE.INVALID_STATE"}, {"ok": True, "applied": [{"changed": ["11"], "unchanged": []}],
                      "created": [{"resource": "Log", "id": "7"}], "tags": ["Project", "Log"]})
        client = connect("http://aip", "t1", FP, transport=server)
        self.assertEqual(client.bundle([{"apply": "Project.archive", "target": {"ids": ["10"]}}], key="b3")["code"], "WIRE.INVALID_STATE")
        steps = [{"transition": "archive"}, {"create": "Log", "values": {"owner": {"item": "owner"}, "name": {"item": "name"}}}]
        done = client.compose("Project", ["11"], steps, key="c1")
        self.assertEqual(done["created"], [{"resource": "Log", "id": "7"}])
        request = [c[2] for c in server.calls if c[0] == "/apply"][-1]["request"]
        self.assertEqual(request, {"compose": "Project", "targets": {"ids": ["11"]}, "steps": steps})
        self.assertEqual(client.pending(), [])

    def test_rejects_malformed_fingerprint_and_server_errors(self):
        with self.assertRaises(AipError):
            connect("http://aip", "t1", "not-a-fingerprint")
        server = FakeServer()
        server.script("/read", {"ok": False, "code": "WIRE.ACCESS_DENIED"})
        with self.assertRaises(AipError) as caught:
            connect("http://aip", "t1", FP, transport=server).read({"read": "Event"})
        self.assertEqual(caught.exception.code, "WIRE.ACCESS_DENIED")


class RequestIdTest(unittest.TestCase):
    """The server names every request in the `x-request-id` response header; a failure carries it (the body is unchanged)."""

    ID = "req_0123456789abcdef01234567"

    def serve(self, reply, header=ID):
        def transport(url, headers, body, timeout):
            path = url.split("http://aip", 1)[1]
            if path == "/session":
                return json.dumps({"ok": True, "principal": {"actorId": "42"}, "remainingMs": 1000}).encode()
            raw = json.dumps(reply).encode()
            return raw if header is None else (raw, {"X-Request-Id": header})

        return connect("http://aip", "t1", FP, transport=transport)

    def test_a_rejection_carries_the_request_id(self):
        with self.assertRaises(AipError) as caught:
            self.serve({"ok": False, "code": "WIRE.FILTER_NOT_ALLOWED"}).read({"read": "Event", "select": ["id"]})
        self.assertEqual((caught.exception.code, caught.exception.request_id), ("WIRE.FILTER_NOT_ALLOWED", self.ID))

    def test_a_contract_mismatch_and_a_managed_failure_carry_it_too(self):
        with self.assertRaises(AipError) as caught:
            self.serve({"ok": True, "rows": [], "deps": [], "contractFingerprint": OTHER}).read({"read": "Event", "select": ["id"]})
        self.assertEqual((caught.exception.code, caught.exception.request_id), ("WIRE.CONTRACT_MISMATCH", self.ID))
        with self.assertRaises(AipError) as caught:
            self.serve({"ok": False, "code": "WIRE.NOT_FOUND"}).jobs.status("x")
        self.assertEqual(caught.exception.request_id, self.ID)

    def test_a_failed_write_outcome_and_an_unsettled_write_carry_it(self):
        outcome = self.serve({"ok": False, "code": "WIRE.BAD_VALUE"}).apply({"apply": "A.b"}, key="k1")
        self.assertEqual((outcome["ok"], outcome["code"], outcome["requestId"]), (False, "WIRE.BAD_VALUE", self.ID))
        with self.assertRaises(WriteUnsettled) as caught:
            self.serve({"ok": False, "code": "WIRE.COMMIT_UNKNOWN"}).apply({"apply": "A.b"}, key="k2", retries=0)
        self.assertEqual(caught.exception.request_id, self.ID)

    def test_a_success_and_a_missing_or_unsafe_header_add_nothing(self):
        ok = self.serve({"ok": True, "tags": [], "changed": [], "unchanged": []}).apply({"apply": "A.b"}, key="k3")
        self.assertNotIn("requestId", ok)
        for header in (None, "short", "has space in it", "x" * 65, "semi;colon-1234"):
            with self.assertRaises(AipError) as caught:
                self.serve({"ok": False, "code": "WIRE.NOT_FOUND"}, header=header).read({"read": "Event", "select": ["id"]})
            self.assertIsNone(caught.exception.request_id, header)

    def test_invalid_request_id_body_is_discarded_or_replaced_by_safe_header(self):
        for bad in (self.ID + "\n", self.ID + "\r", {}, 123, "short", None):
            for header in (None, self.ID):
                response = {"ok": False, "code": "WIRE.BAD_VALUE", "requestId": bad}
                with self.assertRaises(AipError) as caught:
                    self.serve(response, header=header).read({"read": "Event"})
                self.assertEqual(caught.exception.request_id, header)
                result = self.serve(response, header=header).apply({"apply": "A.b"}, key="bad-id")
                self.assertEqual(result.get("requestId"), header)
                if header is None:
                    self.assertNotIn("requestId", result)

    def test_invalid_json_encoding_and_depth_preserve_request_id(self):
        for raw in (b'{"x":"\xff"}', '{"ok":true}'.encode("utf-16"), b"[" * 2000 + b"]" * 2000):
            def transport(url, *_):
                if url.endswith("/session"):
                    return json.dumps({"ok": True, "principal": {"actorId": "42"}, "remainingMs": 1000}).encode()
                return raw, {"x-request-id": self.ID}
            client = connect("http://aip", "t1", FP, transport=transport)
            with self.assertRaises(AipError) as caught:
                client.read({"read": "Event"})
            self.assertEqual((caught.exception.code, caught.exception.request_id), ("CLIENT.PROTOCOL_ERROR", self.ID))
            with self.assertRaises(WriteUnsettled) as caught:
                client.apply({"apply": "A.b"}, key="bad-json", retries=0)
            self.assertEqual(caught.exception.request_id, self.ID)
            self.assertEqual(client.pending(), ["bad-json"])

    def test_malformed_transport_tuple_is_protocol_error_and_keeps_write_pending(self):
        for raw in ((), (b'{}',), (b'{}', {}, None), (b'{}', 42), (b'{}', ["invalid"])):
            with self.subTest(raw=raw):
                calls = []
                recovered = False

                def transport(url, headers, body, timeout):
                    if url.endswith("/session"):
                        return json.dumps({"ok": True, "principal": {"actorId": "42"}, "remainingMs": 1000}).encode()
                    calls.append((url.rsplit("/", 1)[-1], json.loads(body)))
                    if recovered:
                        return json.dumps({"ok": True, "tags": [], "changed": [], "unchanged": []}).encode()
                    return raw

                client = connect("http://aip", "t1", FP, transport=transport)
                with self.assertRaises(AipError) as caught:
                    client.read({"read": "Event"})
                self.assertEqual(caught.exception.code, "CLIENT.PROTOCOL_ERROR")
                with self.assertRaises(WriteUnsettled):
                    client.apply({"apply": "A.b"}, key="stable", retries=0)
                self.assertEqual(client.pending(), ["stable"])
                recovered = True
                self.assertTrue(client.apply({"apply": "A.b"}, key="stable", retries=0)["ok"])
                self.assertEqual(client.pending(), [])
                writes = [body for route, body in calls if route == "apply"]
                self.assertEqual(len(writes), 2)
                self.assertEqual(writes[0], writes[1])

    def test_the_body_requestId_and_retry_win_over_the_header_and_reach_the_error(self):
        body_id = "req_aaaaaaaaaaaaaaaaaaaaaaaa"
        # CD-2: the failure body names its request and says whether to send it again; the body value is preferred
        with self.assertRaises(AipError) as caught:
            self.serve({"ok": False, "code": "WIRE.DB_UNAVAILABLE", "requestId": body_id, "retry": "later"}, header=None).read({"read": "Event", "select": ["id"]})
        self.assertEqual((caught.exception.code, caught.exception.request_id, caught.exception.retry), ("WIRE.DB_UNAVAILABLE", body_id, "later"))
        with self.assertRaises(AipError) as caught:
            self.serve({"ok": False, "code": "WIRE.NOT_FOUND", "requestId": body_id, "retry": "never"}).read({"read": "Event", "select": ["id"]})
        self.assertEqual((caught.exception.request_id, caught.exception.retry), (body_id, "never"))
        # a failed write outcome keeps both fields in its body; an unknown or malformed retry value is not trusted
        outcome = self.serve({"ok": False, "code": "WIRE.BAD_VALUE", "requestId": body_id, "retry": "never"}).apply({"apply": "A.b"}, key="k9")
        self.assertEqual((outcome["requestId"], outcome["retry"]), (body_id, "never"))
        for bad in ("sometimes", ["later"], None):
            with self.assertRaises(AipError) as caught:
                self.serve({"ok": False, "code": "WIRE.NOT_FOUND", "retry": bad}).read({"read": "Event", "select": ["id"]})
            self.assertIsNone(caught.exception.retry, bad)

    def test_the_default_transport_reads_the_header_of_a_real_reply(self):
        outer = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_POST(self):
                self.rfile.read(int(self.headers.get("content-length", 0)))
                body = json.dumps({"ok": True, "principal": {"actorId": "42"}, "remainingMs": 1000} if self.path == "/session" else {"ok": False, "code": "WIRE.ACCESS_DENIED"}).encode()
                self.send_response(200)
                self.send_header("content-length", str(len(body)))
                self.send_header("connection", "close")
                self.send_header("x-request-id", outer.ID)
                self.end_headers()
                self.wfile.write(body)
                self.close_connection = True

            def log_message(self, *args):
                pass

        server = http.server.HTTPServer(("127.0.0.1", 0), Handler)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            client = connect(f"http://127.0.0.1:{server.server_port}", "t1", FP)
            with self.assertRaises(AipError) as caught:
                client.read({"read": "Event", "select": ["id"]})
            self.assertEqual((caught.exception.code, caught.exception.request_id), ("WIRE.ACCESS_DENIED", self.ID))
        finally:
            server.shutdown()
            server.server_close()
            thread.join()


if __name__ == "__main__":
    unittest.main()


class TransportBoundaryTest(unittest.TestCase):
    def _loopback_frames(self, frames, timeout=2):
        # Use the public SDK's default urllib transport, not an injected
        # transport or a real application/DB. Every response is synthetic.
        seen = []

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers["content-length"])))
                if self.path == "/session":
                    kind, status, value = "length", 200, {
                        "ok": True, "principal": {"actorId": "42"}, "remainingMs": 1000,
                    }
                else:
                    seen.append((self.path, body, self.headers.get("authorization"),
                                 self.headers.get("x-aip-contract")))
                    if not frames:
                        kind, status, value = "length", 500, {"ok": False, "code": "WIRE.INTERNAL", "retry": "never"}
                    else:
                        kind, status, value = frames.pop(0)
                        if kind == "file-receipt":
                            # Follow the native route's decoded byte bound and
                            # actual stored-byte receipt in this isolated fixture.
                            import base64
                            data = base64.b64decode(body["base64"], validate=True)
                            kind = "length"
                            if len(data) > 768 * 1024 - 1024 or base64.b64encode(data).decode("ascii") != body["base64"]:
                                status, value = 413, {"ok": False, "code": "WIRE.PAYLOAD_TOO_LARGE", "retry": "never"}
                            else:
                                status, value = 200, {"ok": True, "contractFingerprint": FP,
                                    "file": {"id": "file-1", "bucket": body["bucket"], "name": body["name"],
                                             "mediaType": body["mediaType"], "size": len(data)}}
                self.close_connection = True
                if kind == "disconnect":
                    return  # actual TCP EOF before any response headers
                if kind == "invalid-status":
                    self.wfile.write(b"NOT AN HTTP RESPONSE\r\n\r\n")
                    self.wfile.flush()
                    return
                if kind == "long-status":
                    self.wfile.write(b"HTTP/1.1 200 " + b"x" * 65537 + b"\r\n\r\n")
                    self.wfile.flush()
                    return
                data = json.dumps(value).encode("utf-8")
                self.send_response(status)
                self.send_header("content-type", "application/json")
                self.send_header("connection", "close")
                self.send_header("x-request-id", "req_0123456789abcdef01234567")
                if kind == "redirect-json":
                    self.send_header("location", f"http://127.0.0.1:{self.server.server_port}/forbidden")
                    self.send_header("content-length", str(len(data)))
                elif kind == "truncated":
                    self.send_header("content-length", str(len(data) + 20))
                elif kind in ("length", "duplicate-length", "body-timeout", "body-reset"):
                    self.send_header("content-length", str(len(data)))
                    if kind == "duplicate-length":
                        self.send_header("content-length", str(len(data)))
                elif kind == "conflicting-length":
                    self.send_header("content-length", str(len(data)))
                    self.send_header("content-length", str(len(data) + 20))
                elif kind == "combined-conflicting-length":
                    self.send_header("content-length", f"{len(data)}, {len(data) + 20}")
                elif kind == "invalid-length":
                    self.send_header("content-length", "not-a-length")
                elif kind in ("chunked", "chunk-truncated-data", "chunk-truncated-end", "chunk-invalid-size"):
                    self.send_header("transfer-encoding", "chunked")
                self.end_headers()
                if kind == "chunked":
                    self.wfile.write(f"{len(data):x}\r\n".encode("ascii") + data + b"\r\n0\r\n\r\n")
                elif kind == "chunk-truncated-data":
                    self.wfile.write(f"{len(data) + 20:x}\r\n".encode("ascii") + data)
                elif kind == "chunk-truncated-end":
                    self.wfile.write(f"{len(data):x}\r\n".encode("ascii") + data + b"\r\n")
                elif kind == "chunk-invalid-size":
                    self.wfile.write(f"{len(data):x}\r\n".encode("ascii") + data + b"\r\ninvalid\r\n")
                elif kind in ("body-timeout", "body-reset"):
                    # Send valid headers and a partial body over actual TCP.
                    # Hold the socket until the client's read timeout closes
                    # it, or have the kernel reset the connection.
                    self.wfile.write(data[:max(1, len(data) // 2)])
                    self.wfile.flush()
                    if kind == "body-timeout":
                        self.connection.settimeout(2)
                        try:
                            self.connection.recv(1)
                        except OSError:
                            pass
                    else:
                        import socket
                        import struct
                        self.connection.setsockopt(socket.SOL_SOCKET, socket.SO_LINGER, struct.pack("ii", 1, 0))
                else:
                    self.wfile.write(data)

            def do_GET(self):
                seen.append((self.path, None, self.headers.get("authorization"),
                             self.headers.get("x-aip-contract")))
                self.send_error(500, "Unexpected redirect follow")
                self.close_connection = True

            def log_message(self, *args):
                pass

        server = http.server.HTTPServer(("127.0.0.1", 0), Handler)
        thread = threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.01}, daemon=True)
        thread.start()
        self.addCleanup(thread.join, 2)
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        return connect(f"http://127.0.0.1:{server.server_port}", "t1", FP, timeout=timeout), seen

    def test_real_post_header_body_interruptions_keep_request_identity(self):
        good = {"ok": True, "contractFingerprint": FP, "rows": [{"id": "1"}], "deps": ["Event"]}
        frames = [("body-timeout", 200, good), ("body-reset", 200, good), ("length", 200, good)]
        client, seen = self._loopback_frames(frames, timeout=0.5)
        query = {"read": "Event", "select": ["id"]}
        for kind in ("body-timeout", "body-reset"):
            with self.subTest(kind=kind):
                with self.assertRaises(AipError) as failure:
                    client.read(query)
                self.assertEqual((failure.exception.code, failure.exception.request_id, failure.exception.retry),
                                 ("CLIENT.NETWORK_ERROR", "req_0123456789abcdef01234567", None))
        self.assertEqual(client.read(query), [{"id": "1"}])
        self.assertEqual(seen, [seen[0]] * 3)
        self.assertEqual(frames, [])

    def test_real_preheader_framing_failure_preserves_read_diagnostics_both_wires(self):
        for identity in ("1", 1):
            with self.subTest(identity=identity):
                query = {"read": "Event", "select": ["id"]}
                good = {"ok": True, "contractFingerprint": FP, "rows": [{"id": identity}], "deps": ["Event"]}
                refusal = {"ok": False, "code": "WIRE.DB_UNAVAILABLE", "retry": "later"}
                frames = [("invalid-status", 200, good), ("long-status", 200, good),
                          ("disconnect", 200, good), ("length", 503, refusal), ("length", 200, good)]
                client, seen = self._loopback_frames(frames)
                for kind in ("invalid-status", "long-status"):
                    with self.subTest(kind=kind):
                        with self.assertRaises(AipError) as failure:
                            client.read(query)
                        self.assertEqual((failure.exception.code, failure.exception.request_id, failure.exception.retry),
                                         ("CLIENT.NETWORK_ERROR", None, None))
                        self.assertEqual(str(failure.exception), "Response HTTP framing incomplete")
                # The existing preheader disconnect/OSError contract remains.
                with self.assertRaises(OSError):
                    client.read(query)
                with self.assertRaises(AipError) as failure:
                    client.read(query)
                self.assertEqual((failure.exception.code, failure.exception.request_id, failure.exception.retry),
                                 ("WIRE.DB_UNAVAILABLE", "req_0123456789abcdef01234567", "later"))
                self.assertEqual(client.read(query), good["rows"])
                self.assertEqual(seen, [seen[0]] * 5)
                self.assertEqual(frames, [])

    def test_real_generated_typed_refusal_metadata_keeps_pending_until_recovery(self):
        from aip_sdk import _generated_create, _generated_upsert, _generated_write_extension
        fields = {"count": {"type": "Int", "nullable": False}}
        for wire in ("decimal-string-v13", "safe-number-v13"):
            identity = "11" if wire == "decimal-string-v13" else 11
            create = lambda c, key: _generated_create(c, "Event", {"title": "journal"}, key, "Id", wire)
            upsert = lambda c, key: _generated_upsert(c, "Event", {"title": "journal"}, {"values": {"title": "new"}}, key, "Id", wire)
            extension = lambda c, key: _generated_write_extension(c, "Event.write", {}, key, fields, wire)
            create_receipt = {"ok": True, "contractFingerprint": FP, "applied": [], "created": [{"resource": "Event", "id": identity}], "tags": ["Event"]}
            upsert_receipt = {"ok": True, "contractFingerprint": FP, "outcome": "created", "id": identity, "created": identity, "tags": ["Event"]}
            extension_receipt = {"ok": True, "contractFingerprint": FP, "output": {"count": 2}, "tags": ["Event"]}
            cases = [(create, create_receipt, "msg", 123), (create, create_receipt, "replayed", "true"),
                     (create, create_receipt, "recovered", None), (upsert, upsert_receipt, "msg", 123),
                     (extension, extension_receipt, "replayed", 1)]
            for helper, receipt, field, value in cases:
                with self.subTest(wire=wire, field=field, receipt=receipt):
                    bad = {"ok": False, "code": "WIRE.BAD_VALUE", field: value}
                    frames = [("length", 200, bad)] * 3 + [("length", 200, receipt)]
                    client, seen = self._loopback_frames(frames)
                    with self.assertRaises(WriteUnsettled) as failure:
                        helper(client, "typed-refusal")
                    self.assertEqual((failure.exception.key, failure.exception.request_id),
                                     ("typed-refusal", "req_0123456789abcdef01234567"))
                    self.assertEqual(client.pending(), ["typed-refusal"])
                    self.assertEqual(len(seen), 3)
                    recovered = client.retry_pending()
                    self.assertEqual(recovered, [{**receipt, "recovered": True, "key": "typed-refusal"}])
                    self.assertEqual(client.pending(), [])
                    self.assertEqual(seen, [seen[0]] * 4)
                    self.assertEqual(frames, [])

    def test_real_typed_valid_refusal_and_historical_dynamic_failure_behavior_unchanged(self):
        from aip_sdk import _generated_create
        for wire in ("decimal-string-v13", "safe-number-v13"):
            with self.subTest(wire=wire):
                valid = {"ok": False, "code": "WIRE.FUTURE_RESULT", "msg": "later result", "retry": "never", "replayed": False}
                normal = {"ok": False, "code": "WIRE.BAD_VALUE", "msg": "invalid title"}
                malformed = {"ok": False, "code": "WIRE.BAD_VALUE", "msg": 123}
                frames = [("length", 200, valid), ("length", 200, normal), ("length", 200, malformed)]
                client, seen = self._loopback_frames(frames)
                for key, expected in (("future-refusal", valid), ("ordinary-refusal", normal)):
                    result = _generated_create(client, "Event", {"title": "journal"}, key, "Id", wire)
                    self.assertEqual(result, {**expected, "requestId": "req_0123456789abcdef01234567"})
                    self.assertEqual(client.pending(), [])
                dynamic = client.create("Event", {"title": "journal"}, key="dynamic", retries=0)
                self.assertEqual(dynamic, {**malformed, "requestId": "req_0123456789abcdef01234567"})
                self.assertEqual(client.pending(), [])
                self.assertEqual([body["key"] for _, body, *_ in seen], ["future-refusal", "ordinary-refusal", "dynamic"])
                self.assertEqual(frames, [])

    def test_real_write_status_requires_wire_failure_code_without_settling(self):
        for identity in ("11", 11):
            with self.subTest(identity=identity):
                request = {"apply": "Event.mark", "target": {"ids": [identity]}}
                good = {"ok": True, "contractFingerprint": FP, "changed": [identity], "unchanged": [], "tags": ["Event"]}
                invalid = ["not-wire", "WIRE.bad", "WIRE.", "WIRE.BAD_VALUE\n", "", 1, None]
                future = {"ok": False, "code": "WIRE.FUTURE_RESULT", "retry": "later"}
                missing = {"ok": False, "code": "WIRE.NOT_FOUND", "retry": "never"}
                # Apply already refuses malformed codes; status must not
                # treat identical malformed failure shape as a receipt.
                frames = [("length", 200, {"ok": False, "code": "not-wire"})]
                frames += [("length", 200, {"ok": False, "code": code}) for code in invalid]
                frames += [("length", 409, future), ("length", 404, missing), ("length", 200, good), ("length", 200, good)]
                client, seen = self._loopback_frames(frames)
                with self.assertRaises(WriteUnsettled):
                    client.apply(request, key="status-key", retries=0)
                for code in invalid:
                    with self.subTest(code=code):
                        with self.assertRaises(AipError) as failure:
                            client.status(request, "status-key")
                        self.assertEqual((failure.exception.code, failure.exception.request_id),
                                         ("CLIENT.PROTOCOL_ERROR", "req_0123456789abcdef01234567"))
                        self.assertEqual(client.pending(), ["status-key"])
                self.assertEqual(client.status(request, "status-key"), future)
                self.assertEqual(client.status(request, "status-key"), missing)
                self.assertEqual(client.status(request, "status-key"), good)
                self.assertEqual(client.pending(), ["status-key"])
                self.assertEqual(client.retry_pending(), [{**good, "recovered": True, "key": "status-key"}])
                self.assertEqual(client.pending(), [])
                self.assertEqual([path for path, *_ in seen], ["/apply"] + ["/status"] * (len(invalid) + 3) + ["/apply"])
                self.assertEqual([body for _, body, *_ in seen], [seen[0][1]] * len(seen))
                self.assertEqual(frames, [])

    def test_real_preheader_framing_failure_retains_write_key_until_same_key_recovery(self):
        for identity in ("1", 1):
            for kind in ("invalid-status", "long-status"):
                with self.subTest(identity=identity, kind=kind):
                    good = {"ok": True, "contractFingerprint": FP, "changed": [identity], "unchanged": [], "tags": ["Event"]}
                    frames = [(kind, 200, good), ("length", 200, good), ("length", 200, good)]
                    client, seen = self._loopback_frames(frames)
                    request = {"apply": "Event.mark", "target": {"ids": [identity]}}
                    with self.assertRaises(WriteUnsettled) as failure:
                        client.apply(request, key="preheader-key", retries=0)
                    self.assertEqual((failure.exception.key, failure.exception.request, failure.exception.request_id,
                                      failure.exception.retry), ("preheader-key", request, None, None))
                    self.assertEqual(client.pending(), ["preheader-key"])
                    self.assertEqual(client.status(request, "preheader-key"), good)
                    self.assertEqual(client.pending(), ["preheader-key"])
                    self.assertEqual(client.retry_pending(), [{**good, "recovered": True, "key": "preheader-key"}])
                    self.assertEqual(client.pending(), [])
                    self.assertEqual([path for path, *_ in seen], ["/apply", "/status", "/apply"])
                    self.assertEqual([body for _, body, *_ in seen], [seen[0][1]] * 3)
                    self.assertEqual(frames, [])

    def test_injected_transport_http_exception_retains_existing_caller_contract(self):
        import http.client
        server = FakeServer()
        server.script("/read", http.client.BadStatusLine("custom transport failure"))
        client = connect("http://aip", "t1", FP, transport=server)
        with self.assertRaises(http.client.BadStatusLine):
            client.read({"read": "Event", "select": ["id"]})

    def test_real_body_timeout_write_retains_pending_identity_and_replay(self):
        good = {"ok": True, "contractFingerprint": FP, "changed": ["1"], "unchanged": [], "tags": ["Event"]}
        frames = [("body-timeout", 200, good), ("length", 200, good)]
        client, seen = self._loopback_frames(frames, timeout=0.5)
        request = {"apply": "Event.mark", "target": {"ids": ["1"]}}
        with self.assertRaises(WriteUnsettled) as failure:
            client.apply(request, key="body-timeout-key", retries=0)
        self.assertEqual((failure.exception.key, failure.exception.request_id, failure.exception.retry),
                         ("body-timeout-key", "req_0123456789abcdef01234567", None))
        self.assertEqual(client.pending(), ["body-timeout-key"])
        self.assertEqual(client.apply(request, key="body-timeout-key", retries=0), {**good, "recovered": True})
        self.assertEqual(client.pending(), [])
        self.assertEqual(seen, [seen[0]] * 2)
        self.assertEqual(frames, [])

    def test_real_body_timeout_event_watch_keeps_same_cursor_and_terminal_refusal(self):
        from unittest.mock import patch

        unsafe = {"cursor": "partial", "payload": "not a complete page"}
        good = {"cursor": "event-one", "payload": {"n": 1}}
        frames = [
            ("body-timeout", 200, {"ok": True, "contractFingerprint": FP,
                                   "events": [unsafe], "cursor": "partial-page"}),
            ("length", 200, {"ok": True, "contractFingerprint": FP,
                              "events": [good], "cursor": "page-one"}),
            ("length", 410, {"ok": False, "code": "WIRE.CURSOR_EXPIRED", "retry": "never"}),
        ]
        client, seen = self._loopback_frames(frames, timeout=0.5)
        watch = client.events.watch("notifications", after="cursor/start", interval=0.05)
        with patch("time.sleep") as sleep:
            self.assertEqual(next(watch), good)
            sleep.assert_called_once_with(0.05)
            with self.assertRaises(AipError) as failure:
                next(watch)
        self.assertEqual((failure.exception.code, failure.exception.request_id, failure.exception.retry),
                         ("WIRE.CURSOR_EXPIRED", "req_0123456789abcdef01234567", "never"))
        self.assertEqual([body["after"] for _, body, _, _ in seen],
                         ["cursor/start", "cursor/start", "page-one"])
        self.assertEqual(frames, [])

    def test_real_conflicting_lengths_cannot_certify_managed_file_receipt(self):
        good = {"ok": True, "contractFingerprint": FP, "file": {
            "id": "file-1", "bucket": "reports", "name": "a.txt", "mediaType": "text/plain", "size": 1}}
        for kind in ("conflicting-length", "combined-conflicting-length"):
            with self.subTest(kind=kind):
                frames = [(kind, 200, good)]
                client, seen = self._loopback_frames(frames)
                with self.assertRaises(AipError) as failure:
                    client.files.put("reports", "a.txt", b"x", "text/plain")
                self.assertEqual((failure.exception.code, failure.exception.request_id, failure.exception.retry),
                                 ("CLIENT.PROTOCOL_ERROR", "req_0123456789abcdef01234567", None))
                self.assertEqual(seen, [("/files/put", {"bucket": "reports", "name": "a.txt",
                    "mediaType": "text/plain", "base64": "eA=="}, "Bearer t1", FP)])
                self.assertEqual(frames, [])

    def test_real_conflicting_lengths_cannot_settle_pending_write(self):
        good = {"ok": True, "contractFingerprint": FP, "changed": ["1"], "unchanged": [], "tags": ["Event"]}
        request = {"apply": "Event.mark", "target": {"ids": ["1"]}}
        for kind in ("conflicting-length", "combined-conflicting-length"):
            with self.subTest(kind=kind):
                frames = [(kind, 200, good), ("duplicate-length", 200, good)]
                client, seen = self._loopback_frames(frames)
                with self.assertRaises(WriteUnsettled) as failure:
                    client.apply(request, key="same-key", retries=0)
                self.assertEqual((failure.exception.key, failure.exception.request_id),
                                 ("same-key", "req_0123456789abcdef01234567"))
                self.assertEqual(client.pending(), ["same-key"])
                self.assertEqual(len(seen), 1, "no automatic resend")
                self.assertEqual(client.apply(request, key="same-key", retries=0), {**good, "recovered": True})
                self.assertEqual(client.pending(), [])
                self.assertEqual(seen, [("/apply", {"request": request, "key": "same-key"}, "Bearer t1", FP)] * 2)
                self.assertEqual(frames, [])

    def test_real_error_status_success_cannot_settle_read(self):
        good = {"ok": True, "contractFingerprint": FP, "rows": [{"id": "1"}], "deps": ["Event"]}
        for status in (401, 429, 502, 307):
            with self.subTest(status=status):
                frames = [("redirect-json" if status == 307 else "length", status, good), ("length", 201, good)]
                client, seen = self._loopback_frames(frames)
                request = {"read": "Event", "select": ["id"]}
                with self.assertRaises(AipError) as failure:
                    client.read(request)
                self.assertEqual((failure.exception.code, failure.exception.request_id, failure.exception.retry),
                                 ("CLIENT.PROTOCOL_ERROR", "req_0123456789abcdef01234567", None))
                self.assertEqual(len(seen), 1)
                self.assertEqual(client.read(request), good["rows"])
                self.assertEqual(len(seen), 2)
                self.assertEqual(frames, [])

    def test_real_error_status_negative_envelopes_keep_wire_diagnostics(self):
        codes = ((401, "WIRE.UNAUTHENTICATED", "reauthenticate"),
                 (429, "WIRE.RATE_LIMITED", "later"), (500, "WIRE.INTERNAL", "never"))
        frames = [("length", status, {"ok": False, "code": code, "retry": retry})
                  for status, code, retry in codes]
        client, seen = self._loopback_frames(frames)
        for _, code, retry in codes:
            with self.assertRaises(AipError) as failure:
                client.read({"read": "Event", "select": ["id"]})
            self.assertEqual((failure.exception.code, failure.exception.retry, failure.exception.request_id),
                             (code, retry, "req_0123456789abcdef01234567"))
        self.assertEqual(len(seen), 3)
        self.assertEqual(frames, [])

    def test_real_error_status_success_never_settles_pending_key(self):
        good = {"ok": True, "contractFingerprint": FP, "changed": ["1"], "unchanged": [], "tags": ["Event"]}
        request = {"apply": "Event.mark", "target": {"ids": ["1"]}}
        for status in (429, 502, 307):
            with self.subTest(status=status):
                frames = [("redirect-json" if status == 307 else "length", status, good), ("length", 200, good)]
                client, seen = self._loopback_frames(frames)
                with self.assertRaises(WriteUnsettled) as failure:
                    client.apply(request, key="same-key", retries=0)
                self.assertEqual((failure.exception.key, failure.exception.request_id),
                                 ("same-key", "req_0123456789abcdef01234567"))
                self.assertEqual(client.pending(), ["same-key"])
                self.assertEqual(len(seen), 1, "no automatic resend")
                self.assertEqual(client.apply(request, key="same-key", retries=0), {**good, "recovered": True})
                self.assertEqual(client.pending(), [])
                self.assertEqual(len(seen), 2)
                self.assertEqual(seen[0], seen[1])
                self.assertEqual(frames, [])

    def test_real_error_status_success_default_retries_keep_same_implicit_key_and_body(self):
        good = {"ok": True, "contractFingerprint": FP, "changed": ["1"], "unchanged": [], "tags": ["Event"]}
        request = {"apply": "Event.mark", "target": {"ids": ["1"]}}
        frames = [("length", status, good) for status in (429, 502, 500, 200)]
        client, seen = self._loopback_frames(frames)
        with self.assertRaises(WriteUnsettled) as failure:
            client.apply(request)
        key = failure.exception.key
        self.assertTrue(key)
        self.assertEqual(failure.exception.request_id, "req_0123456789abcdef01234567")
        self.assertEqual(client.pending(), [key])
        self.assertEqual(seen, [("/apply", {"request": request, "key": key}, "Bearer t1", FP)] * 3)
        self.assertEqual(client.apply(request, retries=0), {**good, "recovered": True})
        self.assertEqual(client.pending(), [])
        self.assertEqual(seen, [seen[0]] * 4)
        self.assertEqual(frames, [])

    def test_real_managed_file_metadata_rejects_non_native_strings_without_callbacks(self):
        callbacks = []
        class CallbackText(str):
            def __len__(self):
                callbacks.append("len")
                raise RuntimeError("must not execute")
            def __eq__(self, other):
                callbacks.append("eq")
                raise RuntimeError("must not execute")
            def __contains__(self, other):
                callbacks.append("contains")
                raise RuntimeError("must not execute")
            def encode(self, *args, **kwargs):
                callbacks.append("encode")
                raise RuntimeError("must not execute")
        class Spoof:
            @property
            def __class__(self):
                callbacks.append("class")
                return str

        frames = [("file-receipt", 200, None)]
        client, seen = self._loopback_frames(frames)
        for invoke in (
            lambda: client.files.put(CallbackText("reports"), "a.txt", b"x", "text/plain"),
            lambda: client.files.put("reports", CallbackText("a.txt"), b"x", "text/plain"),
            lambda: client.files.put("reports", "a.txt", b"x", CallbackText("text/plain")),
            lambda: client.files.get(CallbackText("file-1")),
            lambda: client.files.delete(CallbackText("file-1")),
            lambda: client.files.put(Spoof(), "a.txt", b"x", "text/plain"),
        ):
            with self.subTest(invoke=invoke):
                with self.assertRaises(AipError) as failure:
                    invoke()
                self.assertEqual(failure.exception.code, "WIRE.BAD_VALUE")
        self.assertEqual((callbacks, seen, len(frames)), ([], [], 1))

    def test_real_tiny_file_metadata_path_mime_and_opaque_handle_controls(self):
        frames = [("file-receipt", 200, None), ("file-receipt", 200, None)]
        client, seen = self._loopback_frames(frames)
        for path in (".", "..", "a/b", "a\\b", "../a", " a", "a ", "é", "x" * 129):
            with self.subTest(path=path):
                with self.assertRaises(AipError) as failure:
                    client.files.put("reports", path, b"x", "text/plain")
                self.assertEqual(failure.exception.code, "WIRE.BAD_VALUE")
        for mime in ("text/plain; charset=utf-8", "text/plain/extra", "text//plain", "text/" + "x" * 123):
            with self.subTest(mime=mime):
                with self.assertRaises(AipError) as failure:
                    client.files.put("reports", "a.txt", b"x", mime)
                self.assertEqual(failure.exception.code, "WIRE.BAD_VALUE")
        self.assertEqual(seen, [])
        # The established contract checks metadata, not bytes or extension.
        # Harmless one-byte text with a declared mismatched bare MIME remains
        # a valid metadata-only SDK input; this synthetic peer is not a scanner.
        entry = client.files.put("reports", "note.txt", b"x", "application/pdf")
        self.assertEqual((entry["id"], entry["mediaType"], entry["size"]), ("file-1", "application/pdf", 1))
        name = "x" * 128
        media = "text/" + "x" * 122
        entry = client.files.put("reports", name, b"x", media)
        self.assertEqual((entry["name"], entry["mediaType"], entry["size"]), (name, media, 1))
        self.assertEqual(len(seen), 2)
        self.assertEqual(frames, [])

    def test_real_managed_file_upload_rejects_oversize_hidden_by_length_override(self):
        class MisreportedBytes(bytes):
            def __len__(self):
                return 1

        frames = [("file-receipt", 200, None)]
        client, seen = self._loopback_frames(frames)
        data = MisreportedBytes(b"x" * (768 * 1024 - 1024 + 1))
        with self.assertRaises(AipError) as failure:
            client.files.put("reports", "a.txt", data, "text/plain")
        self.assertEqual((failure.exception.code, len(seen), len(frames)), ("WIRE.BAD_VALUE", 0, 1))

    def test_real_managed_file_upload_uses_intrinsic_immutable_bytes_without_callbacks(self):
        callbacks = []

        class CallbackBytes(bytes):
            def __len__(self):
                callbacks.append("len")
                return 4

            def __bytes__(self):
                callbacks.append("bytes")
                return b"WXYZ"

            def __buffer__(self, flags):
                callbacks.append("buffer")
                return memoryview(b"ZZZZ")

            def __getitem__(self, key):
                callbacks.append("getitem")
                return b"YYYY"

            def __iter__(self):
                callbacks.append("iter")
                return iter(b"RRRR")

        frames = [("file-receipt", 200, None)]
        client, seen = self._loopback_frames(frames)
        receipt = client.files.put("reports", "a.txt", CallbackBytes(b"ABCD"), "text/plain")
        self.assertEqual((receipt["size"], callbacks, seen, frames), (4, [], [
            ("/files/put", {"bucket": "reports", "name": "a.txt", "mediaType": "text/plain",
                            "base64": "QUJDRA=="}, "Bearer t1", FP)
        ], []))

    def test_real_managed_file_upload_measures_valid_subclass_from_actual_bytes(self):
        class MisreportedBytes(bytes):
            def __len__(self):
                return 1

        frames = [("file-receipt", 200, None)]
        client, seen = self._loopback_frames(frames)
        receipt = client.files.put("reports", "a.txt", MisreportedBytes(b"ABCD"), "text/plain")
        self.assertEqual(receipt["size"], 4)
        self.assertEqual(seen, [("/files/put", {"bucket": "reports", "name": "a.txt",
            "mediaType": "text/plain", "base64": "QUJDRA=="}, "Bearer t1", FP)])
        self.assertEqual(frames, [])

    def test_real_managed_file_upload_rejects_bytes_class_spoof_and_non_bytes(self):
        callbacks = []

        class Spoof:
            @property
            def __class__(self):
                callbacks.append("class")
                return bytes

            def __len__(self):
                callbacks.append("len")
                return 1

            def __buffer__(self, flags):
                callbacks.append("buffer")
                return memoryview(b"a")

        frames = [("file-receipt", 200, None)]
        client, seen = self._loopback_frames(frames)
        for data in (bytearray(b"a"), memoryview(b"a"), "a", Spoof()):
            with self.subTest(actual_type=type(data).__name__):
                with self.assertRaises(AipError) as failure:
                    client.files.put("reports", "a.txt", data, "text/plain")
                self.assertEqual(failure.exception.code, "WIRE.BAD_VALUE")
        self.assertEqual((seen, callbacks, len(frames)), ([], [], 1))

    def test_real_managed_file_upload_preserves_empty_and_actual_limit_controls(self):
        import base64

        class PlainSubclass(bytes):
            pass

        samples = [b"", b"\x00\x80\xff", PlainSubclass(b"abc"), b"x" * (768 * 1024 - 1024)]
        frames = [("file-receipt", 200, None) for _ in samples]
        client, seen = self._loopback_frames(frames)
        for sample in samples:
            receipt = client.files.put("reports", "a.txt", sample, "text/plain")
            self.assertEqual(receipt["size"], len(sample))
        self.assertEqual(seen, [
            ("/files/put", {"bucket": "reports", "name": "a.txt", "mediaType": "text/plain",
                            "base64": base64.b64encode(sample).decode("ascii")}, "Bearer t1", FP)
            for sample in samples
        ])
        self.assertEqual(frames, [])

    def test_real_event_watch_retries_truncated_json_frame_and_disconnect_without_advancing(self):
        from unittest.mock import patch

        unsafe = {"cursor": "premature", "payload": "must not be yielded"}
        good = {"cursor": "event-one", "payload": {"n": 1}}
        frames = [
            ("truncated", 200, {"ok": True, "contractFingerprint": FP,
                                "events": [unsafe], "cursor": "premature-page"}),
            ("disconnect", 200, None),
            ("chunked", 200, {"ok": True, "contractFingerprint": FP,
                              "events": [good], "cursor": "opaque:page-one"}),
            ("eof", 410, {"ok": False, "code": "WIRE.CURSOR_EXPIRED", "retry": "never"}),
        ]
        client, seen = self._loopback_frames(frames)
        watch = client.events.watch("notifications", after="opaque:start", interval=0.05)
        with patch("time.sleep") as sleep:
            self.assertEqual(next(watch), good)
            self.assertEqual([call.args[0] for call in sleep.call_args_list], [0.05, 0.1])
            with self.assertRaises(AipError) as failure:
                next(watch)
            self.assertEqual((failure.exception.code, failure.exception.retry, failure.exception.request_id),
                             ("WIRE.CURSOR_EXPIRED", "never", "req_0123456789abcdef01234567"))
        self.assertEqual([body["after"] for _, body, _, _ in seen],
                         ["opaque:start", "opaque:start", "opaque:start", "opaque:page-one"])
        self.assertTrue(all(path == "/events/read" and token == "Bearer t1" and fingerprint == FP
                            for path, _, token, fingerprint in seen))
        self.assertEqual(frames, [])

    def test_real_truncated_write_success_never_settles_pending_key(self):
        good = {"ok": True, "contractFingerprint": FP, "changed": ["1"], "unchanged": [], "tags": ["Event"]}
        frames = [("truncated", 200, good), ("length", 200, good)]
        client, seen = self._loopback_frames(frames)
        request = {"apply": "Event.mark", "target": {"ids": ["1"]}}
        with self.assertRaises(WriteUnsettled) as failure:
            client.apply(request, key="same-key", retries=0)
        self.assertEqual(failure.exception.key, "same-key")
        self.assertEqual(failure.exception.request_id, "req_0123456789abcdef01234567")
        self.assertEqual(client.pending(), ["same-key"])
        outcome = client.apply(request, key="same-key", retries=0)
        self.assertEqual(outcome, {**good, "recovered": True})
        self.assertEqual(client.pending(), [])
        self.assertEqual(seen[0], seen[1])
        self.assertEqual(frames, [])

    def test_real_incomplete_chunked_event_pages_retry_without_advancing(self):
        from unittest.mock import patch

        unsafe = {"cursor": "premature", "payload": "must not be yielded"}
        good = {"cursor": "event-one", "payload": {"n": 1}}
        frames = [
            ("chunk-truncated-end", 200, {"ok": True, "contractFingerprint": FP,
                                         "events": [unsafe], "cursor": "premature-page"}),
            ("chunk-truncated-data", 200, {"ok": True, "contractFingerprint": FP,
                                          "events": [unsafe], "cursor": "premature-page"}),
            ("chunked", 200, {"ok": True, "contractFingerprint": FP,
                              "events": [good], "cursor": "opaque:page-one"}),
            ("chunked", 410, {"ok": False, "code": "WIRE.CURSOR_EXPIRED", "retry": "never"}),
        ]
        client, seen = self._loopback_frames(frames)
        watch = client.events.watch("notifications", after="opaque:start", interval=0.05)
        with patch("time.sleep") as sleep:
            self.assertEqual(next(watch), good)
            self.assertEqual([call.args[0] for call in sleep.call_args_list], [0.05, 0.1])
            with self.assertRaises(AipError) as failure:
                next(watch)
        self.assertEqual((failure.exception.code, failure.exception.retry, failure.exception.request_id),
                         ("WIRE.CURSOR_EXPIRED", "never", "req_0123456789abcdef01234567"))
        self.assertEqual([body["after"] for _, body, _, _ in seen],
                         ["opaque:start", "opaque:start", "opaque:start", "opaque:page-one"])
        self.assertTrue(all(path == "/events/read" and token == "Bearer t1" and fingerprint == FP
                            for path, _, token, fingerprint in seen))
        self.assertEqual(frames, [])

    def test_real_incomplete_chunked_write_keeps_pending_key_until_complete_replay(self):
        good = {"ok": True, "contractFingerprint": FP, "changed": ["1"], "unchanged": [], "tags": ["Event"]}
        frames = [("chunk-truncated-data", 200, good), ("chunk-truncated-end", 200, good), ("chunked", 200, good)]
        client, seen = self._loopback_frames(frames)
        request = {"apply": "Event.mark", "target": {"ids": ["1"]}}
        with self.assertRaises(WriteUnsettled) as failure:
            client.apply(request, key="same-key", retries=1)
        self.assertEqual(failure.exception.key, "same-key")
        self.assertEqual(failure.exception.request_id, "req_0123456789abcdef01234567")
        self.assertEqual(client.pending(), ["same-key"])
        self.assertEqual(client.apply(request, key="same-key", retries=0), {**good, "recovered": True})
        self.assertEqual(client.pending(), [])
        self.assertEqual(seen, [seen[0]] * 3)
        self.assertEqual(frames, [])

    def test_real_invalid_chunk_framing_reports_network_error_and_request_id(self):
        frames = [
            ("chunk-invalid-size", 200, {"ok": True, "contractFingerprint": FP, "events": [], "cursor": "same"}),
            ("chunk-truncated-end", 410, {"ok": False, "code": "WIRE.CURSOR_EXPIRED", "retry": "never"}),
            ("chunked", 200, {"ok": True, "contractFingerprint": FP, "events": [], "cursor": "same"}),
        ]
        client, seen = self._loopback_frames(frames)
        for _ in range(2):
            with self.assertRaises(AipError) as failure:
                client.events.read("notifications", after="same")
            self.assertEqual((failure.exception.code, failure.exception.request_id, failure.exception.retry),
                             ("CLIENT.NETWORK_ERROR", "req_0123456789abcdef01234567", None))
        self.assertEqual(client.events.read("notifications", after="same"), {"events": [], "cursor": "same"})
        self.assertEqual(len(seen), 3)
        self.assertEqual(frames, [])

    def test_real_valid_content_length_chunked_and_eof_event_pages_are_accepted(self):
        good = {"ok": True, "contractFingerprint": FP, "events": [], "cursor": "same"}
        # Preserve urllib's existing framing decisions, including duplicate
        # equal lengths and invalid nonnumeric length interpreted as EOF.
        kinds = ("length", "chunked", "eof", "duplicate-length", "invalid-length")
        frames = [(kind, 200, good) for kind in kinds]
        client, seen = self._loopback_frames(frames)
        for _ in kinds:
            self.assertEqual(client.events.read("notifications", after="same"), {"events": [], "cursor": "same"})
        self.assertEqual(len(seen), len(kinds))
        self.assertEqual(frames, [])

    def test_real_redirect_json_is_never_an_event_page(self):
        unsafe = {"ok": True, "contractFingerprint": FP,
                  "events": [{"cursor": "premature", "payload": "must not be yielded"}],
                  "cursor": "premature-page"}
        redirects = (301, 302, 303, 307, 308)
        frames = [("redirect-json", status, unsafe) for status in redirects]
        frames.append(("length", 200, {"ok": True, "contractFingerprint": FP,
                                      "events": [], "cursor": "same"}))
        client, seen = self._loopback_frames(frames)
        for status in redirects:
            with self.subTest(status=status):
                with self.assertRaises(AipError) as failure:
                    client.events.read("notifications", after="same")
                self.assertEqual((failure.exception.code, failure.exception.request_id),
                                 ("CLIENT.PROTOCOL_ERROR", "req_0123456789abcdef01234567"))
        self.assertEqual(client.events.read("notifications", after="same"), {"events": [], "cursor": "same"})
        self.assertEqual(len(seen), len(redirects) + 1)
        self.assertTrue(all(path == "/events/read" and body["after"] == "same"
                            and token == "Bearer t1" and fingerprint == FP
                            for path, body, token, fingerprint in seen))
        self.assertEqual(frames, [])

    def test_real_redirect_receipt_never_settles_write_until_complete_replay(self):
        good = {"ok": True, "contractFingerprint": FP, "changed": ["1"], "unchanged": [], "tags": ["Event"]}
        fake_rejection = {"ok": False, "code": "WIRE.EXTENSION_REJECTED", "retry": "never"}
        frames = [("redirect-json", 307, good), ("redirect-json", 302, fake_rejection), ("length", 200, good)]
        client, seen = self._loopback_frames(frames)
        request = {"apply": "Event.mark", "target": {"ids": ["1"]}}
        with self.assertRaises(WriteUnsettled) as failure:
            client.apply(request, key="same-key", retries=1)
        self.assertEqual(failure.exception.key, "same-key")
        self.assertEqual(failure.exception.request_id, "req_0123456789abcdef01234567")
        self.assertEqual(client.pending(), ["same-key"])
        self.assertEqual(client.apply(request, key="same-key", retries=0), {**good, "recovered": True})
        self.assertEqual(client.pending(), [])
        self.assertEqual(seen, [seen[0]] * 3)
        self.assertEqual(frames, [])

    def test_refuses_clear_text_remote_and_non_http_schemes(self):
        for base in ("http://example.com", "ftp://example.com", "file:///etc/passwd"):
            client = connect(base, "t1", FP)
            with self.assertRaises(AipError) as raised:
                client.read({"read": "Event", "select": ["id"]})
            self.assertEqual(raised.exception.code, "CLIENT.PROTOCOL_ERROR", base)

    def test_does_not_follow_redirects_with_the_bearer_token(self):
        seen = []

        class Sink(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                seen.append(self.headers.get("authorization"))
                self.send_response(200)
                self.send_header("connection", "close")
                self.end_headers()
                self.wfile.write(b'{"ok":true}')
                self.close_connection = True

            def log_message(self, *args):
                pass

        sink = http.server.HTTPServer(("127.0.0.1", 0), Sink)
        target = f"http://127.0.0.1:{sink.server_port}/steal"

        class Redirect(http.server.BaseHTTPRequestHandler):
            def do_POST(self):
                self.rfile.read(int(self.headers.get("content-length", 0)))
                self.send_response(302)
                self.send_header("location", target)
                self.send_header("connection", "close")
                self.end_headers()
                self.close_connection = True

            def log_message(self, *args):
                pass

        redirector = http.server.HTTPServer(("127.0.0.1", 0), Redirect)
        threads = [threading.Thread(target=s.serve_forever, daemon=True) for s in (sink, redirector)]
        for t in threads:
            t.start()
        try:
            client = connect(f"http://127.0.0.1:{redirector.server_port}", "secret-token", FP)
            with self.assertRaises(AipError):
                client.read({"read": "Event", "select": ["id"]})
            self.assertEqual(seen, [], "the redirect target must never receive the bearer token")
        finally:
            for server in (sink, redirector):
                server.shutdown()
                server.server_close()
            for t in threads:
                t.join()

class RetryMetadataTest(unittest.TestCase):
    def test_unsettled_write_keeps_server_retry_guidance(self):
        server = FakeServer()
        server.script('/apply', {'ok': False, 'code': 'WIRE.COMMIT_UNKNOWN', 'retry': 'check-first', 'requestId': 'req_0123456789abcdef01234567'})
        client = connect('http://aip', 't1', FP, transport=server)
        with self.assertRaises(WriteUnsettled) as caught:
            client.apply({'apply': 'Event.mark'}, key='retry-metadata', retries=0)
        self.assertEqual(caught.exception.retry, 'check-first')
        self.assertEqual(caught.exception.request_id, 'req_0123456789abcdef01234567')

    def test_rejected_write_discards_unknown_retry_value(self):
        server = FakeServer()
        server.script('/apply', {'ok': False, 'code': 'WIRE.BAD_VALUE', 'retry': 'sometimes'})
        client = connect('http://aip', 't1', FP, transport=server)
        self.assertNotIn('retry', client.apply({'apply': 'Event.mark'}, key='bad-retry'))


class ExtensionAndTokenTest(unittest.TestCase):
    def test_an_empty_token_is_named_instead_of_failing_the_session_contract(self):
        for blank in ("", "   "):
            with self.assertRaises(AipError) as raised:
                connect("http://aip", blank, transport=FakeServer())
            self.assertEqual(raised.exception.code, "CLIENT.INVALID_TOKEN")
            self.assertIn("None", str(raised.exception))
        anonymous = FakeServer(actors={"": None})
        self.assertIsNotNone(connect("http://aip", None, transport=anonymous))
        client = connect("http://aip", "t1", FP, transport=FakeServer())
        for bad in ("", None):
            with self.assertRaises(AipError) as raised:
                client.replace_session(bad)
            self.assertEqual(raised.exception.code, "CLIENT.INVALID_TOKEN")

    def test_write_extension_sends_the_extension_request_and_reads_the_business_rejection(self):
        server = FakeServer()
        rejected = {"ok": False, "code": "WIRE.EXTENSION_REJECTED", "appCode": "INSUFFICIENT_STOCK", "msg": "재고가 부족합니다",
                    "retry": "never", "requestId": "req_0123456789abcdef"}
        server.script("/apply", {"ok": True, "output": {"total": "30.00"}, "tags": ["Order"], "contractFingerprint": FP}, rejected,
                      {"ok": False, "code": "WIRE.EXTENSION_ERROR", "retry": "never"})
        client = connect("http://aip", "t1", FP, transport=server)
        done = client.write_extension("Order.place", {"id": "7"}, key="place-7")
        self.assertEqual(done["output"], {"total": "30.00"})
        self.assertIsNone(extension_rejection(done))
        sent = [c for c in server.calls if c[0] == "/apply"][0]
        self.assertEqual(sent[2], {"request": {"extension": "Order.place", "input": {"id": "7"}}, "key": "place-7"})
        result = client.write_extension("Order.place", {"id": "8"}, key="place-8")
        self.assertEqual((result["code"], result["appCode"], result["retry"]), ("WIRE.EXTENSION_REJECTED", "INSUFFICIENT_STOCK", "never"))
        rejection = extension_rejection(result)
        self.assertIsInstance(rejection, ExtensionRejected)
        self.assertEqual((rejection.code, rejection.app_code, str(rejection), rejection.request_id), ("WIRE.EXTENSION_REJECTED", "INSUFFICIENT_STOCK", "재고가 부족합니다", "req_0123456789abcdef"))
        self.assertEqual(client.pending(), [], "a business rejection is final, not an unsettled write")
        broken = client.write_extension("Order.place", {"id": "9"}, key="place-9")
        self.assertEqual(broken["code"], "WIRE.EXTENSION_ERROR")
        self.assertIsNone(extension_rejection(broken), "a failing extension is a code bug, not a business refusal")
        for bad in ("place", "order.place", "Order."):
            with self.assertRaises(AipError):
                client.write_extension(bad, {})

    def test_operation_business_refusal_uses_the_same_validated_error_as_write(self):
        server = FakeServer()
        server.script("/capabilities", {"ok": True, "contractFingerprint": FP, "operations": {
            "probe": {"input": {}, "output": {"length": {"type": "Int", "nullable": False}}},
        }})
        good = {"ok": False, "code": "WIRE.EXTENSION_REJECTED", "appCode": "NOT_READY",
                "msg": "준비 중😀", "retry": "never", "requestId": "req_0123456789abcdef"}
        invalid = [
            {**good, "appCode": "WIRE.FORBIDDEN"},
            {**good, "appCode": "LOWER\n"},
            {**good, "appCode": "A" * 49},
            {**good, "msg": ""},
            {**good, "msg": " "},
            {**good, "msg": "a\nb"},
            {**good, "msg": "private\u202e"},
            {**good, "msg": "\ud800"},
            {**good, "msg": "😀" * 201},
        ]
        server.script("/operation", good, *invalid, {**good, "msg": "😀" * 200})
        client = connect("http://aip", "t1", FP, transport=server)
        with self.assertRaises(ExtensionRejected) as raised:
            client.operation("probe", {})
        self.assertEqual((raised.exception.app_code, str(raised.exception), raised.exception.retry, raised.exception.request_id),
                         ("NOT_READY", "준비 중😀", "never", "req_0123456789abcdef"))
        for body in invalid:
            with self.subTest(body=repr(body)):
                self.assertIsNone(extension_rejection(body))
                with self.assertRaises(AipError) as raised:
                    client.operation("probe", {})
                self.assertNotIsInstance(raised.exception, ExtensionRejected)
                self.assertIsNone(raised.exception.app_code)
                if body["msg"] == "\ud800":
                    # An invalid Unicode scalar fails the JSON boundary, before
                    # interpreting any application-level refusal.
                    self.assertEqual(raised.exception.code, "CLIENT.PROTOCOL_ERROR")
                    self.assertEqual(raised.exception.request_id, good["requestId"])
                    self.assertEqual(raised.exception.retry, "never")
                else:
                    self.assertEqual(str(raised.exception), "WIRE.EXTENSION_REJECTED")
        with self.assertRaises(ExtensionRejected) as raised:
            client.operation("probe", {})
        self.assertEqual(str(raised.exception), "😀" * 200)

    def test_write_extension_keeps_the_key_and_replays_after_a_lost_response(self):
        server = FakeServer()
        stored = {"ok": True, "output": {"total": "30.00"}, "tags": ["Order"], "replayed": True, "contractFingerprint": FP}
        server.script("/apply", ConnectionResetError(), stored)
        client = connect("http://aip", "t1", FP, transport=server)
        result = client.write_extension("Order.place", {"id": "7"}, key="place-7")
        self.assertTrue(result["recovered"] and result["replayed"])
        applies = [c for c in server.calls if c[0] == "/apply"]
        self.assertEqual([c[2]["key"] for c in applies], ["place-7", "place-7"])

    def test_create_is_a_one_operation_atomic_bundle_and_returns_the_new_id(self):
        server = FakeServer()
        server.script("/apply", {"ok": True, "applied": [], "created": [{"resource": "Task", "id": "5"}], "tags": ["Task"], "contractFingerprint": FP})
        client = connect("http://aip", "t1", FP, transport=server)
        result = client.create("Task", {"title": "t"}, key="c1")
        self.assertEqual(result["created"][0]["id"], "5")
        sent = [c for c in server.calls if c[0] == "/apply"][0]
        self.assertEqual(sent[2], {"request": {"atomic": [{"create": "Task", "values": {"title": "t"}}]}, "key": "c1"})
        with self.assertRaises(AipError):
            client.create("", {})

    def test_upsert_sends_only_values_and_update_and_checks_the_receipt(self):
        server = FakeServer()
        server.script(
            "/apply",
            {"ok": True, "outcome": "created", "id": "5", "created": "5", "tags": ["Counter"], "contractFingerprint": FP},
            {"ok": True, "outcome": "updated", "id": "5", "changed": ["5"], "unchanged": [], "tags": ["Counter"], "contractFingerprint": FP},
        )
        client = connect("http://aip", "t1", FP, transport=server)
        first = client.upsert("Counter", {"owner": "1", "code": "sku", "hits": 0}, key="u1")
        self.assertEqual((first["outcome"], first["id"]), ("created", "5"))
        second = client.upsert("Counter", {"owner": "1", "code": "sku", "hits": 0}, {"input": {"qty": 1}}, key="u2")
        self.assertEqual((second["outcome"], second["changed"]), ("updated", ["5"]))
        sent = [c[2] for c in server.calls if c[0] == "/apply"]
        self.assertEqual(sent[0], {"request": {"upsert": "Counter", "values": {"owner": "1", "code": "sku", "hits": 0}}, "key": "u1"})
        self.assertEqual(sent[1]["request"]["update"], {"input": {"qty": 1}})
        with self.assertRaises(AipError):
            client.upsert("", {})

    def test_a_malformed_upsert_receipt_is_not_trusted_and_the_key_stays_pending(self):
        for bad in (
            {"ok": True, "outcome": "created", "id": "5", "created": "6", "tags": ["Counter"]},
            {"ok": True, "outcome": "created", "id": "5", "created": "5", "changed": ["5"], "unchanged": [], "tags": ["Counter"]},
            {"ok": True, "outcome": "updated", "id": "5", "changed": ["6"], "unchanged": [], "tags": ["Counter"]},
            {"ok": True, "outcome": "updated", "id": "5", "changed": ["5"], "unchanged": ["5"], "tags": ["Counter"]},
            {"ok": True, "outcome": "updated", "id": "5", "created": "5", "changed": ["5"], "unchanged": [], "tags": ["Counter"]},
            {"ok": True, "outcome": "merged", "id": "5", "changed": ["5"], "unchanged": [], "tags": ["Counter"]},
            {"ok": True, "id": "5", "changed": ["5"], "unchanged": [], "tags": ["Counter"]},
            {"ok": True, "outcome": "created", "id": 5.5, "created": 5.5, "tags": ["Counter"]},
            {"ok": True, "outcome": "created", "id": "5", "created": "5", "applied": [], "tags": ["Counter"]},
        ):
            with self.subTest(bad=bad):
                server = FakeServer()
                server.script("/apply", bad, bad, bad)
                client = connect("http://aip", "t1", FP, transport=server)
                with self.assertRaises(WriteUnsettled):
                    client.upsert("Counter", {"owner": "1", "code": "sku", "hits": 0}, key="bad", retries=1)


    def test_upsert_created_receipt_id_type_must_match_pending_lifecycle(self):
        values = {"owner": "1", "code": "sample-item", "hits": 0}
        request = {"upsert": "Counter", "values": values}
        base = {"ok": True, "outcome": "created", "tags": ["Counter"], "contractFingerprint": FP}
        for item_id, other_id in ((1, True), (0, False), (1, 1.0), (-1, -1.0), (1, "1")):
            with self.subTest(item_id=item_id, other_id=other_id, other_type=type(other_id)):
                server = FakeServer()
                bad = {**base, "id": item_id, "created": other_id}
                good = {**base, "id": item_id, "created": item_id, "replayed": True}
                server.script("/apply", bad, good)
                client = connect("http://aip", "t1", FP, transport=server)
                with self.assertRaises(WriteUnsettled) as raised:
                    client.upsert("Counter", values, key="receipt", retries=0)
                self.assertEqual(raised.exception.key, "receipt")
                self.assertEqual(client.pending(), ["receipt"])
                result = client.upsert("Counter", values, key="receipt", retries=0)
                self.assertEqual(result["outcome"], "created")
                self.assertIs(type(result["created"]), type(item_id))
                self.assertEqual(result["created"], item_id)
                self.assertTrue(result["recovered"])
                self.assertTrue(result["replayed"])
                self.assertEqual(client.pending(), [])
                self.assertEqual([call[2] for call in server.calls if call[0] == "/apply"],
                                 [{"request": request, "key": "receipt"}] * 2)

        for item_id in (0, 1, -1, 9223372036854775807, "1", "9223372036854775807",
                        "9d05f3a0-29ef-4efc-9000-4c5e3f3eb10d"):
            with self.subTest(valid_id=item_id):
                server = FakeServer()
                server.script("/apply", {**base, "id": item_id, "created": item_id})
                client = connect("http://aip", "t1", FP, transport=server)
                result = client.upsert("Counter", values, key="receipt", retries=0)
                self.assertEqual(result["id"], item_id)
                self.assertIs(type(result["created"]), type(item_id))
                self.assertEqual(client.pending(), [])



class GeneratedSdkTest(unittest.TestCase):
    """Verifies that generated python bindings provide typed ReadResult, ApplyInput, and Operation types,
    and that runtime helper functions dispatch to client methods correctly."""

    def _generate_sdk_binding(self, fixture_path: Path, out_path: Path) -> None:
        import subprocess
        repo_root = Path(__file__).resolve().parent.parent.parent
        aip_bin = repo_root / "target" / "debug" / "aip"
        if aip_bin.exists():
            cmd = [str(aip_bin), "service", "gen", str(fixture_path), "--lang", "python", "--out", str(out_path)]
        else:
            cmd = ["cargo", "run", "-p", "aip-cli", "--bin", "aip", "--", "service", "gen", str(fixture_path), "--lang", "python", "--out", str(out_path)]
        result = subprocess.run(cmd, cwd=str(repo_root), capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, f"Generator failed:\nstdout: {result.stdout}\nstderr: {result.stderr}")

    PYTHON_39_TYPING = {"TYPE_CHECKING", "Any", "Literal", "Mapping", "NewType", "NoReturn", "Optional", "TypedDict", "Union", "cast"}

    def test_generated_module_imports_on_python_3_9(self):
        """The package says `requires-python >= 3.9`. Whatever runs when the module loads must exist on 3.9: only `typing` names
        from 3.9, and no `A | B` outside annotations (annotations stay unevaluated through `from __future__ import annotations`).
        This checks the source on every interpreter; CI-less machines can also import the module with a real 3.9 (see VERIFICATION)."""
        import ast, tempfile
        repo_root = Path(__file__).resolve().parent.parent.parent
        fixtures = [repo_root / "product" / "examples" / "default-starter" / "app.aip", repo_root / "spikes" / "spike-v6-transport" / "tests" / "fixtures" / "operations.aip"]
        with tempfile.TemporaryDirectory() as tmpdir:
            for index, fixture in enumerate(fixtures):
                out = Path(tmpdir) / f"gen{index}.py"
                self._generate_sdk_binding(fixture, out)
                tree = ast.parse(out.read_text())

                imported = {alias.name for node in tree.body if isinstance(node, ast.ImportFrom) and node.module == "typing" for alias in node.names}  # unguarded imports only
                self.assertLessEqual(imported, self.PYTHON_39_TYPING, f"{fixture.name}: typing names newer than 3.9: {imported - self.PYTHON_39_TYPING}")

                class Runtime(ast.NodeVisitor):
                    found = []

                    def visit_BinOp(self, node):
                        if isinstance(node.op, ast.BitOr):
                            self.found.append(ast.unparse(node))
                        self.generic_visit(node)

                    def visit_AnnAssign(self, node):  # the annotation is not evaluated, the assigned value is
                        if node.value is not None:
                            self.visit(node.value)

                    def visit_FunctionDef(self, node):  # annotations and the return type are not evaluated, defaults and the body are
                        for default in node.args.defaults + [d for d in node.args.kw_defaults if d is not None]:
                            self.visit(default)
                        for statement in node.body:
                            self.visit(statement)

                visitor = Runtime()
                visitor.found = []
                visitor.visit(tree)
                self.assertEqual(visitor.found, [], f"{fixture.name}: `|` evaluated at import time needs Python 3.10: {visitor.found}")

    def test_generated_types_and_runtime_helpers_from_real_fixture(self):
        import importlib.util, shutil, subprocess, sys, tempfile
        repo_root = Path(__file__).resolve().parent.parent.parent
        app_fixture = repo_root / "product" / "examples" / "default-starter" / "app.aip"
        operations_fixture = repo_root / "spikes" / "spike-v6-transport" / "tests" / "fixtures" / "operations.aip"

        with tempfile.TemporaryDirectory() as tmpdir:
            app_out = Path(tmpdir) / "app_gen.py"
            ops_out = Path(tmpdir) / "ops_gen.py"

            self._generate_sdk_binding(app_fixture, app_out)
            self._generate_sdk_binding(operations_fixture, ops_out)

            # 1. Real import and runtime helper execution for app.aip
            sys_path_entry = str(repo_root / "product" / "python")
            sys.path.insert(0, sys_path_entry)
            try:
                spec_app = importlib.util.spec_from_file_location("app_gen", app_out)
                self.assertIsNotNone(spec_app and spec_app.loader)
                mod_app = importlib.util.module_from_spec(spec_app)
                spec_app.loader.exec_module(mod_app)

                self.assertTrue(hasattr(mod_app, "CONTRACT_FINGERPRINT"))
                self.assertEqual(len(mod_app.CONTRACT_FINGERPRINT), 64)
                self.assertTrue(hasattr(mod_app, "JobState"))
                self.assertEqual(
                    typing.get_args(mod_app.JobState),
                    ("QUEUED", "RUNNING", "CANCEL_REQUESTED", "SUCCEEDED", "FAILED", "CANCELLED"),
                )
                self.assertTrue(hasattr(mod_app, "JobRun"))
                self.assertTrue(hasattr(mod_app, "EventRow"))
                self.assertTrue(hasattr(mod_app, "EventReadResult"))
                self.assertTrue(hasattr(mod_app, "ReadResult"))
                self.assertTrue(hasattr(mod_app, "EventMarkApplyInput"))
                self.assertTrue(hasattr(mod_app, "ApplyInput"))
                self.assertTrue(hasattr(mod_app, "TextLengthOperationInput"))
                self.assertTrue(hasattr(mod_app, "TextLengthOperationOutput"))
                self.assertTrue(hasattr(mod_app, "OperationInput"))
                self.assertTrue(hasattr(mod_app, "OperationOutput"))

                calls = []

                class DummyClient:
                    def read(self, query):
                        calls.append(("read", query))
                        return [{"id": "1", "title": "t"}]

                    def apply(self, request, key=None):
                        calls.append(("apply", request, key))
                        return {"ok": True, "changed": ["1"], "unchanged": []}

                    def operation(self, name, input_dict):
                        calls.append(("operation", name, input_dict))
                        return {"length": len(input_dict.get("text", ""))}

                client = DummyClient()

                rows = mod_app.read_event(client, {"read": "Event", "select": ["id", "title"]})
                self.assertEqual(rows, [{"id": "1", "title": "t"}])
                self.assertEqual(calls[-1], ("read", {"read": "Event", "select": ["id", "title"]}))

                apply_res = mod_app.apply_event_mark(client, {"ids": ["1"]}, key="k1")
                self.assertTrue(apply_res["ok"])
                self.assertEqual(calls[-1], ("apply", {"apply": "Event.mark", "target": {"ids": ["1"]}}, "k1"))

                op_out = mod_app.call_text_length(client, {"text": "hello"})
                self.assertEqual(op_out, {"length": 5})
                self.assertEqual(calls[-1], ("operation", "textLength", {"text": "hello"}))

                # 2. Real import and principalId check for operations.aip
                spec_ops = importlib.util.spec_from_file_location("ops_gen", ops_out)
                self.assertIsNotNone(spec_ops and spec_ops.loader)
                mod_ops = importlib.util.module_from_spec(spec_ops)
                spec_ops.loader.exec_module(mod_ops)

                self.assertTrue(hasattr(mod_ops, "principalId"), "operations.aip with actor principal must generate principalId")
                self.assertTrue(hasattr(mod_ops, "LengthOperationInput"))
                owner_field = mod_ops.LengthOperationInput.__annotations__["owner"]
                self.assertEqual(owner_field, mod_ops.principalId)
                self.assertTrue(hasattr(mod_ops, "call_length"))
                op_res = mod_ops.call_length(client, {"text": "test", "owner": mod_ops.principalId("p1")})
                self.assertEqual(op_res, {"length": 4})
                self.assertEqual(calls[-1], ("operation", "length", {"text": "test", "owner": "p1"}))
            finally:
                if sys_path_entry in sys.path:
                    sys.path.remove(sys_path_entry)

            # 3. Static type check with mypy
            uv_path = shutil.which("uv")
            mypy_path = shutil.which("mypy")
            env = dict(sys.modules["os"].environ, PYTHONPATH=str(repo_root / "product" / "python"))
            if mypy_path:
                for gen_file in (app_out, ops_out):
                    mypy_run = subprocess.run(
                        [mypy_path, "--warn-return-any", "--follow-imports=silent", "--no-incremental", str(gen_file)],
                        capture_output=True,
                        text=True,
                        env=env,
                    )
                    self.assertEqual(mypy_run.returncode, 0, f"mypy typecheck failed for {gen_file}:\n{mypy_run.stdout}\n{mypy_run.stderr}")
            elif uv_path:
                for gen_file in (app_out, ops_out):
                    mypy_run = subprocess.run(
                        [uv_path, "run", "--no-project", "--with", "mypy==2.4.0", "mypy", "--warn-return-any", "--follow-imports=silent", "--no-incremental", str(gen_file)],
                        capture_output=True,
                        text=True,
                        env=env,
                    )
                    self.assertEqual(
                        mypy_run.returncode,
                        0,
                        f"mypy typecheck failed for {gen_file}:\n{mypy_run.stdout}\n{mypy_run.stderr}",
                    )
            else:
                self.fail("Python codegen verification requires mypy or uv; install the verification tools")


    def test_generated_operation_consumer_keeps_input_and_output_types(self):
        import shutil, subprocess, tempfile
        repo_root = Path(__file__).resolve().parent.parent.parent
        checker = shutil.which("mypy")
        if checker:
            command = [checker]
        elif shutil.which("uv"):
            command = ["uv", "run", "--no-project", "--with", "mypy==2.4.0", "mypy"]
        else:
            self.fail("Python codegen verification requires mypy or uv")
        with tempfile.TemporaryDirectory() as tmpdir:
            directory = Path(tmpdir)
            self._generate_sdk_binding(repo_root / "spikes/spike-v6-transport/tests/fixtures/operations.aip", directory / "binding.py")
            consumer = directory / "consumer.py"
            consumer.write_text('from aip_sdk import Client\nfrom binding import call_length, principalId\n'
                                'def use(client: Client) -> int:\n'
                                '    return call_length(client, {"text": "hello", "owner": principalId("1"), "optional": None})["length"]\n')
            env = dict(os.environ, MYPYPATH=os.pathsep.join([str(directory), str(repo_root / "product/python")]))
            args = command + ["--warn-return-any", "--follow-imports=silent", "--no-incremental", str(consumer)]
            good = subprocess.run(args, env=env, capture_output=True, text=True)
            self.assertEqual(good.returncode, 0, good.stdout + good.stderr)
            consumer.write_text(consumer.read_text().replace('-> int:', '-> str:').replace('"text": "hello"', '"text": 42'))
            bad = subprocess.run(args, env=env, capture_output=True, text=True)
            self.assertNotEqual(bad.returncode, 0)
            self.assertIn("[typeddict-item]", bad.stdout)
            self.assertIn("[return-value]", bad.stdout)


class PackageSmokeTest(unittest.TestCase):
    """Verifies that product/python package can be built, installed and imported in a clean venv
    outside the repository directory without leaving build artifacts in source tree."""

    def test_clean_venv_package_install_and_import_smoke(self):
        import shutil, subprocess, sys, tempfile, zipfile
        repo_root = Path(__file__).resolve().parent.parent.parent
        pkg_dir = repo_root / "product" / "python"
        # `python -m build product/python` leaves egg-info/build/dist in the source directory (they are git-ignored).
        # That residue is not what this test is about: copy the sources without it, and only fail on leaks the test itself causes.
        residue_names = ("*.egg-info", "build", "dist", "__pycache__")
        residue_before = sorted(path.name for pattern in residue_names for path in pkg_dir.glob(pattern))

        with tempfile.TemporaryDirectory() as tmpdir:
            # Build wheel from an isolated source copy so source tree remains untouched
            isolated_src = Path(tmpdir) / "pkg_src"
            shutil.copytree(pkg_dir, isolated_src, ignore=shutil.ignore_patterns(*residue_names))

            venv_dir = Path(tmpdir) / "venv"
            subprocess.run([sys.executable, "-m", "venv", str(venv_dir)], check=True, capture_output=True)
            venv_python = venv_dir / "bin" / "python"
            venv_pip = venv_dir / "bin" / "pip"
            if not venv_python.exists():
                venv_python = venv_dir / "Scripts" / "python.exe"
                venv_pip = venv_dir / "Scripts" / "pip.exe"

            dist_dir = Path(tmpdir) / "dist"
            dist_dir.mkdir()

            uv_path = shutil.which("uv")
            if uv_path:
                subprocess.run(
                    [uv_path, "build", "--wheel", "--out-dir", str(dist_dir), str(isolated_src)],
                    check=True,
                    capture_output=True,
                )
            else:
                wheel_proc = subprocess.run(
                    [sys.executable, "-m", "pip", "wheel", "--no-deps", "-w", str(dist_dir), str(isolated_src)],
                    capture_output=True,
                )
                if wheel_proc.returncode != 0:
                    self.skipTest(f"pip wheel unavailable: {wheel_proc.stderr.decode()}")

            wheels = list(dist_dir.glob("*.whl"))
            self.assertTrue(len(wheels) > 0, "Wheel should be built")
            wheel_file = wheels[0]

            # Verify py.typed marker is packaged in the wheel
            with zipfile.ZipFile(wheel_file) as zf:
                wheel_members = zf.namelist()
            self.assertTrue(
                any(m == "aip_sdk/py.typed" or m.endswith("/aip_sdk/py.typed") for m in wheel_members),
                f"py.typed marker must be present in wheel contents: {wheel_members}",
            )

            # The published wheel carries the license and the README as long description
            license_members = [m for m in wheel_members if m.endswith(".dist-info/licenses/LICENSE")]
            self.assertEqual(len(license_members), 1, f"LICENSE must be packaged in the wheel: {wheel_members}")
            metadata_member = next(m for m in wheel_members if m.endswith(".dist-info/METADATA"))
            with zipfile.ZipFile(wheel_file) as zf:
                metadata = zf.read(metadata_member).decode("utf-8")
            self.assertIn("aip_sdk/_read_ws.py", wheel_members)
            self.assertIn("aip_sdk/_event_ws.py", wheel_members)
            self.assertNotRegex(metadata, r"(?m)^Requires-Dist:", "default SDK remains dependency-free")
            self.assertIn("License-Expression: MIT", metadata)
            self.assertIn("Description-Content-Type: text/markdown", metadata)
            self.assertIn("# AIP Python SDK", metadata, "README must be the long description")
            distribution = re.search(r'^name = "([^"]+)"', (pkg_dir / "pyproject.toml").read_text(encoding="utf-8"), re.M).group(1)
            self.assertIn(f"Name: {distribution}", metadata)

            # Install wheel into clean venv without index access
            subprocess.run(
                [str(venv_pip), "install", "--no-index", str(wheel_file)],
                check=True,
                capture_output=True,
            )

            # Test import from outside repository directory
            outside_dir = Path(tmpdir) / "outside"
            outside_dir.mkdir()
            script = (
                "import aip_sdk, importlib.metadata as metadata\n"
                "assert hasattr(aip_sdk, 'connect')\nassert hasattr(aip_sdk, 'Client')\n"
                "assert hasattr(aip_sdk.Client, 'subscribe_read_websocket')\nassert hasattr(aip_sdk, 'ReadWebSocketAdapter')\n"
                "assert hasattr(aip_sdk, 'EventReconnectPolicy')\nassert hasattr(aip_sdk, 'EventResumeError')\n"
                "assert hasattr(aip_sdk.connect('https://example.invalid', None).events, 'consume_websocket')\n"
                f"assert metadata.version({distribution!r}) == aip_sdk.__version__, (metadata.version({distribution!r}), aip_sdk.__version__)\n"
                "assert aip_sdk.PROTOCOL.startswith('aip-protocol/'), aip_sdk.PROTOCOL\n"
                "print('smoke_ok', aip_sdk.__file__)"
            )
            result = subprocess.run(
                [str(venv_python), "-c", script],
                cwd=str(outside_dir),
                check=True,
                capture_output=True,
                text=True,
            )
            self.assertIn("smoke_ok", result.stdout)
            self.assertNotIn(str(repo_root / "product" / "python"), result.stdout)

        # Verify the test itself leaked no build or egg-info directories into the source tree
        residue_after = sorted(path.name for pattern in residue_names for path in pkg_dir.glob(pattern))
        self.assertEqual(residue_after, residue_before, "the package build must not add build, dist or egg-info to product/python")
