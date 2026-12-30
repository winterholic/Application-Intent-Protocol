"""Actual NestJS loopback + independent SQL oracle, shared Orders cases and concurrent groups."""
import json,os,pathlib,select,sqlite3,subprocess,tempfile,unittest
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from threading import Barrier
from urllib.request import Request,urlopen
from urllib.error import HTTPError
from contract import CASES,IDS,run,seed,order,line,take,digest
class NestOrders(unittest.TestCase):
    @contextmanager
    def fixture(self):
        module=pathlib.Path(os.environ.get("G06_NEST_MODULE",str(pathlib.Path(__file__).with_name("nest_orders.cjs"))))
        work=pathlib.Path(os.environ.get("G06_NEST_WORK",str(pathlib.Path(__file__).parent)))
        with tempfile.TemporaryDirectory(prefix="g06-nest-orders-db-",dir=work) as tmp:
            db=pathlib.Path(tmp)/"test.sqlite"
            child=subprocess.Popen(["node",str(module),str(db)],stdout=subprocess.PIPE,text=True)
            try:
                self.assertTrue(select.select([child.stdout],[],[],15)[0],"Nest startup timeout")
                startup=json.loads(child.stdout.readline())
                self.assertGreater(startup["port"],0);self.assertEqual(startup["foreign_keys"],1)
                print("Nest HTTP loopback SQLite",startup["sqlite"],flush=True)
                conn=sqlite3.connect(f"file:{db}?mode=ro",uri=True);conn.row_factory=sqlite3.Row
                try:
                    def request(c):
                        headers={}
                        if c["actor"] is not None:headers["Authorization"]="Bearer fixture:"+c["actor"]
                        if "key" in c:headers["Idempotency-Key"]=c["key"]
                        data=json.dumps(c["json"]).encode() if "json" in c else None
                        if data is not None:headers["Content-Type"]="application/json"
                        r=Request(f"http://127.0.0.1:{startup['port']}"+c["path"],data=data,headers=headers,method=c["method"])
                        try:
                            with urlopen(r,timeout=10) as res:return res.status,json.load(res)
                        except HTTPError as res:
                            with res:return res.code,json.load(res)
                    def oracle():
                        return {key:[dict(r) for r in conn.execute("SELECT * FROM "+table+" ORDER BY "+order)] for table,key,order in (
                            ("member","members","id"),("product","products","id"),('"order"',"orders","id"),("order_line","lines","id"),("receipt","receipts","rowid"))}
                    yield request,oracle
                    self.assertEqual(conn.execute("PRAGMA foreign_key_check").fetchall(),[])
                finally:conn.close()
            finally:
                child.terminate()
                try:child.wait(timeout=10)
                except subprocess.TimeoutExpired:child.kill();child.wait();raise
                child.stdout.close();self.assertEqual(child.returncode,0)
    def test_contract(self):
        self.assertEqual(json.loads(pathlib.Path(__file__).with_name("cases.json").read_text())["cases"],CASES)
        with self.fixture() as (request,oracle):self.assertEqual(run(request,oracle),IDS)
    def test_concurrent_arrivals(self):
        for id,first in ((5,False),(6,True)):
            with self.fixture() as (request,oracle):
                barrier=Barrier(6)
                def buyer(j):
                    actor="olga" if j%2==0 else "pavel";uid=1 if j%2==0 else 2
                    ops=[order(uid,20),line(id,2,10)]
                    ops=([take(id,2)]+ops) if first else (ops+[take(id,2)])
                    c=dict(actor=actor,key=f"burst-{id}-{j}",method="POST",path="/bundle",json={"atomic":ops})
                    barrier.wait(timeout=10);return c,uid,request(c)
                with ThreadPoolExecutor(max_workers=6) as pool:results=list(pool.map(buyer,range(6)))
                success=[x for x in results if x[2][0]==200];failed=[x for x in results if x[2][0]!=200]
                self.assertEqual(len(success),2);self.assertEqual(len(failed),4)
                self.assertEqual([x[2] for x in failed],[(409,{"detail":{"code":"INVALID_STATE"}})]*4)
                state=oracle();expected=seed();expected["products"][id-1]["stock"]=0
                for c,uid,(_,body) in success:
                    self.assertEqual([x["resource"] for x in body["created"]],["Order","OrderLine"]);self.assertFalse(body["replayed"])
                    oid,lid=[x["id"] for x in body["created"]]
                    expected["orders"].append(dict(id=oid,owner=uid,total=20,placed=1))
                    expected["lines"].append(dict(id=lid,order=oid,product=id,qty=2,unitPrice=10))
                    expected["receipts"].append(dict(actor=uid,key=c["key"],request_digest=digest(c["json"]),result=json.dumps(body,sort_keys=True)))
                for f in ("orders","lines"):expected[f].sort(key=lambda r:r["id"])
                for s in (state,expected):s["receipts"].sort(key=lambda r:r["key"])
                self.assertEqual(state,expected);self.assertEqual([r["id"] for r in state["orders"]],[1,2]);self.assertEqual([r["id"] for r in state["lines"]],[1,2])
                print("PASS A7",("take-first" if first else "lines-first"),"six simultaneous HTTP arrivals, 2 successes, 4 refusals, full state",flush=True)
    def test_omit_case(self):
        with self.assertRaisesRegex(AssertionError,"wrong corpus"):run(None,None,CASES[:-1])
if __name__=="__main__":unittest.main(verbosity=2)
