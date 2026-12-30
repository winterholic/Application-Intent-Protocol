import json,os,sqlite3,unittest
from pathlib import Path
from threading import Barrier
from concurrent.futures import ThreadPoolExecutor
import django_orders as baseline
from django.test import Client
from django.db import connection,connections
from contract import CASES,IDS,run,seed,order,line,take,digest

def request(client,c):
    headers={}
    if c["actor"] is not None:headers["Authorization"]="Bearer fixture:"+c["actor"]
    if "key" in c:headers["Idempotency-Key"]=c["key"]
    fn=getattr(client,c["method"].lower());kw={"data":c["json"],"content_type":"application/json"} if "json" in c else {}
    r=fn(c["path"],headers=headers,**kw)
    return r.status_code,r.json()
class DjangoOrders(unittest.TestCase):
    def test_contract(self):
        self.assertEqual(json.loads(Path(__file__).with_name("cases.json").read_text())["cases"],CASES)
        baseline.make_fixture()
        try:
            client=Client()
            self.assertEqual(run(lambda c:request(client,c),baseline.oracle),IDS)
            with connection.cursor() as cur:
                cur.execute("PRAGMA foreign_keys");self.assertEqual(cur.fetchone(),(1,))
                cur.execute("PRAGMA foreign_key_check");self.assertEqual(cur.fetchall(),[])
        finally:baseline.close_fixture()
    def test_concurrent_arrivals_both_orderings(self):
        self.assertNotEqual(baseline.settings.DATABASES["default"]["NAME"],":memory:","file-backed shared fixture required")
        for id,first in ((5,False),(6,True)):
            baseline.make_fixture()
            try:
                barrier=Barrier(6)
                def buyer(j):
                    actor="olga" if j%2==0 else "pavel";uid=1 if j%2==0 else 2
                    ops=[order(uid,20),line(id,2,10)]
                    ops=([take(id,2)]+ops) if first else (ops+[take(id,2)])
                    c=dict(actor=actor,key=f"burst-{id}-{j}",method="POST",path="/bundle",json={"atomic":ops})
                    try:
                        client=Client();barrier.wait(timeout=10)
                        return c,uid,request(client,c)
                    finally:connections.close_all()
                with ThreadPoolExecutor(max_workers=6) as pool:results=list(pool.map(buyer,range(6)))
                success=[x for x in results if x[2][0]==200];failed=[x for x in results if x[2][0]!=200]
                self.assertEqual(len(success),2);self.assertEqual(len(failed),4)
                self.assertEqual([x[2] for x in failed],[(409,{"detail":{"code":"INVALID_STATE"}})]*4)
                state=baseline.oracle();expected=seed();expected["products"][id-1]["stock"]=0
                for c,uid,(_,body) in success:
                    self.assertEqual([x["resource"] for x in body["created"]],["Order","OrderLine"]);self.assertFalse(body["replayed"])
                    oid,lid=[x["id"] for x in body["created"]]
                    expected["orders"].append(dict(id=oid,owner=uid,total=20,placed=1))
                    expected["lines"].append(dict(id=lid,order=oid,product=id,qty=2,unitPrice=10))
                    expected["receipts"].append(dict(actor=uid,key=c["key"],request_digest=digest(c["json"]),result=json.dumps(body,sort_keys=True)))
                for f in ("orders","lines"):expected[f].sort(key=lambda r:r["id"])
                for s in (state,expected):s["receipts"].sort(key=lambda r:r["key"])
                self.assertEqual(state,expected);self.assertEqual([r["id"] for r in state["orders"]],[1,2]);self.assertEqual([r["id"] for r in state["lines"]],[1,2])
                print("PASS A7",("take-first" if first else "lines-first"),"six simultaneous requests, 2 successes, 4 refusals, full state",flush=True)
            finally:baseline.close_fixture()
    def test_omit_case(self):
        with self.assertRaisesRegex(AssertionError,"wrong corpus"):run(None,None,CASES[:-1])
if __name__=="__main__":
    print("Django",baseline.django.get_version(),"SQLite",sqlite3.sqlite_version,flush=True)
    unittest.main(verbosity=2)
