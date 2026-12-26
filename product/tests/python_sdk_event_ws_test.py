"""Explicit synchronous event WebSocket reconnect; standard-library fixture."""
import json
import os
import ssl
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "python"))
from aip_sdk import AipError, EventReconnectPolicy, EventResumeError, connect
from product.tests.python_sdk_read_ws_test import ACK, ORIGIN, Factory
from product.tests.python_sdk_read_sse_test import FP, Server

POLICY = EventReconnectPolicy(2, 50, 100)

def event(cursor):
    return json.dumps({"type":"event","cursor":cursor,"payload":{"cursor":cursor}})

def refused(code):
    return json.dumps({"type":"error","code":code})

def consume(client, factory, callback=lambda _:None, policy=POLICY, after="41", cancelled=None):
    return client.events.consume_websocket("notifications", after, origin=ORIGIN, socket_factory=factory,
                                           on_event=callback, reconnect=policy, cancelled=cancelled)

class EventWsTests(unittest.TestCase):
    def terminal(self, code, cursor, call):
        with self.assertRaises(EventResumeError) as caught:
            call()
        self.assertEqual((caught.exception.code, caught.exception.last_cursor), (code,cursor))
        return caught.exception

    def test_reconnect_committed_cursor_and_total_budget(self):
        factory=Factory([ACK,event("42"),OSError("lost")],[ACK,event("43"),None],[ACK,OSError("lost")])
        received=[]
        with Server([]).open() as url:
            client=connect(url,"fixture-token",FP)
            self.terminal("CLIENT.NETWORK_ERROR","43",lambda:consume(client,factory,received.append))
            self.assertEqual(client.pending(),[])
        self.assertEqual(received,[{"cursor":i,"payload":{"cursor":i}} for i in ("42","43")])
        self.assertEqual(len(factory.calls),3)
        for i,socket in enumerate(factory.sockets):
            self.assertTrue(socket.closed)
            self.assertEqual(socket.sent,[{"type":"auth","token":"fixture-token"},
                {"type":"subscribe","stream":"notifications","after":str(41+i),"contractFingerprint":FP}])
            self.assertTrue(all(0 < t <= 30 for t in socket.waits))
            self.assertEqual(factory.calls[i][:2],(url.replace("http:","ws:",1)+"/events/socket",ORIGIN))
            self.assertEqual(factory.calls[i][3],256*1024)

    def test_terminal_auth_retention_and_contract_never_fallback(self):
        codes=("WIRE.CURSOR_EXPIRED","WIRE.FORBIDDEN","WIRE.UNAUTHENTICATED","WIRE.TOKEN_EXPIRED",
               "WIRE.CONTRACT_MISMATCH","WIRE.DEPLOYMENT_CHANGED","CLIENT.PROTOCOL_ERROR")
        for code in codes:
            factory=Factory([ACK,event("42"),refused(code)])
            with Server([]).open() as url:
                self.terminal(code,"42",lambda:consume(connect(url,"fixture-token",FP),factory))
            self.assertEqual(len(factory.calls),1)
            self.assertTrue(factory.sockets[0].closed)

    def test_duplicate_or_gap_rejected_after_reconnect(self):
        for cursor in ("42","44","042","9223372036854775808","b"*64):
            factory=Factory([ACK,event("42"),None],[ACK,event(cursor)])
            received=[]
            with Server([]).open() as url:
                self.terminal("CLIENT.PROTOCOL_ERROR","42",lambda:consume(connect(url,"fixture-token",FP),factory,received.append))
            self.assertEqual([x["cursor"] for x in received],["42"])
        self.assertTrue(all(s.closed for s in factory.sockets))

    def test_uncertain_callback_never_retried_and_coro_refused(self):
        effects=[]
        def broken(item):
            effects.append(item)
            raise OSError("effect might have committed")
        async def coroutine(item):
            self.fail("async callback must not be executed")
        for callback in (broken, coroutine):
            factory=Factory([ACK,event("42")])
            with Server([]).open() as url:
                self.terminal("CLIENT.CONSUMER_ERROR","41",lambda:consume(connect(url,"fixture-token",FP),factory,callback))
            self.assertEqual(len(factory.calls),1)
            self.assertTrue(factory.sockets[0].closed)
        self.assertEqual(len(effects),1)

    def test_transient_typed_error_and_cancel_during_backoff(self):
        cancelled=[False]
        def finish():
            cancelled[0]=True
            raise OSError("lost")
        factory=Factory([ACK,refused("WIRE.DB_UNAVAILABLE")],[ACK,event("42"),finish])
        with Server([]).open() as url:
            checkpoint=consume(connect(url,"fixture-token",FP),factory,cancelled=lambda:cancelled[0])
        self.assertEqual(checkpoint,"42")
        self.assertEqual(len(factory.calls),2)
        self.assertTrue(all(s.closed for s in factory.sockets))

    def test_scope_changed_during_callback_or_receive_no_reconnect(self):
        for during_callback in (True,False):
            factory=Factory([ACK])
            with Server([]).open() as url:
                client=connect(url,"old",FP)
                def renew():
                    client.replace_session("new")
                    return event("43")
                def callback(_):
                    if during_callback: renew()
                # Factory first connection installs the scripted replies.
                original=factory.__call__
                def make(*args):
                    adapter=original(*args)
                    adapter.replies.extend([event("42")] if during_callback else [event("42"),renew])
                    return adapter
                self.terminal("CLIENT.SCOPE_CHANGED","41" if during_callback else "42",lambda:consume(client,make,callback))
            self.assertEqual(len(factory.calls),1)
            self.assertTrue(factory.sockets[0].closed)

    def test_invalid_options_unknown_and_auth_fail_closed(self):
        factory=Factory([ACK])
        with Server([]).open() as url:
            client=connect(url,"fixture-token",FP)
            for policy in (EventReconnectPolicy(0,50,100),EventReconnectPolicy(6,50,100),
                           EventReconnectPolicy(1,0,100),EventReconnectPolicy(True,50,100),
                           EventReconnectPolicy(1,50,5001)):
                with self.assertRaises(AipError):consume(client,factory,policy=policy)
            with self.assertRaises(AipError):consume(client,factory,after="a"*64)
            self.assertEqual(factory.calls,[])
            for reply,code in ((TimeoutError(),"CLIENT.AUTH_TIMEOUT"),(None,"CLIENT.PROTOCOL_ERROR"),
                               (ValueError("unknown"),"CLIENT.PROTOCOL_ERROR"),(ssl.SSLError("TLS refused"),"CLIENT.PROTOCOL_ERROR"),(AipError("WIRE.FORBIDDEN"),"WIRE.FORBIDDEN")):
                failing=Factory([reply])
                self.terminal(code,"41",lambda:consume(client,failing))
                self.assertEqual(len(failing.calls),1)
            changed=Factory([ACK],changed_url=True)
            self.terminal("CLIENT.PROTOCOL_ERROR","41",lambda:consume(client,changed))
            self.assertEqual(changed.sockets[0].sent,[])

    def test_timeout_is_bounded_before_network(self):
        from threading import TIMEOUT_MAX
        server = Server([])
        rejected = refused("WIRE.CURSOR_EXPIRED")
        factory = Factory([ACK, event("42"), rejected], [ACK, event("42"), rejected])
        with server.open() as url:
            for timeout in (None, float("inf"), float("-inf"), float("nan"), -1, 0, "bad", True, False, 10**100, 1e300, TIMEOUT_MAX + 1):
                with self.subTest(timeout=timeout):
                    with self.assertRaises(AipError) as error:
                        consume(connect(url, "old", FP, timeout=timeout), factory)
                    self.assertEqual(error.exception.code, "WIRE.BAD_VALUE")
                    self.assertEqual(server.calls, [])
                    self.assertEqual(factory.calls, [])
            for timeout in (1, 0.25):
                with self.subTest(timeout=timeout):
                    received = []
                    self.terminal("WIRE.CURSOR_EXPIRED", "42", lambda: consume(
                        connect(url, "old", FP, timeout=timeout), factory, received.append))
                    self.assertEqual(received, [{"cursor": "42", "payload": {"cursor": "42"}}])
        self.assertEqual([p for p, _, _ in server.calls], ["/session"] * 4)
        self.assertEqual(len(factory.calls), 2)
        self.assertTrue(all(socket.closed for socket in factory.sockets))
        self.assertTrue(all(0 < wait <= limit for socket, limit in zip(factory.sockets, (1, 0.25)) for wait in socket.waits))

    def test_fresh_actor_bound_and_initial_lifetime_never_extended(self):
        with Server([]).open() as url:
            client=connect(url,"fixture-token",FP)
            client.session() # establish cached actor in real HTTP fixture
            factory=Factory([ACK,event("42"),None])
            original=client._post
            def drift(*args,**kwargs):
                result=original(*args,**kwargs)
                if len(factory.calls):result["principal"]={"actorId":"2"}
                return result
            with patch.object(client,"_post",side_effect=drift):
                self.terminal("WIRE.UNAUTHENTICATED","42",lambda:consume(client,factory))
            self.assertEqual(len(factory.calls),1)
            client=connect(url,"fixture-token",FP)
            client.session()
            factory=Factory([ACK,event("42"),None],[ACK,TimeoutError()])
            original=client._post
            def bounded(*args,**kwargs):
                result=original(*args,**kwargs)
                result["remainingMs"]=30_000 if len(factory.calls) else 80
                return result
            with patch.object(client,"_post",side_effect=bounded):
                self.terminal("WIRE.TOKEN_EXPIRED","42",lambda:consume(client,factory,policy=EventReconnectPolicy(2,100,100)))
            self.assertEqual(len(factory.calls),1)

    def test_binary_nonfinite_and_oversize_refused(self):
        for message in (b"binary","x"*(256*1024+1),'{"type":"event","cursor":"42","payload":1e999}',
                        '{"type":"event","cursor":"42","payload":"\\ud800"}'):
            factory=Factory([ACK,message])
            with Server([]).open() as url:
                self.terminal("CLIENT.PROTOCOL_ERROR","41",lambda:consume(connect(url,"fixture-token",FP),factory))
            self.assertEqual(len(factory.calls),1)

    def test_dropped_session_check_is_transient_and_bounded_like_a_dropped_socket(self):
        # The default urllib transport raises URLError/RemoteDisconnected (OSError) for a refused or reset session check. That is
        # network loss: retried within the budget, then a typed terminal error with the checkpoint, never a raw OSError.
        import http.client
        for error in (http.client.RemoteDisconnected("closed"), ConnectionRefusedError("refused")):
            factory=Factory()
            with Server([]).open() as url:
                client=connect(url,"fixture-token",FP)
                client._ensure_principal()
                calls=[]
                def post(*args,**kwargs):
                    calls.append(args[0])
                    raise error
                with patch.object(client,"_post",side_effect=post):
                    self.terminal("CLIENT.NETWORK_ERROR","41",lambda:consume(client,factory))
            self.assertEqual(calls,["/session"]*(POLICY.max_reconnects+1))
            self.assertEqual(factory.calls,[])

if __name__=="__main__":unittest.main()
