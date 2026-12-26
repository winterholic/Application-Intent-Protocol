"""Explicit injected query WebSocket adapter: standard-library tests only."""
import json
import os
import sys
import time
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "python"))
from aip_sdk import AipError, connect
from product.tests.python_sdk_read_sse_test import FP, QUERY, ROWS, CHANGED, Server, valid

ORIGIN = "https://fixture.invalid"
ACK = '{"type":"authenticated"}'


def frame(kind, rows, digest="b"*64):
    return json.dumps({"type":"event","cursor":digest,"payload":{"type":kind,"rows":rows}})


class Adapter:
    def __init__(self, url, replies):
        self.url = url
        self.replies = list(replies)
        self.sent = []
        self.closed = False
        self.waits = []

    def send(self, text, *, timeout):
        self.waits.append(timeout)
        self.sent.append(json.loads(text))

    def receive(self, *, timeout):
        self.waits.append(timeout)
        item = self.replies.pop(0)
        if isinstance(item, Exception):
            raise item
        if callable(item):
            return item()
        return item

    def close(self):
        self.closed = True


class Factory:
    def __init__(self, *streams, changed_url=False):
        self.streams = list(streams)
        self.calls = []
        self.sockets = []
        self.changed_url = changed_url

    def __call__(self, url, origin, timeout, max_frame_bytes):
        self.calls.append((url, origin, timeout, max_frame_bytes))
        adapter = Adapter(url + "/unexpected" if self.changed_url else url, self.streams.pop(0))
        self.sockets.append(adapter)
        return adapter


def sub(client, factory, query=QUERY, validate_rows=valid, cancelled=None):
    return client.subscribe_read_websocket(query, origin=ORIGIN, socket_factory=factory,
                                          validate_rows=validate_rows, cancelled=cancelled)


