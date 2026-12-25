from operator_gate import *
import copy, tempfile, unittest
class Tests(unittest.TestCase):
    def setUp(self):
        self.p=load(BASE/"pins.json"); self.o=load(BASE/"rc33-observation.json"); self.r=load(BASE/"rows.json")
    def run_gate(self):
        return evaluate(self.p,self.o,self.r)
    def test_real_snapshot(self):
        a=self.run_gate(); self.assertEqual(a,self.run_gate()); self.assertEqual(len(a["rows"]),19)
        self.assertFalse(a["releaseAuthorized"]); self.assertEqual(a["releaseStatus"],"RELEASE_BLOCKED")
        self.assertEqual(a["rows"][12]["historicalProductSteps"],[])
        self.assertEqual(a["rows"][17]["historicalClassification"],"missing_product_execution_engine_only")
        self.assertEqual(a["formalCounts"],{"supported":11,"conditional":7,"excluded":1})
    def test_row_missing(self):
        self.r.pop(); self.assertRaises(ValueError,self.run_gate)
    def test_duplicate_row(self):
        self.r[-1]=self.r[0]; self.assertRaises(ValueError,self.run_gate)
    def test_policy_expansion(self):
        self.r[12][1]="지원"; self.assertRaises(ValueError,self.run_gate)
    def test_excluded_positive_inference(self):
        self.r[12][2]=["semantic:11"]; self.assertRaises(ValueError,self.run_gate)
    def test_engine_only_as_product(self):
        self.r[17][2]=["worker:13"]; self.assertRaises(ValueError,self.run_gate)
    def test_sha_mismatch(self):
        self.p["sha"]["current"]="0"*40; self.assertRaises(ValueError,self.run_gate)
    def test_source_blob_tamper(self):
        self.p["currentSources"]["product/SUPPORT.md"]="0"*40; self.assertRaises(ValueError,self.run_gate)
    def test_workflow_pin_tamper(self):
        k=next(iter(self.p["historicalWorkflows"])); self.p["historicalWorkflows"][k]="0"*40
        self.assertRaises(ValueError,self.run_gate)
    def test_step_skipped(self):
        j=next(j for j in self.o["jobs"] if j["id"]==159420233556)
        next(x for x in j["steps"] if x["number"]==11)["conclusion"]="skipped"; self.assertRaises(ValueError,self.run_gate)
    def test_job_wrong_sha(self):
        self.o["jobs"][0]["head_sha"]="0"*40; self.assertRaises(ValueError,self.run_gate)
    def test_artifact_wrong_sha(self):
        next(x for x in self.o["artifacts"] if x["id"]==17767475880)["workflow_run"]["head_sha"]=CURRENT
        self.assertRaises(ValueError,self.run_gate)
    def test_fake_current_success_requires_fresh_review(self):
        self.o["currentRuns"][0]["runs"]=[{"head_sha":CURRENT,"conclusion":"success"}]; self.assertRaises(ValueError,self.run_gate)
    def test_poc_not_mapped(self):
        self.r[1][2]=["semantic:8"]; self.assertRaises(ValueError,self.run_gate)
    def test_json_duplicates(self):
        self.assertRaises(ValueError,lambda:json.loads('{"x":1,"x":2}',object_pairs_hook=unique_pairs))
if __name__=="__main__":unittest.main()
