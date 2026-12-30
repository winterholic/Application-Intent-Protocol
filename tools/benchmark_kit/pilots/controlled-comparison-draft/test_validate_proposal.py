import copy,json,unittest
from pathlib import Path
from validate_proposal import validate

DRAFT=json.loads(Path(__file__).with_name("proposal.json").read_text())

class DraftTest(unittest.TestCase):
    def test_fixed_slots_and_unapproved_caps(self):
        r=validate(DRAFT)
        self.assertEqual(r["expected_attempts"],48)
        self.assertEqual(r["expected_phase_slots"],144)
        self.assertEqual(len(set(r["attempt_ids"])),48)
        self.assertFalse(r["formal_execution_ready"])
        self.assertEqual(r["actual_runs"],0)
        self.assertEqual(r["gate_G6"],"UNVERIFIED")
        self.assertEqual(r["aggregate_proposed_caps"],{"wall_seconds":115200,"input_tokens":2880000,"output_tokens":768000})
    def test_no_approval_or_results(self):
        for key,value in (("execution_authorized",True),("actual_runs",1),("approval_reference","invented"),("gate_G6","PASS")):
            d=copy.deepcopy(DRAFT);d[key]=value
            with self.subTest(key=key),self.assertRaises(ValueError):validate(d)
    def test_omitted_cells_or_models_rejected(self):
        for key in ("domains","modes","frameworks","model_families"):
            d=copy.deepcopy(DRAFT);d["matrix"][key].pop()
            with self.subTest(key=key),self.assertRaises(ValueError):validate(d)
    def test_no_favorable_exploration_reuse_or_missing_skip(self):
        for key,value in (("reuse_exploratory_results",True),("autofill_missing_as","SKIP"),("repetitions_per_cell",2)):
            d=copy.deepcopy(DRAFT);d["matrix"][key]=value
            with self.subTest(key=key),self.assertRaises(ValueError):validate(d)
    def test_no_identity_or_budget_assumption(self):
        d=copy.deepcopy(DRAFT);d["matrix"]["model_families"][0]["model_id"]="unapproved"
        with self.assertRaises(ValueError):validate(d)
        d=copy.deepcopy(DRAFT);d["proposed_budget"]["total_spend_cap"]=100
        with self.assertRaises(ValueError):validate(d)
    def test_code_category_and_target_not_removed(self):
        d=copy.deepcopy(DRAFT);d["accounting"]["direct_categories"].remove("gateway")
        with self.assertRaises(ValueError):validate(d)
        d=copy.deepcopy(DRAFT);d["proposed_targets"]["direct_loc_reduction"]=.50
        with self.assertRaises(ValueError):validate(d)
    def test_pilot_not_formal_run(self):
        d=copy.deepcopy(DRAFT);d["proposed_budget"]["optional_initial_pilot"]["reuse_as_formal_result"]=True
        with self.assertRaises(ValueError):validate(d)

if __name__=="__main__":unittest.main()
