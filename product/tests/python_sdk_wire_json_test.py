"""Shared HTTP / SSE / WebSocket response parsing contract (no server required)."""
import os
import sys
import unittest
sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "python"))
from aip_sdk import AipError, connect, _parse_wire_json, _valid_json
from aip_sdk._read_sse import _parse_json

class ResponseJsonContractTest(unittest.TestCase):
    def test_valid_objects(self):
        for raw, expected in (
            ('{"ok":true,"rows":[{"id":"1"},{"id":"2"}]}', {"ok":True,"rows":[{"id":"1"},{"id":"2"}]}),
            ('{"a":{"id":1},"b":{"id":2}}', {"a":{"id":1},"b":{"id":2}}),
            ('{"text":"\\"x\\":1, { } [ ]","escaped\\u006bey":1}', {"text":'"x":1, { } [ ]',"escapedkey":1}),
            ('{"__proto__":{"own":1},"constructor":2}', {"__proto__":{"own":1},"constructor":2}),
            ('{"unicode":"\\ud83d\\ude00","number":1e20}', {"unicode":"😀","number":1e20}),
        ):
            with self.subTest(raw=raw):
                self.assertEqual(_parse_json(raw, None), expected)
                self.assertEqual(_parse_wire_json(raw), expected)

    def test_ambiguous_or_invalid_frames(self):
        for raw in (
            '{"ok":false,"ok":true}', '{"ok":true,"rows":[{"id":1,"id":2}]}',
            '{"id":1,"\\u0069d":2}', '{"nested":{"a":1,"\\u0061":2}}',
            '{"type":"error","type":"authenticated"}', '{"seq":1,"seq":2,"chunk":{}}',
            '{"cursor":"1","cursor":"2","payload":{}}', '{"__proto__":1,"__proto__":2}',
            '{"x":1e999}', '{"x":"\\ud800"}', '{"\\ud800":1}', '{"a":1,}', '{} trailing',
        ):
            with self.subTest(raw=raw):
                with self.assertRaises(AipError) as caught:
                    _parse_json(raw, "req-fixture")
                self.assertEqual(caught.exception.code, "CLIENT.PROTOCOL_ERROR")
                self.assertEqual(caught.exception.request_id, "req-fixture")

    def test_http_public_client_refuses_ambiguous_session_receipt(self):
        requests = []
        def transport(url, headers, body, timeout):
            requests.append(url)
            return (b'{"ok":false,"ok":true,"principal":{"actorId":"1"},"remainingMs":60000}',
                    {"x-request-id":"req-fixture"})
        client = connect("https://fixture.invalid", "token", "a"*64, transport=transport)
        with self.assertRaises(AipError) as caught:
            client.session()
        self.assertEqual(caught.exception.code, "CLIENT.PROTOCOL_ERROR")
        self.assertEqual(caught.exception.request_id, "req-fixture")
        self.assertEqual(requests, ["https://fixture.invalid/session"])

    def test_large_text_does_not_create_fake_members(self):
        import json
        value = {"text": ('\\"a": [1] {2} ' * 20000), "other":1}
        self.assertEqual(_parse_json(json.dumps(value), None), value)

if __name__ == "__main__":
    unittest.main()
