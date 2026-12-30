import unittest
from copy import deepcopy
from tools.browser_receipts import BrowserReceiptPolicy, request_record, check_browser_receipt

POLICY = BrowserReceiptPolicy(frozenset(("http://127.0.0.1:23451",
                                       "ws://127.0.0.1:23452",
                                       "http://host.docker.internal:23453")),
                              frozenset((("visitor", "calendar"), ("keeper", "selection"))),
                              frozenset(("/calendar","/events","/receipt","/read")))


def receipt():
    return dict(scope="owned-local-browser-pilot", complete=False,
                provider_executed=False, runtime_certified=False,
                cases=[dict(actor=a,label=l,result="pass") for a,l in sorted(POLICY.cases)],
                network=[request_record(POLICY,"POST","http://127.0.0.1:23451/read",200)],
                page_errors=[])


class BrowserReceiptTests(unittest.TestCase):
    def test_only_explicit_owned_origins(self):
        for url in ("http://127.0.0.1:23451/calendar", "ws://127.0.0.1:23452/events",
                    "http://host.docker.internal:23453/receipt"):
            self.assertTrue(POLICY.allows(url))
        for url in ("https://example.test", "http://127.0.0.1:23450",
                    "http://127.0.0.1.example.test:23451", "http://user@127.0.0.1:23451",
                    "http://user:secret@127.0.0.1:23451", "ftp://127.0.0.1:23451",
                    "http://127.0.0.1:invalid", "http://127.0.0.1:99999",
                    "http://host.docker.internal:23451"):
            self.assertFalse(POLICY.allows(url),url)

    def test_policy_does_not_infer_external_origin_or_case(self):
        for origin in ("https://example.test","http://127.0.0.1:23451/path",
                       "http://127.0.0.1:23451?x=1","http://127.0.0.1"):
            with self.assertRaises(ValueError): BrowserReceiptPolicy(frozenset((origin,)),POLICY.cases,POLICY.paths)
        with self.assertRaises(ValueError): BrowserReceiptPolicy(POLICY.origins,frozenset(),POLICY.paths)

    def test_request_record_keeps_only_owned_method_origin_path_status(self):
        row=request_record(POLICY,"POST","http://127.0.0.1:23451/read?token=synthetic#fragment",200)
        self.assertEqual(row,{"method":"POST","origin":"http://127.0.0.1:23451","path":"/read","status":200})
        for text in ("synthetic","token","fragment"): self.assertNotIn(text,str(row))
        for url in ("https://example.test/read","http://a@127.0.0.1:23451/read"):
            with self.assertRaises(ValueError): request_record(POLICY,"GET",url,200)
        with self.assertRaises(ValueError): request_record(POLICY,"GET","http://127.0.0.1:23451/unknown-value",200)

    def test_exact_complete_pilot_cases(self):
        self.assertEqual(check_browser_receipt(POLICY,receipt()),[])
        for action in ("missing","duplicate","unexpected","failed","malformed"):
            bad=deepcopy(receipt())
            if action=="missing":bad["cases"].pop()
            if action=="duplicate":bad["cases"].append(bad["cases"][0])
            if action=="unexpected":bad["cases"][0]["label"]="other"
            if action=="failed":bad["cases"][0]["result"]="fail"
            if action=="malformed":bad["cases"][0]["actor"]=None
            with self.subTest(action=action):self.assertTrue(check_browser_receipt(POLICY,bad))

    def test_scope_cannot_be_inflated(self):
        for field,value in (("scope","production"),("complete",True),
                            ("provider_executed",True),("runtime_certified",True)):
            bad=receipt();bad[field]=value
            self.assertTrue(check_browser_receipt(POLICY,bad))

    def test_network_must_be_real_safe_and_completed(self):
        for action,value in (("origin","http://example.test:23451"),
                             ("path","/read?token=synthetic"),("status",500),
                             ("status",True),("method","bad method")):
            bad=receipt();bad["network"][0][action]=value
            self.assertTrue(check_browser_receipt(POLICY,bad))
        bad=receipt();bad["network"]=[]
        self.assertTrue(check_browser_receipt(POLICY,bad))

    def test_private_body_or_page_error_is_not_accepted(self):
        bad=receipt();bad["body"]="synthetic"
        self.assertTrue(check_browser_receipt(POLICY,bad))
        bad=receipt();bad["cases"][0]["response"]="synthetic"
        self.assertTrue(check_browser_receipt(POLICY,bad))
        bad=receipt();bad["network"][0]["body"]="synthetic"
        self.assertTrue(check_browser_receipt(POLICY,bad))
        bad=receipt();bad["network"][0]["authorization"]="synthetic"
        errors=check_browser_receipt(POLICY,bad)
        self.assertTrue(errors);self.assertNotIn("synthetic",str(errors))
        bad=receipt();bad["page_errors"]=[{"kind":"Error"}]
        self.assertTrue(check_browser_receipt(POLICY,bad))


if __name__=="__main__":
    unittest.main()
