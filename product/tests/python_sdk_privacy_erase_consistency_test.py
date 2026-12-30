import unittest
from aip_sdk import AipError, connect
from python_sdk_test import FP, FakeServer

def target(state):
    return {"target":"synthetic","state":state,"attempts":1,"code":None if state=="DONE" else "WIRE.BAD_VALUE"}

def erase(complete,state,targets):
    server=FakeServer()
    server.script("/privacy/erase", {"ok":True,"contractFingerprint":FP,"complete":complete,"request":{"id":1,"actorId":1,"state":state,"createdAt":"2026-01-01T00:00:00Z","completedAt":None,"targets":targets}})
    return connect("http://aip","t1",FP,transport=server).privacy.erase()

class EraseConsistencyTest(unittest.TestCase):
    def test_contradiction(self):
        for state in ("FAILED","DONE"):
            with self.subTest(state=state):
                with self.assertRaises(AipError) as ctx:
                    erase(True,state,[target("FAILED")])
                self.assertEqual(ctx.exception.code,"CLIENT.PROTOCOL_ERROR")
    def test_coherent(self):
        self.assertIs(erase(True,"DONE",[target("DONE")])["complete"],True)
        self.assertIs(erase(False,"FAILED",[target("FAILED")])["complete"],False)
