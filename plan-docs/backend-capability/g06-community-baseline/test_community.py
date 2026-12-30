import unittest,json,sqlite3
from pathlib import Path
import fastapi,starlette,pydantic,httpx
from fastapi.testclient import TestClient
from fastapi_community import make_baseline
from contract import CASES,EXPECTED_IDS,run_cases
class CommunityTest(unittest.TestCase):
    def test_contract(self):
        self.assertEqual(json.loads(Path(__file__).with_name("cases.json").read_text())["cases"],CASES)
        app,oracle,close=make_baseline()
        try:
            with TestClient(app) as client:
                def request(case):
                    headers={}
                    if case["actor"] is not None:headers["Authorization"]="Bearer fixture:"+case["actor"]
                    if "key" in case:headers["Idempotency-Key"]=case["key"]
                    kwargs={"json":case["json"]} if "json" in case else {}
                    r=client.request(case["method"],case["path"],headers=headers,**kwargs)
                    return r.status_code,r.json()
                self.assertEqual(run_cases(request,oracle),EXPECTED_IDS)
        finally:close()
    def test_reject_missing_case(self):
        with self.assertRaisesRegex(AssertionError,"wrong case corpus"):run_cases(None,None,CASES[:-1])
if __name__=="__main__":
    print("FastAPI",fastapi.__version__,"Starlette",starlette.__version__,"Pydantic",pydantic.__version__,"httpx",httpx.__version__,"SQLite",sqlite3.sqlite_version,flush=True)
    unittest.main(verbosity=2)
