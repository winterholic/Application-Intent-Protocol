import copy
import hashlib
import json
import unittest
from pathlib import Path
from acceptance import compare

ROOT = Path(__file__).resolve().parent


class PublicComparatorTest(unittest.TestCase):
    def setUp(self):
        self.expected=(ROOT/"public_example_output.json").read_bytes()
        self.pin=hashlib.sha256(self.expected).hexdigest()
        self.cases=json.loads(self.expected)["cases"]

    def actual(self, mode="native"):
        return {"schema_version":1,"cases":[copy.deepcopy(c) for c in self.cases if c["mode"]==mode]}

    def check(self,data,mode="native"):
        return compare(self.expected,json.dumps(data).encode(),self.pin,"initial",mode)

    def test_exact_modes(self):
        for mode in ("native","integration"):
            r=self.check(self.actual(mode),mode)
            self.assertTrue(r["passed"])
            self.assertEqual(r["expected_observations"],2)

    def test_wrong_bytes_or_digest_rejected(self):
        for field,value in (("content_b64","YWJk"),("sha256","0"*64)):
            a=self.actual()
            a["cases"][0]["observations"][0]["record"][field]=value
            self.assertFalse(self.check(a)["passed"])

    def test_wrong_search_rejected(self):
        a=self.actual()
        a["cases"][0]["observations"][1]["matches"]=[]
        r=self.check(a)
        self.assertFalse(r["passed"])
        self.assertNotIn("public-shell",json.dumps(r))

    def test_wrong_transport_status(self):
        a=self.actual("integration")
        a["cases"][0]["observations"][0]["http_status"]=200
        self.assertFalse(self.check(a,"integration")["passed"])

    def test_missing_extra_and_duplicate(self):
        for mutation in ("missing","extra","duplicate"):
            a=self.actual(); trace=a["cases"][0]["observations"]
            if mutation=="missing": trace.pop()
            elif mutation=="extra": trace.append(dict(trace[-1],request_id="extra"))
            else: trace.append(trace[-1])
            r=self.check(a)
            self.assertFalse(r["passed"])
            self.assertEqual(r["expected_observations"],2)

    def test_extra_case(self):
        a=self.actual(); a["cases"].append(dict(a["cases"][0],case_id="extra"))
        self.assertFalse(self.check(a)["passed"])

    def test_pin_and_empty_phase(self):
        with self.assertRaises(ValueError): compare(self.expected,b"{}","0"*64,"initial","native")
        with self.assertRaises(ValueError): compare(self.expected,b"{}",self.pin,"change2","native")

    def test_unsorted_tags_and_extra_field(self):
        a=self.actual();a["cases"][0]["observations"][0]["record"]["tags"]=["study","shell"]
        self.assertFalse(self.check(a)["passed"])
        a=self.actual();a["cases"][0]["observations"][0]["record"]["extra"]=1
        self.assertFalse(self.check(a)["passed"])


if __name__=="__main__":
    unittest.main()
