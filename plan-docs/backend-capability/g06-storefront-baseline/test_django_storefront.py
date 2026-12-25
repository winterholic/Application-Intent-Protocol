import unittest,json,sqlite3
from pathlib import Path
from concurrent.futures import ThreadPoolExecutor
from threading import Barrier
import django_storefront as baseline
from django.test import Client
from django.db import connection,connections
from contextlib import contextmanager
from contract import CASES,IDS,run,seed,slots,digest,o,l,p,ACTORS

def req(client,c):
    headers={}
    if c["actor"] is not None:headers["Authorization"]="Bearer fixture:"+c["actor"]
    if "key" in c:headers["Idempotency-Key"]=c["key"]
    kw={"data":c["json"],"content_type":"application/json"} if "json" in c else {}
    r=getattr(client,c["method"].lower())(c["path"],headers=headers,**kw)
    return r.status_code,r.json()
def post(actor,path,key,body):return dict(actor=actor,path=path,method="POST",key=key,json=body)
def receipt(c,result):return dict(actor=ACTORS[c["actor"]],key=c["key"],request_digest=digest(c["path"],c["json"]),result=result)
@contextmanager
def fixture():
    baseline.make_fixture()
    try:
        yield Client(),baseline.oracle
        with connection.cursor() as cur:
            cur.execute("PRAGMA foreign_keys");assert cur.fetchone()==(1,)
            cur.execute("PRAGMA foreign_key_check");assert cur.fetchall()==[]
    finally:baseline.close_fixture()
def concurrent(cases):
    assert baseline.settings.DATABASES["default"]["NAME"]!=":memory:","file-backed fixture required"
    barrier=Barrier(len(cases))
    def call(c):
        try:
            client=Client();barrier.wait(timeout=10);return c,req(client,c)
        finally:connections.close_all()
    with ThreadPoolExecutor(max_workers=len(cases)) as pool:return list(pool.map(call,cases))
