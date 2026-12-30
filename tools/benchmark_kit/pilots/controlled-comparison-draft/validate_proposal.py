"""Validate this non-executing comparison draft. Not a formal-plan compiler."""
import argparse
import itertools
import json
import subprocess
from pathlib import Path


def require(ok, message):
    if not ok:
        raise ValueError(message)


def validate(draft):
    require(draft["schema_version"] == 1, "proposal schema")
    require(draft["state"] == "PROPOSED_NOT_APPROVED" and
            draft["execution_authorized"] is False and draft["approval_reference"] is None,
            "draft must not authorize execution")
    require(draft["actual_runs"] == 0 and draft["final_plan_digest"] is None and
            draft["gate_G6"] == "UNVERIFIED", "draft cannot claim execution or gate result")
    require(draft["public_main_sha"] == "0b827ca350e509fdb272df06540fbd1a1e5b8be4",
            "public source pin mismatch")
    for key, sha in draft["public_blob_pins"].items():
        require(isinstance(key,str) and len(sha)==40 and all(x in "0123456789abcdef" for x in sha),
                "invalid public Git blob pin")
    m=draft["matrix"]
    require(m["domains"]==["S04","S06"] and m["modes"]==["native","integration"]
            and m["phases"]==["initial","change1","change2"], "fixed public sample changed")
    require(m["repetitions_per_cell"]==3 and type(m["repetitions_per_cell"]) is int,
            "fixed proposed repetition count")
    require(m["autofill_missing_as"]=="NOT_RUN" and
            m["reuse_exploratory_implementations"] is False and m["reuse_exploratory_results"] is False,
            "missing-slot or independent-session policy changed")
    frameworks=m["frameworks"]; models=m["model_families"]
    require([(f["slot"],f["role"],f["product"]) for f in frameworks]==
            [("aip","candidate","AIP"),("fastapi","baseline","FastAPI")], "comparator role or product mismatch")
    require([f["slot"] for f in models]==["family-A","family-B"], "two model family slots required")
    open_fields=[]
    for group,name,fields in (
       (frameworks,"framework",("version","source_sha","lock_sha256","install_receipt")),
       (models,"model",("family","provider","model_id","immutable_revision","configuration_sha256"))):
        for item in group:
            for field in fields:
                require(item[field] is None, "draft cannot assert selected identities")
                open_fields.append(f"{name}.{item['slot']}.{field}")
    slots=["/".join((domain,mode,framework["slot"],model["slot"],str(rep)))
           for domain,mode,framework,model,rep in itertools.product(
              m["domains"],m["modes"],frameworks,models,range(1,4))]
    require(len(slots)==len(set(slots))==48, "fixed attempt denominator")
    budget=draft["proposed_budget"]
    require(set(budget["per_phase"])==set(m["phases"]), "phase budget coverage")
    for phase in m["phases"]:
        values=budget["per_phase"][phase]
        require(set(values)=={"wall_seconds","input_tokens","output_tokens"} and
                all(type(x) is int and x>0 for x in values.values()), "positive integral budget required")
    require(budget["additional_paid_tools"] is False and budget["total_spend_cap"] is None and
            budget["currency"] is None and budget["actual_budget_approval"] is None,
            "draft cannot assert spending approval")
    for key in ("total_spend_cap","currency","actual_budget_approval"):
        open_fields.append("budget."+key)
    pilot=budget["optional_initial_pilot"]
    require(pilot["execution_authorized"] is False and pilot["reuse_as_formal_result"] is False
            and pilot["attempts"]==len(pilot["cells"])*len(pilot["frameworks"])*len(pilot["model_family_slots"])*pilot["repetitions"],
            "pilot must remain separate and unapproved")
    for section,keys in (
        ("environment",("os_arch","execution_image_digest","cpu_limit","memory_limit_mib","disk_limit_mib",
                        "postgres_version","postgres_image_digest","database_settings_digest")),
        ("transport",("driver_sha256",)),
        ("fixture_infrastructure",("fixture_archive_sha256","fixture_provider_version","clock_protocol_sha256")),
        ("tooling",("documentation_snapshot_sha256","toolchain_lock_sha256")),
        ("independence",("randomized_attempt_order_seed","holdout_commitment","holdout_oracle_mutation_review_receipt","independent_reviewer"))):
        for field in keys:
            require(draft["conditions"][section][field] is None,"draft cannot claim finalized conditions")
            open_fields.append(f"{section}.{field}")
    require(draft["accounting"]["direct_categories"]==["declaration","configuration","application","extension","gateway","migration","operations"] and
            draft["accounting"]["separate_categories"]==["generated","vendor","lockfile","test"], "all app code must be accounted")
    t=draft["proposed_targets"]
    require(t["state"]=="PROPOSED" and t["target_approval"] is None and t["performance_gate_approval"] is None,
            "draft cannot assert target approval")
    require(tuple(t[k] for k in ("direct_loc_reduction","token_reduction","initial_time_reduction","change_effort_reduction","ordinary_ux0_3","required_assertions"))==
            (.70,.50,.50,.70,.85,1.0),"canonical target proposals changed")
    open_fields.extend(["targets.target_approval","targets.performance_gate_approval","final_plan_digest","approval_reference"])
    caps={k:sum(v[k] for v in budget["per_phase"].values()) for k in ("wall_seconds","input_tokens","output_tokens")}
    return {"state":"PROPOSED_NOT_APPROVED","expected_attempts":len(slots),"expected_phase_slots":len(slots)*3,
            "attempt_ids":slots,"actual_runs":0,"formal_execution_ready":False,
            "per_attempt_proposed_caps":caps,
            "aggregate_proposed_caps":{k:v*len(slots) for k,v in caps.items()},
            "unresolved_fields":open_fields,"gate_G6":"UNVERIFIED"}


def verify_public_pins(draft, repo):
    for path, expected in draft["public_blob_pins"].items():
        actual = subprocess.check_output(
            ["git", "-C", str(repo), "rev-parse", draft["public_main_sha"] + ":" + path],
            text=True).strip()
        require(actual == expected, "public blob pin mismatch: " + path)


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("proposal",type=Path)
    p.add_argument("--repo",type=Path,help="Verify pinned public Git blob identities only")
    args=p.parse_args()
    try:
        draft=json.loads(args.proposal.read_text())
        result=validate(draft)
        if args.repo:
            verify_public_pins(draft,args.repo)
            result["public_blob_pins_verified"]=len(draft["public_blob_pins"])
        print(json.dumps(result,indent=2))
    except (ValueError,KeyError,TypeError,OSError,subprocess.CalledProcessError) as error:
        raise SystemExit(f"Draft rejected: {error}")

if __name__=="__main__":main()
