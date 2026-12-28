"""Portable regression tests for the actual Python job fixture functions.

Capability doubles and intercepted process exits are not live journal evidence.
"""
import asyncio
import base64
import copy
import unittest
from types import SimpleNamespace
from unittest.mock import patch

from data import collectWindow, normalizeDocument


class FixtureRecoveryTest(unittest.TestCase):
    def test_collection_reconstructs_effect_after_intervening_progress(self):
        async def run():
            calls = []
            row = {"id": 21, "cursor": 0, "collected": 0, "version": 0}

            async def read(_query):
                return {"rows": [row.copy()]}

            async def apply(*args, **kwargs):
                calls.append(copy.deepcopy((args, kwargs)))
                if len(calls) == 1:
                    row.update(cursor=20, collected=20, version=1)
                else:
                    self.assertEqual(calls[-1], calls[0])
                return {"changed": [21]}

            ctx = SimpleNamespace(data=SimpleNamespace(read=read, apply=apply))
            request = {"checkpoint": 21, "version": 0, "cursor": 20, "collected": 20}
            crash = RuntimeError("simulated worker exit")
            with patch("os._exit", side_effect=crash) as exit_process:
                with self.assertRaises(RuntimeError) as rejected:
                    await collectWindow(request, ctx)
                self.assertIs(rejected.exception, crash)
                exit_process.assert_called_once_with(1)
                row.update(cursor=40, collected=35, version=2)
                result = await collectWindow(request, ctx)
                self.assertEqual(exit_process.call_count, 1)
            self.assertEqual(result, {"changed": 1, "cursor": 20, "collected": 20, "version": 1})
            self.assertEqual(len(calls), 2)
            self.assertEqual(row, {"id": 21, "cursor": 40, "collected": 35, "version": 2})

        asyncio.run(run())

    def test_fresh_backward_collection_rejects_before_effect(self):
        async def run():
            async def read(_query):
                return {"rows": [{"id": 21, "cursor": 20, "collected": 20, "version": 1}]}

            async def apply(*_args, **_kwargs):
                self.fail("invalid collection must not apply an effect")

            ctx = SimpleNamespace(
                data=SimpleNamespace(read=read, apply=apply),
                reject=lambda code, _message: ValueError(code),
            )
            for cursor, collected in [(10, 20), (40, 10)]:
                with self.assertRaisesRegex(ValueError, "^BAD_WINDOW$"):
                    await collectWindow({"checkpoint": 21, "version": 1, "cursor": cursor, "collected": collected}, ctx)

        asyncio.run(run())

    def test_document_retry_reconstructs_utf8_bytes_and_effect_keys(self):
        async def run():
            calls = []

            async def put(*args):
                calls.append(copy.deepcopy(args))
                return {"id": "file-1"}

            async def publish(*args):
                calls.append(copy.deepcopy(args))
                return {"cursor": "1"}

            ctx = SimpleNamespace(job={"attempt": 1}, files=SimpleNamespace(put=put), events=SimpleNamespace(publish=publish))
            request = {"text": "한글\r\n😀\r끝"}
            expected = "한글\n😀\n끝".encode("utf-8")
            crash = RuntimeError("simulated worker exit")
            with patch("os._exit", side_effect=crash) as exit_process:
                with self.assertRaises(RuntimeError) as rejected:
                    await normalizeDocument(request, ctx)
                self.assertIs(rejected.exception, crash)
                exit_process.assert_called_once_with(1)
                ctx.job["attempt"] = 2
                result = await normalizeDocument(request, ctx)
                self.assertEqual(exit_process.call_count, 1)
            self.assertEqual(result, {"fileId": "file-1", "cursor": "1", "bytes": len(expected)})
            self.assertEqual(calls[:2], [
                ("documents", {"name": "normalized.txt", "mediaType": "text/plain", "base64": base64.b64encode(expected).decode("ascii")}, "document-v1"),
                ("documentReady", "ready-v1", {"fileId": "file-1", "bytes": len(expected)}),
            ])
            self.assertEqual(calls[2:], calls[:2])

        asyncio.run(run())

    def test_failed_file_capability_never_publishes(self):
        async def run():
            failure = RuntimeError("file failed")

            async def put(*_args):
                raise failure

            async def publish(*_args):
                self.fail("file failure must stop publication")

            ctx = SimpleNamespace(job={"attempt": 1}, files=SimpleNamespace(put=put), events=SimpleNamespace(publish=publish))
            with self.assertRaises(RuntimeError) as rejected:
                await normalizeDocument({"text": "x"}, ctx)
            self.assertIs(rejected.exception, failure)

        asyncio.run(run())

    def test_document_event_ack_loss_replays_identical_effects(self):
        async def run():
            lost = RuntimeError("event acknowledgement lost")
            calls = []

            async def put(*args):
                calls.append(copy.deepcopy(args))
                return {"id": "file-1"}

            async def publish(*args):
                calls.append(copy.deepcopy(args))
                if ctx.job["attempt"] == 1:
                    raise lost
                return {"cursor": "event-1"}

            ctx = SimpleNamespace(job={"attempt": 1}, files=SimpleNamespace(put=put), events=SimpleNamespace(publish=publish))
            request = {"text": "한\r\n😀"}
            with self.assertRaises(RuntimeError) as rejected:
                await normalizeDocument(request, ctx)
            self.assertIs(rejected.exception, lost)
            ctx.job["attempt"] = 2
            self.assertEqual(await normalizeDocument(request, ctx), {"fileId": "file-1", "cursor": "event-1", "bytes": 8})
            self.assertEqual(calls[2:], calls[:2])

        asyncio.run(run())

    def test_resumed_document_propagates_permission_refusal(self):
        async def run():
            denied = RuntimeError("WIRE.ACCESS_DENIED")
            puts = []

            async def put(*args):
                puts.append(args)
                raise denied

            async def publish(*_args):
                self.fail("refused file cannot produce event")

            ctx = SimpleNamespace(job={"attempt": 2}, files=SimpleNamespace(put=put), events=SimpleNamespace(publish=publish))
            with self.assertRaises(RuntimeError) as rejected:
                await normalizeDocument({"text": "x"}, ctx)
            self.assertIs(rejected.exception, denied)
            self.assertEqual(len(puts), 1)

        asyncio.run(run())

    def test_hidden_or_stale_checkpoint_cannot_report_completion(self):
        async def run():
            request = {"checkpoint": 21, "version": 0, "cursor": 20, "collected": 20}
            for rows, code in (([], "WIRE.MISSING_TARGET"), ([{"id": 21, "cursor": 40, "collected": 35, "version": 2}], "WIRE.CONFLICT")):
                failure = RuntimeError(code)
                calls = []

                async def read(_query):
                    return {"rows": rows}

                async def apply(*args, **kwargs):
                    calls.append((args, kwargs))
                    raise failure

                ctx = SimpleNamespace(data=SimpleNamespace(read=read, apply=apply))
                with self.assertRaises(RuntimeError) as rejected:
                    await collectWindow(request, ctx)
                self.assertIs(rejected.exception, failure)
                self.assertEqual(calls, [(("CollectionCursor", "advance", [21], "advance-window"),
                                          {"values": {"cursor": 20, "collected": 20}, "expect": {"version": 0}})])

        asyncio.run(run())

    def test_declared_size_plain_text_normalization_preserves_exact_unicode_bytes(self):
        async def run():
            # Valid declared Text(1..4096) only; capability doubles do not
            # exercise ingress validation, managed storage or worker isolation.
            cases = [
                ("x", "x"),
                ("\r", "\n"),
                ("\n", "\n"),
                ("\r\n\r\r\n", "\n\n\n"),
                ("가\r\n😀\re\u0301\u2028끝", "가\n😀\ne\u0301\u2028끝"),
                ("x" * 4096, "x" * 4096),
                ("😀" * 4096, "😀" * 4096),
                ("\r\n" * 2048, "\n" * 2048),
                ("가😀\r\n" * 1024, "가😀\n" * 1024),
            ]
            for text, expected in cases:
                self.assertTrue(1 <= len(text) <= 4096)
                data = expected.encode("utf-8")
                calls = []

                async def put(*args):
                    calls.append(copy.deepcopy(args))
                    return {"id": "fixture-file"}

                async def publish(*args):
                    calls.append(copy.deepcopy(args))
                    return {"cursor": "fixture-cursor"}

                ctx = SimpleNamespace(job={"attempt": 2}, files=SimpleNamespace(put=put), events=SimpleNamespace(publish=publish))
                self.assertEqual(await normalizeDocument({"text": text}, ctx),
                                 {"fileId": "fixture-file", "cursor": "fixture-cursor", "bytes": len(data)})
                self.assertEqual(calls, [
                    ("documents", {"name": "normalized.txt", "mediaType": "text/plain",
                                   "base64": base64.b64encode(data).decode("ascii")}, "document-v1"),
                    ("documentReady", "ready-v1", {"fileId": "fixture-file", "bytes": len(data)}),
                ])

        asyncio.run(run())
