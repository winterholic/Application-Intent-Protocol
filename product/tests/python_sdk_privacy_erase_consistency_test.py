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


    def test_native_erase_receipt_corpus(self):
        import json
        from pathlib import Path
        rows = json.loads((Path(__file__).parent / "fixtures/erase-receipt-parity.json").read_text())
        for row in rows:
            request = {"id": 1, "actorId": 1, "state": row["state"], "createdAt": "2026-12-31 00:00:00+00", "completedAt": None,
                       "targets": [{"target": f"target_{i}", "state": state, "attempts": 1, "code": "WIRE.BAD_VALUE" if state == "FAILED" else None}
                                   for i, state in enumerate(row["targets"])], **row.get("patch", {})}
            for complete in (True, False):
                with self.subTest(row=row, complete=complete):
                    server = FakeServer()
                    path = "/privacy/erase" if complete else "/privacy/erase/status"
                    server.script(path, {"ok": True, "contractFingerprint": FP, "requestId": "erase-trace-1", "complete": row["complete"], "request": request})
                    c = connect("http://aip", "t1", FP, transport=server)
                    valid = row["valid"] if complete else row.get("statusValid", row["valid"])
                    invoke = (lambda: c.privacy.erase()["request"]) if complete else c.privacy.erase_status
                    if valid:
                        self.assertEqual(invoke(), request)
                    else:
                        with self.assertRaises(AipError) as ctx:
                            invoke()
                        self.assertEqual((ctx.exception.code, ctx.exception.request_id), ("CLIENT.PROTOCOL_ERROR", "erase-trace-1"))
