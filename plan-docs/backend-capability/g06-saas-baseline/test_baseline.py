import unittest
from fastapi.testclient import TestClient
from fastapi_baseline import make_baseline
from contract_runner import CASES,run_cases

class Contract(unittest.TestCase):
    def test_fixture(self):
        app,oracle,close=make_baseline()
        try:
            with TestClient(app) as client:
                def request(case):
                    headers={}
                    if case["actor"] is not None: headers["Authorization"]="Bearer fixture:"+case["actor"]
                    if "key" in case: headers["Idempotency-Key"]=case["key"]
                    kw={"json":case["json"]} if "json" in case else {}
                    result=client.request(case["method"],case["path"],headers=headers,**kw)
                    return result.status_code,result.json()
                self.assertEqual(run_cases(request,oracle),[case["id"] for case in CASES])
        finally: close()
    def test_fail_closed_missing_duplicate(self):
        with self.assertRaisesRegex(AssertionError,"missing/duplicate"): run_cases(lambda _:None,lambda:None,CASES[:-1])
        with self.assertRaisesRegex(AssertionError,"missing/duplicate"): run_cases(lambda _:None,lambda:None,CASES[:-1]+CASES[:1])
        wrong=dict(CASES[-1],id="invented")
        with self.assertRaisesRegex(AssertionError,"missing/duplicate"): run_cases(lambda _:None,lambda:None,CASES[:-1]+[wrong])
    def test_fail_closed_bad_seed(self):
        with self.assertRaisesRegex(AssertionError,"initial seed"): run_cases(lambda _:None,lambda:{})
if __name__=="__main__":
    unittest.main(verbosity=2)
