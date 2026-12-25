import json,sqlite3,unittest
from pathlib import Path
import django_community as baseline
from django.test import Client
from django.db import connection
from contract import CASES,EXPECTED_IDS,run_cases
class DjangoCommunity(unittest.TestCase):
    def test_contract(self):
        self.assertEqual(json.loads(Path(__file__).with_name("cases.json").read_text())["cases"],CASES)
        baseline.make_fixture()
        try:
            client=Client()
            def request(c):
                headers={}
                if c["actor"] is not None:headers["Authorization"]="Bearer fixture:"+c["actor"]
                if "key" in c:headers["Idempotency-Key"]=c["key"]
                method=getattr(client,c["method"].lower())
                kw={"data":c["json"],"content_type":"application/json"} if "json" in c else {}
                r=method(c["path"],headers=headers,**kw)
                return r.status_code,r.json()
            self.assertEqual(run_cases(request,baseline.oracle),EXPECTED_IDS)
            with connection.cursor() as cur:
                cur.execute("PRAGMA foreign_keys");self.assertEqual(cur.fetchone(),(1,))
                cur.execute("PRAGMA foreign_key_check");self.assertEqual(cur.fetchall(),[])
        finally:baseline.close_fixture()
    def test_omit_case(self):
        with self.assertRaisesRegex(AssertionError,"wrong case corpus"):run_cases(None,None,CASES[:-1])
if __name__=="__main__":
    print("Django",baseline.django.get_version(),"SQLite",sqlite3.sqlite_version,flush=True)
    unittest.main(verbosity=2)
