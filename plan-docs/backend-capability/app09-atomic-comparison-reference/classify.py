"""Canonical bounded primary level by fixed business unit, independent of run status."""
import csv, collections, json
from pathlib import Path
D=Path(__file__).parent
CLASSES=("L1","L2","L3","L4","UNSUPPORTED","UNVERIFIED")
historical=list(csv.DictReader((D/'historical268.csv').open()))
assert len(historical)==len({(r['workload'],r['case_id']) for r in historical})==268
for r in historical:
    if r["actual_native_status"]=="ACTUAL_DIRECT_MEASURED" and r["source_label"]=="L2_SOURCE_COMPOSITION_NOT_SAME_CASE_RUNTIME" and r["logical_response"]=="True" and r["logical_business"]=="True":
        r["primary_class"]="L2"
        r["class_reason"]="Historical source-reviewed declared composition, same frozen case key, subsequent actual logical response and business state match."
    else:
        r["primary_class"]="UNVERIFIED"
        r["class_reason"]="Actual run status separate; no same-case confirmed level (managed not run, source map absent/control unmatched, or logical response divergence). Not a claim unsupported."
assert all(r["primary_class"] in CLASSES for r in historical)
assert collections.Counter(r["actual_native_status"] for r in historical)=={"ACTUAL_DIRECT_MEASURED":192,"UNVERIFIED_MANAGED_NOT_RUN":76}
h=collections.Counter(r["primary_class"] for r in historical)
assert h=={"L2":164,"UNVERIFIED":104}
with (D/'historical268-classified.csv').open('w',newline='') as f:
    w=csv.DictWriter(f,fieldnames=list(historical[0]));w.writeheader();w.writerows(historical)
new=json.loads((D/'scenario.json').read_text());assert new["denominator"]==13
direct={"01-owner-requests","02-direct-owner","03-foreign-owner","04-wrong-price","09-key-mismatch","12-late-rollback","13-corrected-key"}
rows=[]
for x in new["case_units"]:
    rows.append({"case_id":x["id"],"actual_conventional":"EXECUTED","actual_native":"EXECUTED_PRIOR_RAW","behavioral_parity":"MATCHED_NORMALIZED","primary_class":"L2" if x["id"] in direct else "UNVERIFIED","class_reason":"Actual native declared direct path plus conventional equivalent." if x["id"] in direct else "Actual trusted external L4-design reference; no official managed extension level claim."})
assert len(rows)==len({r["case_id"] for r in rows})==13
n=collections.Counter(r["primary_class"] for r in rows);assert n=={"L2":7,"UNVERIFIED":6}
with (D/'new13-classified.csv').open('w',newline='') as f:
    w=csv.DictWriter(f,fieldnames=list(rows[0]));w.writeheader();w.writerows(rows)
summary={"historical":{"N":268,"actual_native":192,"managed_not_run":76,"classes":{k:h[k] for k in CLASSES}},"new_case_set":{"N":13,"actual_behavior_match":13,"classes":{k:n[k] for k in CLASSES}},"limits":"Disjoint classes only on these frozen representative sets. UNVERIFIED is level uncertainty including actual executed cases; no product-wide class or unsupported count inferred. No denominator merging, LOC or performance superiority claim."}
summary['historical']['observed_declarative_pct']=round(100*(h['L2']+h['L3'])/268,2)
summary['new_case_set']['observed_declarative_pct']=round(100*(n['L2']+n['L3'])/13,2)
(D/'classification-summary.json').write_text(json.dumps(summary,indent=2)+'\n')
print("CLASSIFIED exact historical 268 (164 L2,104 UNVERIFIED), separate13 (7 L2,6 UNVERIFIED), exact unique business IDs, run status preserved")