class DjangoStorefrontTest(unittest.TestCase):
    def test_contract(self):
        self.assertEqual(json.loads(Path(__file__).with_name("cases.json").read_text())["cases"],CASES)
        with fixture() as (client,oracle):
            self.assertEqual(run(lambda r:req(client,r),oracle),IDS)
    def test_concurrent_checkout(self):
        with fixture() as (client,oracle):
            cases=[post("olga" if i%2==0 else "pavel","/checkout",f"race-{i}",slots(1 if i%2==0 else 2,[(3,2)])) for i in range(4)]
            results=concurrent(cases);winners=[x for x in results if x[1][0]==200];losers=[x[1] for x in results if x[1][0]!=200]
            self.assertEqual(len(winners),2);self.assertEqual(losers,[(409,{"detail":{"code":"INSUFFICIENT_STOCK"}})]*2)
            exp=seed();exp["products"][2]["stock"]=0
            for c,(_,result) in winners:
                oid=result["id"];self.assertEqual(result,dict(id=oid,total=20,lines=1,replayed=False))
                exp["orders"].append(o(oid,ACTORS[c["actor"]],20));exp["lines"].append(l(oid,oid,3,2,10));exp["receipts"].append(receipt(c,dict(id=oid,total=20,lines=1)))
            for field in ("orders","lines"):exp[field].sort(key=lambda r:r["id"])
            actual=oracle()
            for s in (actual,exp):s["receipts"].sort(key=lambda r:r["key"])
            self.assertEqual(actual,exp);self.assertEqual([r["id"] for r in actual["orders"]],[1,2])
            print("PASS S8a 4 simultaneous arrivals, 2 successes, stock0, full rows",flush=True)
    def test_double_cancel(self):
        with fixture() as (client,oracle):
            setup=post("olga","/checkout","dc",slots(1,[(5,2)]))
            self.assertEqual(req(client,setup),(200,dict(id=1,total=200,lines=1,replayed=False)))
            exp=seed();exp["orders"]=[o(1,1,200,state="CANCELLED")];exp["lines"]=[l(1,1,5,2,100)];exp["receipts"]=[receipt(setup,dict(id=1,total=200,lines=1))]
            results=concurrent([post("olga","/orders/1/cancel","dc-1",{}),post("sam","/orders/1/cancel","dc-2",{})])
            winners=[x for x in results if x[1][0]==200];losers=[x[1] for x in results if x[1][0]!=200]
            self.assertEqual(len(winners),1);self.assertEqual(losers,[(409,{"detail":{"code":"INVALID_STATE"}})])
            self.assertEqual(winners[0][1],(200,dict(id=1,restored=2,replayed=False)))
            exp["receipts"].append(receipt(winners[0][0],dict(id=1,restored=2)))
            self.assertEqual(oracle(),exp)
            print("PASS S8b one cancel, exact stock restore",flush=True)
    def test_duplicate_callback(self):
        with fixture() as (client,oracle):
            setup=post("olga","/checkout","dp",slots(1,[(6,1)]))
            self.assertEqual(req(client,setup),(200,dict(id=1,total=100,lines=1,replayed=False)))
            exp=seed();exp["products"][5]["stock"]=5;exp["orders"]=[o(1,1,100,100,"PAID")];exp["lines"]=[l(1,1,6,1,100)];exp["payments"]=[p(1,1,100,"fake-race")];exp["receipts"]=[receipt(setup,dict(id=1,total=100,lines=1))]
            b=dict(order=1,ledgerAmount=100,payAmount=100,providerRef="fake-race")
            results=concurrent([post("gate","/payment-callback","race-pay-1",b),post("gate","/payment-callback","race-pay-2",b)])
            winners=[x for x in results if x[1][0]==200];losers=[x[1] for x in results if x[1][0]!=200]
            self.assertEqual(len(winners),1);self.assertEqual(losers,[(409,{"detail":{"code":"ALREADY_EXISTS"}})])
            self.assertEqual(winners[0][1],(200,dict(id=1,replayed=False)))
            exp["receipts"].append(receipt(winners[0][0],dict(id=1)))
            self.assertEqual(oracle(),exp)
            print("PASS S8c exactly one synthetic ledger/state mutation",flush=True)
    def test_lost_ack_reconcile_no_auto_retry(self):
        # Local negative control, deliberately discard client result after commit. No provider.
        with fixture() as (client,oracle):
            setup=post("olga","/checkout","unknown-setup",slots(1,[(6,1)]))
            callback=post("gate","/payment-callback","unknown-callback",dict(order=1,ledgerAmount=100,payAmount=100,providerRef="fake-unknown"))
            c=client
            self.assertEqual(req(c,setup),(200,dict(id=1,total=100,lines=1,replayed=False)))
            submitted=0
            def transport_drop():
                nonlocal submitted
                submitted+=1
                req(c,callback)  # intentionally ignore returned status/body
                raise TimeoutError("synthetic response discarded after commit")
            with self.assertRaises(TimeoutError):transport_drop()
            # Client outcome is UNKNOWN. No transport call is retried. Manual authoritative lookup.
            self.assertEqual(submitted,1)
            self.assertEqual(req(c,dict(actor="gate",method="GET",path="/fixture-receipts/unknown-callback")),(200,{"committed":True,"result":{"id":1}}))
            self.assertEqual(req(c,dict(actor="pavel",method="GET",path="/fixture-receipts/unknown-callback")),(404,{"detail":{"code":"MISSING_TARGET"}}))
            exp=seed();exp["products"][5]["stock"]=5;exp["orders"]=[o(1,1,100,100,"PAID")];exp["lines"]=[l(1,1,6,1,100)];exp["payments"]=[p(1,1,100,"fake-unknown")];exp["receipts"]=[receipt(setup,dict(id=1,total=100,lines=1)),receipt(callback,dict(id=1))]
            self.assertEqual(oracle(),exp);self.assertEqual(submitted,1)
            print("PASS local lost-ack control: UNKNOWN → explicit actor-scoped receipt → committed, no retry",flush=True)
    def test_omit_case(self):
        with self.assertRaisesRegex(AssertionError,"wrong corpus"):run(None,None,CASES[:-1])
if __name__=="__main__":
    print("Django",baseline.django.get_version(),"SQLite",sqlite3.sqlite_version,flush=True)
    unittest.main(verbosity=2)
