import unittest,json,sqlite3
from pathlib import Path
from concurrent.futures import ThreadPoolExecutor
from threading import Barrier
import fastapi,starlette,pydantic,httpx
from fastapi.testclient import TestClient
from fastapi_orders import make_baseline
from contract import CASES,IDS,run,seed,order,line,take,digest

def request(client,c):
    headers={}
    if c["actor"] is not None:headers["Authorization"]="Bearer fixture:"+c["actor"]
    if "key" in c:headers["Idempotency-Key"]=c["key"]
    kw={"json":c["json"]} if "json" in c else {}
    r=client.request(c["method"],c["path"],headers=headers,**kw)
    return r.status_code,r.json()
class OrdersTest(unittest.TestCase):
    def test_contract(self):
        self.assertEqual(json.loads(Path(__file__).with_name("cases.json").read_text())["cases"],CASES)
        app,oracle,close=make_baseline()
        try:
            with TestClient(app) as c:self.assertEqual(run(lambda r:request(c,r),oracle),IDS)
        finally:close()
    def test_concurrent_arrivals_both_operation_orders(self):
        # Separate fresh fixture per A7 operation order; DB writes serialized by explicit RLock.
        for id,first in ((5,False),(6,True)):
            app,oracle,close=make_baseline()
            try:
                barrier=Barrier(6)
                def buyer(i):
                    actor="olga" if i%2==0 else "pavel";uid=1 if i%2==0 else 2
                    ops=[order(uid,20),line(id,2,10)]
                    # created references are created-effect indices, not operation offsets.
                    ops=([take(id,2)]+ops) if first else (ops+[take(id,2)])
                    case=dict(actor=actor,key=f"burst-{id}-{i}",method="POST",path="/bundle",json={"atomic":ops})
                    with TestClient(app) as c:
                        barrier.wait(timeout=10)
                        return case,uid,request(c,case)
                with ThreadPoolExecutor(max_workers=6) as pool:results=list(pool.map(buyer,range(6)))
                success=[x for x in results if x[2][0]==200];failed=[x for x in results if x[2][0]!=200]
                self.assertEqual(len(success),2);self.assertEqual(len(failed),4)
                self.assertEqual([x[2] for x in failed],[(409,{"detail":{"code":"INVALID_STATE"}})]*4)
                state=oracle();expected=seed();expected["products"][id-1]["stock"]=0
                for c,uid,(_,body) in success:
                    self.assertEqual([x["resource"] for x in body["created"]],["Order","OrderLine"])
                    self.assertFalse(body["replayed"])
                    oid,lid=[x["id"] for x in body["created"]]
                    expected["orders"].append(dict(id=oid,owner=uid,total=20,placed=1))
                    expected["lines"].append(dict(id=lid,order=oid,product=id,qty=2,unitPrice=10))
                    expected["receipts"].append(dict(actor=uid,key=c["key"],request_digest=digest(c["json"]),result=json.dumps(body,sort_keys=True)))
                for field in ("orders","lines"):expected[field].sort(key=lambda x:x["id"])
                # Receipt arrival order is unspecified; key determines identity.
                expected["receipts"].sort(key=lambda x:x["key"]);state["receipts"].sort(key=lambda x:x["key"])
                self.assertEqual(state,expected)
                self.assertEqual([r["id"] for r in state["orders"]],[1,2])
                self.assertEqual([r["id"] for r in state["lines"]],[1,2])
                print("PASS A7",("take-first" if first else "lines-first"),"6 concurrent HTTP arrivals, 2 success, 4 invalid, stock 0, full state",flush=True)
            finally:close()
    def test_omit_case(self):
        with self.assertRaisesRegex(AssertionError,"wrong corpus"):run(None,None,CASES[:-1])
if __name__=="__main__":
    print("FastAPI",fastapi.__version__,"Starlette",starlette.__version__,"Pydantic",pydantic.__version__,"httpx",httpx.__version__,"SQLite",sqlite3.sqlite_version,flush=True)
    unittest.main(verbosity=2)
