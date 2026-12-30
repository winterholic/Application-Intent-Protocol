"""Actual Nest/Express loopback HTTP and separate Python SQLite reader."""
import json, pathlib, select, sqlite3, subprocess, sys, tempfile, unittest
from hashlib import sha256
from urllib.request import Request,urlopen
from urllib.error import HTTPError
sys.path.insert(0,str(pathlib.Path(__file__).resolve().parent.parent))
from contract_runner import CASES,run_cases

class NestContract(unittest.TestCase):
    def test_fixture(self):
        with tempfile.TemporaryDirectory(prefix="g06-nest-",dir=pathlib.Path(__file__).resolve().parent) as tmp:
            db=pathlib.Path(tmp)/"test.sqlite"
            child=subprocess.Popen(["node",str(pathlib.Path(__file__).with_name("baseline.cjs")),str(db)],stdout=subprocess.PIPE,text=True)
            try:
                self.assertTrue(select.select([child.stdout],[],[],15)[0],"Nest startup timeout")
                startup=json.loads(child.stdout.readline())
                self.assertGreater(startup["port"],0)
                print("Nest actual loopback SQLite engine",startup["sqlite"],flush=True)
                conn=sqlite3.connect(f"file:{db}?mode=ro",uri=True)
                conn.row_factory=sqlite3.Row
                try:
                    def request(case):
                        headers={}
                        if case["actor"] is not None: headers["Authorization"]="Bearer fixture:"+case["actor"]
                        if "key" in case: headers["Idempotency-Key"]=case["key"]
                        data=json.dumps(case["json"]).encode() if "json" in case else None
                        if data is not None: headers["Content-Type"]="application/json"
                        req=Request(f"http://127.0.0.1:{startup['port']}"+case["path"],data=data,headers=headers,method=case["method"])
                        try:
                            with urlopen(req,timeout=5) as response: return response.status,json.load(response)
                        except HTTPError as response:
                            with response:return response.code,json.load(response)
                    def oracle():
                        result={}
                        for table,key in (("org","orgs"),("member","users"),("project","projects"),("task","tasks")):
                            result[key]=[dict(r) for r in conn.execute("SELECT * FROM "+table+" ORDER BY id")]
                        result["receipts"]=conn.execute("SELECT count(*) FROM receipt").fetchone()[0]
                        return result
                    self.assertEqual(run_cases(request,oracle),[c["id"] for c in CASES])
                    self.assertEqual(conn.execute("PRAGMA foreign_key_check").fetchall(),[])
                    actor,key,digest,result=conn.execute("SELECT actor,key,request_digest,result FROM receipt").fetchone()
                    self.assertEqual((actor,key),(1,"py-replay"))
                    expected_digest=sha256(json.dumps([2,2,{"description":"replayed"}],sort_keys=True,separators=(",",":")).encode()).hexdigest()
                    self.assertEqual(digest,expected_digest)
                    self.assertEqual(json.loads(result),{"id":2,"version":3,"replayed":False})
                    # Independent additional control after the shared sequence, not counted in its 19 cases.
                    initial=oracle()
                    with sqlite3.connect(db) as admin_db:
                        admin_db.execute("CREATE TRIGGER fail_receipt BEFORE INSERT ON receipt BEGIN SELECT RAISE(ABORT,'fixture receipt fault'); END")
                    fault={"actor":"carol","method":"PATCH","path":"/tasks/1","key":"fail-once","json":{"version":0,"title":"changed"}}
                    self.assertEqual(request(fault)[0],500)
                    self.assertEqual(oracle(),initial)
                    with sqlite3.connect(db) as admin_db:
                        admin_db.execute("DROP TRIGGER fail_receipt")
                    self.assertEqual(request(fault),(200,{"id":1,"version":1,"replayed":False}))
                    initial["tasks"][0].update(title="changed",version=1)
                    initial["receipts"]=2
                    self.assertEqual(oracle(),initial)
                    self.assertEqual(request(fault),(200,{"id":1,"version":1,"replayed":True}))
                    self.assertEqual(oracle(),initial)
                    print("PASS local-real-receipt-abort + exact rollback + retry + replay",flush=True)
                finally:conn.close()
            finally:
                child.terminate()
                try: child.wait(timeout=10)
                except subprocess.TimeoutExpired: child.kill();child.wait();raise
                child.stdout.close()
                self.assertEqual(child.returncode,0)
if __name__=="__main__":unittest.main(verbosity=2)
