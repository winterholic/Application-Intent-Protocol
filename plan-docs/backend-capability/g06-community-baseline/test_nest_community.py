"""Unchanged common Community contract against real Nest HTTP + independent read-only DB connection."""
import json,os,pathlib,select,sqlite3,subprocess,tempfile,unittest
from urllib.request import Request,urlopen
from urllib.error import HTTPError
from contract import CASES,EXPECTED_IDS,run_cases
class NestCommunity(unittest.TestCase):
    def test_contract(self):
        common=pathlib.Path(__file__).with_name("cases.json")
        self.assertEqual(json.loads(common.read_text())["cases"],CASES)
        # Runtime module and database can live on separate guarded tmpfs, never default project.
        module=pathlib.Path(os.environ.get("G06_NEST_MODULE",str(pathlib.Path(__file__).with_name("nest_community.cjs"))))
        work=pathlib.Path(os.environ.get("G06_NEST_WORK",str(pathlib.Path(__file__).parent)))
        with tempfile.TemporaryDirectory(prefix="g06-nest-community-",dir=work) as tmp:
            db=pathlib.Path(tmp)/"test.sqlite"
            child=subprocess.Popen(["node",str(module),str(db)],stdout=subprocess.PIPE,text=True)
            try:
                self.assertTrue(select.select([child.stdout],[],[],15)[0],"Nest startup timeout")
                startup=json.loads(child.stdout.readline())
                self.assertGreater(startup["port"],0);self.assertEqual(startup["foreign_keys"],1)
                print("Nest HTTP loopback, SQLite",startup["sqlite"],flush=True)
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
                            with urlopen(r,timeout=5) as res:return res.status,json.load(res)
                        except HTTPError as res:
                            with res:return res.code,json.load(res)
                    def oracle():
                        state={}
                        for table,key in (("member","members"),("board","boards"),("post","posts"),("comment","comments"),("reaction","reactions"),("view_receipt","view_receipts")):
                            order="rowid" if table=="view_receipt" else "id"
                            state[key]=[dict(r) for r in conn.execute("SELECT * FROM "+table+" ORDER BY "+order)]
                        return state
                    self.assertEqual(run_cases(request,oracle),EXPECTED_IDS)
                    self.assertEqual(conn.execute("PRAGMA foreign_key_check").fetchall(),[])
                finally:conn.close()
            finally:
                child.terminate()
                try:child.wait(timeout=10)
                except subprocess.TimeoutExpired:child.kill();child.wait();raise
                child.stdout.close()
                self.assertEqual(child.returncode,0)
    def test_omit_case(self):
        with self.assertRaisesRegex(AssertionError,"wrong case corpus"):run_cases(None,None,CASES[:-1])
if __name__=="__main__":unittest.main(verbosity=2)
