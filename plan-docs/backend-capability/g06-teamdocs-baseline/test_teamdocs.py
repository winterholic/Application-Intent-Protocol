import unittest,json,sqlite3
from pathlib import Path
import fastapi,starlette,pydantic,httpx
from fastapi.testclient import TestClient
from fastapi_teamdocs import make_baseline
from contract import CASES,IDS,run
class TeamdocsTest(unittest.TestCase):
    def test_contract(self):
        self.assertEqual(json.loads(Path(__file__).with_name("cases.json").read_text())["cases"],CASES)
        app,oracle,close=make_baseline()
        try:
            with TestClient(app) as client:
                def request(case):
                    headers={}
                    if case["actor"] is not None:headers["Authorization"]="Bearer fixture:"+case["actor"]
                    kw={"json":case["json"]} if "json" in case else {}
                    r=client.request(case["method"],case["path"],headers=headers,**kw)
                    return r.status_code,r.json()
                self.assertEqual(run(request,oracle),IDS)
        finally:close()
    def test_omit_case(self):
        with self.assertRaisesRegex(AssertionError,"wrong corpus"):run(None,None,CASES[:-1])
if __name__=="__main__":
    print("FastAPI",fastapi.__version__,"Starlette",starlette.__version__,"Pydantic",pydantic.__version__,"httpx",httpx.__version__,"SQLite",sqlite3.sqlite_version,flush=True)
    unittest.main(verbosity=2)
