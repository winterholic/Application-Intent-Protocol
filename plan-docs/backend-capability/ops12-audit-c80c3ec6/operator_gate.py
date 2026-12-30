"""Read-only, pinned historical/candidate evidence report. Never an authorization gate."""
import argparse, collections, hashlib, json, pathlib, re
BASE=pathlib.Path(__file__).resolve().parent
CURRENT="c80c3ec61495029ef95433f94e0b7a73ed75c823"
RC="b6e1d3a59c495b2a364023bc74a9f21baa1864ac"
JOBS={"semantic":(159420233556,"semantic-conformance"),"sdk":(159420233066,"sdk-semantic-e2e"),"deploy":(159420233197,"deploy-checks"),"worker":(159420232964,"worker-jobs-linux"),"package":(159420233234,"app-packages"),"consumer":(159420232240,"independent-consumer-rc"),"concurrency":(159420233159,"concurrency-contracts"),"mac":(159420233296,"macos-platform-tests")}
PRODUCT_STEPS={"semantic":{10,11},"sdk":{10},"deploy":{9,11,12},"worker":{12,14},"package":{8,9},"consumer":{9},"concurrency":{6},"mac":{7}}
REVIEWED_ROW_STEPS={1: ['semantic:11'], 2: ['semantic:11', 'sdk:10'], 3: ['semantic:10', 'semantic:11'], 4: ['semantic:11', 'sdk:10'], 5: ['semantic:11', 'sdk:10'], 6: ['semantic:11', 'deploy:9'], 7: ['sdk:10'], 8: ['deploy:11', 'deploy:12', 'semantic:11'], 9: ['semantic:10'], 10: ['semantic:10', 'semantic:11', 'sdk:10'], 11: ['semantic:11', 'concurrency:6'], 12: ['worker:14', 'semantic:11'], 13: [], 14: ['semantic:11', 'sdk:10'], 15: ['package:9', 'consumer:9'], 16: ['worker:12', 'worker:14', 'mac:7'], 17: ['worker:14'], 18: [], 19: ['package:8', 'consumer:9', 'worker:14']}
def require(ok,msg):
    if not ok: raise ValueError(msg)
def unique_pairs(pairs):
    d={}
    for k,v in pairs:
        require(k not in d, "duplicate JSON key")
        d[k]=v
    return d
def load(path):
    return json.loads(path.read_text(),object_pairs_hook=unique_pairs)
def blob(data):
    return hashlib.sha1(b"blob "+str(len(data)).encode()+b"\0"+data).hexdigest()
def read(base,path,expected):
    require(re.fullmatch("[0-9a-f]{40}",expected or ""),f"missing pin {path}")
    f=base/path
    require(f.resolve().is_relative_to(base.resolve()) and f.is_file() and not f.is_symlink(),f"invalid source {path}")
    data=f.read_bytes()
    require(blob(data)==expected,f"blob mismatch {path}")
    return data.decode()
def table(text):
    result={}
    for line in text.splitlines():
        if re.match(r"^\| \d+ \|",line):
            cells=[x.strip() for x in line.strip("|").split("|")]
            i=int(cells[0]); require(i not in result,"duplicate support row")
            result[i]=cells
    require(set(result)==set(range(1,20)),"formal row IDs differ")
    return result
