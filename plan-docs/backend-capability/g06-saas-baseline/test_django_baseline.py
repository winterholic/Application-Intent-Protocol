import json,sqlite3,sys,unittest
from hashlib import sha256
import django_baseline as baseline
from django.test import Client
from django.db import connection
from contract_runner import CASES,run_cases

class DjangoContract(unittest.TestCase):
    def test_fixture(self):
        baseline.make_fixture()
        try:
            client=Client()
            def request(case):
                headers={}
                if case["actor"] is not None: headers["Authorization"]="Bearer fixture:"+case["actor"]
                if "key" in case: headers["Idempotency-Key"]=case["key"]
                method=getattr(client,case["method"].lower())
                kwargs={"data":case["json"],"content_type":"application/json"} if "json" in case else {}
                response=method(case["path"],headers=headers,**kwargs)
                return response.status_code,response.json()
            self.assertEqual(run_cases(request,baseline.oracle),[case["id"] for case in CASES])
            with connection.cursor() as cur:
                cur.execute("PRAGMA foreign_keys")
                self.assertEqual(cur.fetchone(),(1,))
                cur.execute("PRAGMA foreign_key_check")
                self.assertEqual(cur.fetchall(),[])
                cur.execute("SELECT actor,key,request_digest,result FROM receipt")
                actor,key,digest,result=cur.fetchone()
                self.assertEqual((actor,key),(1,"py-replay"))
                expected_digest=sha256(json.dumps([2,2,{"description":"replayed"}],sort_keys=True,separators=(",",":")).encode()).hexdigest()
                self.assertEqual(digest,expected_digest)
                self.assertEqual(json.loads(result),{"id":2,"version":3,"replayed":False})
        finally: baseline.close_fixture()
    def test_receipt_insert_failure_rolls_back_update(self):
        # Separate additional control, not part of the shared 19.
        baseline.make_fixture()
        try:
            client=Client(raise_request_exception=False)
            actor={"Authorization":"Bearer fixture:carol","Idempotency-Key":"fail-once"}
            initial=baseline.oracle()
            with connection.cursor() as cur:
                cur.execute("CREATE TRIGGER fail_receipt BEFORE INSERT ON receipt BEGIN SELECT RAISE(ABORT,'fixture receipt fault'); END")
            response=client.patch("/tasks/1",data={"version":0,"title":"changed"},content_type="application/json",headers=actor)
            self.assertEqual(response.status_code,500)
            self.assertEqual(baseline.oracle(),initial)
            with connection.cursor() as cur:
                cur.execute("DROP TRIGGER fail_receipt")
            response=client.patch("/tasks/1",data={"version":0,"title":"changed"},content_type="application/json",headers=actor)
            self.assertEqual((response.status_code,response.json()),(200,{"id":1,"version":1,"replayed":False}))
            expected=initial
            expected["tasks"][0].update(title="changed",version=1)
            expected["receipts"]=1
            self.assertEqual(baseline.oracle(),expected)
            repeat=client.patch("/tasks/1",data={"version":0,"title":"changed"},content_type="application/json",headers=actor)
            self.assertEqual((repeat.status_code,repeat.json()),(200,{"id":1,"version":1,"replayed":True}))
            self.assertEqual(baseline.oracle(),expected)
        finally: baseline.close_fixture()

if __name__=="__main__":
    print("Python",sys.version.split()[0],"Django",baseline.django.get_version(),"SQLite",sqlite3.sqlite_version,flush=True)
    unittest.main(verbosity=2)