class QueryWsTests(unittest.TestCase):
    def code(self, iterator, expected):
        with self.assertRaises(AipError) as error:
            next(iterator)
        self.assertEqual(error.exception.code, expected)
        return error.exception

    def test_first_auth_exact_query_fresh_reopen(self):
        factory = Factory([ACK, frame("snapshot", ROWS), frame("changed", CHANGED, "c"*64), None],
                          [ACK, frame("snapshot", CHANGED), None])
        server = Server([])
        with server.open() as url:
            client = connect(url, "fixture-token", FP)
            mutable = json.loads(json.dumps(QUERY))
            stream = sub(client, factory, mutable)
            mutable["select"].append("extra")
            self.assertEqual(list(stream), [{"type":"snapshot","rows":ROWS},{"type":"changed","rows":CHANGED}])
            self.assertEqual(list(sub(client,factory)), [{"type":"snapshot","rows":CHANGED}])
            self.assertEqual(client.pending(), [])
        for args, socket in zip(factory.calls, factory.sockets):
            self.assertEqual(args[:2], (url.replace("http:", "ws:", 1)+"/events/socket", ORIGIN))
            self.assertEqual(args[3], 256*1024)
            self.assertGreater(args[2], 0)
            self.assertLessEqual(args[2],5)
            self.assertEqual(socket.sent,[{"type":"auth","token":"fixture-token"},
                                         {"type":"subscribe","query":QUERY,"contractFingerprint":FP}])
            self.assertTrue(socket.closed)
            self.assertTrue(all(0 < t <= 30 for t in socket.waits))

    def test_refusal_before_or_after_auth(self):
        for code in ("WIRE.UNAUTHENTICATED","WIRE.TOKEN_EXPIRED","WIRE.CONTRACT_MISMATCH","WIRE.DEPLOYMENT_CHANGED","WIRE.FILTER_NOT_ALLOWED"):
            error = json.dumps({"type":"error","code":code})
            factory=Factory([error], [ACK,frame("snapshot",ROWS),error])
            with Server([]).open() as url:
                client=connect(url,"old",FP)
                self.code(sub(client,factory),code)
                stream=sub(client,factory)
                self.assertEqual(next(stream)["rows"],ROWS)
                self.code(stream,code)
            self.assertTrue(all(s.closed for s in factory.sockets))

    def test_protocol_frames_and_bounds(self):
        for replies in ([None],[frame("snapshot",ROWS)],[ACK,None],[ACK,frame("changed",ROWS)],
                        [ACK,frame("snapshot",ROWS,"bad")],[ACK,frame("snapshot",[{"id":1,"body":"x"}])],
                        [ACK,'{"type":"event","cursor":"'+("b"*64)+'","payload":{"type":"snapshot","rows":[{"id":NaN}]}}'],
                        [ACK,'{"type":"event","cursor":"'+("b"*64)+'","payload":{"type":"snapshot","rows":[{"id":"\\ud800"}]}}'],
                        [ACK,b"binary"],[ACK,"x"*(256*1024+1)]):
            factory=Factory(replies)
            with Server([]).open() as url:
                self.code(sub(connect(url,"old",FP),factory),"CLIENT.PROTOCOL_ERROR")
            self.assertTrue(factory.sockets[0].closed)
        repeated=Factory([ACK,frame("snapshot",ROWS),frame("changed",CHANGED)])
        with Server([]).open() as url:
            stream=sub(connect(url,"old",FP),repeated)
            next(stream)
            self.code(stream,"CLIENT.PROTOCOL_ERROR")

    def test_url_origin_options_and_size_refused_before_network(self):
        for base, origin, token, query in [
            ("http://remote.invalid", ORIGIN, "old", QUERY),
            ("https://aip.invalid?token=x",ORIGIN,"old",QUERY),
            ("https://aip.invalid","https://bad.invalid/path","old",QUERY),
            ("https://aip.invalid","https://bad.invalid\\evil","old",QUERY),
            ("https://aip.invalid",ORIGIN,"bad token",QUERY),
            ("https://aip.invalid",ORIGIN,None,QUERY),
            ("https://aip.invalid",ORIGIN,"old",dict(QUERY,filter=[{"field":"body","op":"eq","value":"x"*16384}])),
        ]:
            with self.subTest(base=base,origin=origin):
                client=connect(base,token,FP)
                factory=Factory([])
                with self.assertRaises(AipError):
                    client.subscribe_read_websocket(query, origin=origin,socket_factory=factory,validate_rows=valid)
                self.assertEqual(factory.calls,[])
        with Server([]).open() as url:
            wrong=Factory([ACK],changed_url=True)
            self.code(sub(connect(url,"old",FP),wrong),"CLIENT.PROTOCOL_ERROR")
            self.assertTrue(wrong.sockets[0].closed)
            self.assertEqual(wrong.sockets[0].sent,[])

    def test_timeout_is_bounded_before_network(self):
        from threading import TIMEOUT_MAX
        server = Server([])
        factory = Factory([ACK, frame("snapshot", ROWS), None], [ACK, frame("snapshot", ROWS), None])
        with server.open() as url:
            for timeout in (None, float("inf"), float("-inf"), float("nan"), -1, 0, "bad", True, False, 10**100, 1e300, TIMEOUT_MAX + 1):
                with self.subTest(timeout=timeout):
                    with self.assertRaises(AipError) as error:
                        sub(connect(url, "old", FP, timeout=timeout), factory)
                    self.assertEqual(error.exception.code, "WIRE.BAD_VALUE")
                    self.assertEqual(server.calls, [])
                    self.assertEqual(factory.calls, [])
            for timeout in (1, 0.25):
                with self.subTest(timeout=timeout):
                    stream = sub(connect(url, "old", FP, timeout=timeout), factory)
                    self.assertEqual(list(stream), [{"type": "snapshot", "rows": ROWS}])
        self.assertEqual([p for p, _, _ in server.calls], ["/session"] * 4)
        self.assertEqual(len(factory.calls), 2)
        self.assertTrue(all(socket.closed for socket in factory.sockets))
        self.assertTrue(all(0 < wait <= limit for socket, limit in zip(factory.sockets, (1, 0.25)) for wait in socket.waits))

    def test_scope_and_cooperative_cancel(self):
        factory=Factory([ACK,frame("snapshot",ROWS),frame("changed",CHANGED,"c"*64)],
                        [ACK,frame("snapshot",CHANGED)])
        with Server([]).open() as url:
            client=connect(url,"old",FP)
            dormant=sub(client,factory)
            active=sub(client,factory)
            next(active)
            client.replace_session("new")
            self.code(dormant,"CLIENT.SCOPE_CHANGED")
            self.code(active,"CLIENT.SCOPE_CHANGED")
            self.assertTrue(factory.sockets[0].closed)
            cancelled=[False]
            fresh=sub(client,factory,cancelled=lambda:cancelled[0])
            next(fresh)
            self.assertEqual(factory.sockets[1].sent[0],{"type":"auth","token":"new"})
            cancelled[0]=True
            self.assertEqual(list(fresh),[])
            self.assertTrue(factory.sockets[1].closed)

    def test_timeout_and_network_classification(self):
        factory=Factory([TimeoutError()], [ACK,OSError("socket reset")])
        with Server([]).open() as url:
            client=connect(url,"old",FP)
            self.code(sub(client,factory),"CLIENT.AUTH_TIMEOUT")
            self.code(sub(client,factory),"CLIENT.NETWORK_ERROR")
        self.assertTrue(all(s.closed for s in factory.sockets))

    def test_scope_change_in_receive_drops_frame_and_cancel_before_network(self):
        factory=Factory([ACK,frame("snapshot",ROWS)])
        server=Server([])
        with server.open() as url:
            client=connect(url,"old",FP)
            dormant=sub(client,factory,cancelled=lambda:True)
            self.assertEqual(list(dormant),[])
            self.assertEqual(server.calls,[])
            stream=sub(client,factory)
            self.assertEqual(next(stream)["rows"],ROWS)
            def change_session():
                client.replace_session("renewed")
                return frame("changed",CHANGED,"c"*64)
            factory.sockets[0].replies.append(change_session)
            self.code(stream,"CLIENT.SCOPE_CHANGED")
            self.assertTrue(factory.sockets[0].closed)

    def test_default_dependency_free_and_validator_copy(self):
        factory=Factory([ACK,frame("snapshot",ROWS),None])
        with Server([]).open() as url:
            client=connect(url,"old",FP)
            for invalid in (connect(url,"old"),connect(url,"old",FP,transport=lambda *_:self.fail("sent"))):
                with self.assertRaises(AipError):sub(invalid,factory)
            def validator(q,rows):
                result=valid(q,rows)
                q.clear();rows.clear()
                return result
            self.assertEqual(list(sub(client,factory,validate_rows=validator)),[{"type":"snapshot","rows":ROWS}])
        self.assertTrue(factory.sockets[0].closed)


if __name__=="__main__": unittest.main()