def evaluate(pins,obs,rows,base=BASE):
    require(pins["sha"]["current"]==CURRENT and pins["sha"]["rc33"]==RC,"source SHA mismatch")
    sources={p:read(base/"source",p,h) for p,h in pins["currentSources"].items()}
    workflows={p:read(base/"historical",p,h) for p,h in pins["historicalWorkflows"].items()}
    support=table(sources["product/SUPPORT.md"])
    audit=table(sources["plan-docs/reviews/2026-11-21-1.0-release-audit.md"])
    require(len(rows)==19 and {r[0] for r in rows}==set(support),"missing or duplicated row")
    require(obs["run"]["id"]==51580236477 and obs["run"]["sha"]==RC and obs["run"]["status"]=="completed" and obs["run"]["conclusion"]=="failure","historical run is not observed RC33 failure")
    jobs={j["id"]:j for j in obs["jobs"]}
    require(len(jobs)==25==len(obs["jobs"]),"job count mismatch")
    require(all(j["head_sha"]==RC and j["status"]=="completed" for j in jobs.values()),"wrong job SHA/status")
    counts=collections.Counter(j["conclusion"] for j in jobs.values())
    require(counts=={"success":21,"failure":3,"skipped":1},"historical conclusions changed")
    require(all(jobs[i]["conclusion"]=="failure" for i in [159420232662,159420232914,159434358620]),"required failures missing")
    artifacts=[a for a in obs["artifacts"] if a["id"]==17767475880]
    require(len(artifacts)==1,"release-gate artifact metadata absent")
    art=artifacts[0]
    require(art["workflow_run"]["id"]==51580236477 and art["workflow_run"]["head_sha"]==RC and art["name"]=="aip-release-gate-"+RC and art["size_in_bytes"]==79957 and not art["expired"],"artifact provenance mismatch")
    scans=obs["currentRuns"]
    require(len(scans)==5 and {x["event"] for x in scans}=={"push","pull_request","workflow_dispatch","workflow_call","schedule"} and all(not x["runs"] and not x["error"] for x in scans),"current exact-ref observations changed or incomplete; re-audit")
    out=[]
    for i,verdict,refs,paths,receipts,scope in sorted(rows):
        require(support[i][2].replace("*","")==verdict and verdict in audit[i][3],f"policy mismatch row {i}")
        require(bool(scope) and bool(paths),f"missing scope/source {i}")
        require((i in (13,18)) == (not refs),f"row {i} missing historical product reference or unsupported inference")
        require(refs==REVIEWED_ROW_STEPS[i],f"unreviewed row-to-step mapping {i}")
        steps=[]
        for ref in refs:
            key,n=ref.split(":"); require(key in PRODUCT_STEPS and int(n) in PRODUCT_STEPS[key],f"non-product or unreviewed step {ref}"); job_id,name=JOBS[key]; j=jobs[job_id]
            s=[x for x in j["steps"] if x["number"]==int(n)]
            require(j["conclusion"]=="success" and len(s)==1 and s[0]["conclusion"]=="success" and s[0]["status"]=="completed",f"unsuccessful step {ref}")
            workflow=".github/workflows/"+name+".yml"
            require("name: "+s[0]["name"] in workflows[workflow],f"step not in exact workflow {ref}")
            steps.append({"job":job_id,"step":int(n),"name":s[0]["name"],"workflow":workflow,"blob":pins["historicalWorkflows"][workflow]})
        p={path:pins["treeSources"][path] for path in paths}
        require(all(v["current"] and v["rc33"] for v in p.values()),f"missing tree pin row {i}")
        r={}
        for receipt in receipts:
            matches=[x for x in sources if x.endswith(receipt+"-2026-12-25.md") or x.endswith(receipt+".md")]
            require(len(matches)==1,f"receipt not pinned {receipt}")
            r[matches[0]]=pins["currentSources"][matches[0]]
        out.append({"id":i,"feature":support[i][1],"verdict":verdict,"formalConditions":support[i][3:],"auditEvidence":audit[i][2:],"historicalProductSteps":steps,"historicalClassification":"excluded_not_supported" if i==13 else "missing_product_execution_engine_only" if i==18 else "historical_successful_job_step_not_current_candidate","treeSourcePins":p,"boundedReceiptDocuments":r,"currentClassification":"excluded" if i==13 else "exact_current_full_product_not_established","boundary":scope})
    require(collections.Counter(x["verdict"] for x in out)=={"지원":11,"조건부":7,"제외":1},"formal counts changed")
    return {"reportType":"read_only_non_authorizing","current":CURRENT,"rc33":RC,"treePins":pins["trees"],"formalCounts":{"supported":11,"conditional":7,"excluded":1},"historicalJobCounts":dict(counts),"historicalArtifact":{"id":art["id"],"name":art["name"],"metadataOnly":True,"releaseGateFailed":True},"currentExactCandidateCI":"none_observed_across_five_events","olderNativeArtifact":pins["nativeArtifact"],"rows":out,"releaseStatus":"RELEASE_BLOCKED","releaseAuthorized":False}
def main():
    p=argparse.ArgumentParser(); p.add_argument("--directory",type=pathlib.Path,default=BASE); args=p.parse_args()
    b=args.directory.resolve(); print(json.dumps(evaluate(load(b/"pins.json"),load(b/"rc33-observation.json"),load(b/"rows.json"),b),ensure_ascii=False,sort_keys=True,indent=2))
if __name__=="__main__": main()
