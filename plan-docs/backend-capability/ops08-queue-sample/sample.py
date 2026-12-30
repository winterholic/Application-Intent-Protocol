"""Opt-in synthetic operations sample: no route/exporter registration."""
import sys,os,json,math,subprocess
from decimal import Decimal
from pathlib import Path
STATUSES=("queued_ready","queued_delayed","queued_expired","queued_attempt_exhausted","running_reclaimable","running_leased","running_expired","running_attempt_exhausted","running_unknown","cancel_requested_due_cleanup","cancel_requested_leased","cancel_requested_unknown","succeeded","failed","cancelled","invalid_state")
def render(s):
    if type(s) is not dict or set(s)!={"observed_epoch","counts","ready_backlog","ready_present","oldest_ready_age_seconds"}:raise ValueError("invalid summary")
    counts=s["counts"]
    if type(counts) is not dict or set(counts)!=set(STATUSES) or any(type(x) is not int or x<0 for x in counts.values()):raise ValueError("invalid status/count")
    if counts["invalid_state"]!=0:raise ValueError("invalid persisted state")
    backlog=s["ready_backlog"];age=s["oldest_ready_age_seconds"];present=s["ready_present"]
    if type(backlog) is not int or backlog!=counts["queued_ready"]+counts["running_reclaimable"] or type(present) is not int or present!=int(backlog>0):raise ValueError("invalid backlog")
    if type(age) not in (int,float,Decimal) or not math.isfinite(age) or age<0 or (not backlog and age!=0):raise ValueError("invalid age")
    t=s["observed_epoch"]
    if type(t) not in (int,float,Decimal) or not math.isfinite(t):raise ValueError("invalid observation")
    lines=["# HELP aip_ops_sample_job_count Job rows by fixed aggregate state class.","# TYPE aip_ops_sample_job_count gauge"]
    lines += [f'aip_ops_sample_job_count{{status="{label}"}} {counts[label]}' for label in STATUSES]
    for metric,helptext,value in (
      ("ready_backlog","Rows matching JobStore claim eligibility, not acquired leases.",backlog),
      ("ready_present","One if any eligible row exists.",present),
      ("oldest_ready_age_seconds","Age since oldest currently eligible queue or reclaim timestamp; zero if no eligible rows.",age)):
        name="aip_ops_sample_"+metric
        lines += [f"# HELP {name} {helptext}",f"# TYPE {name} gauge",f"{name} {value}"]
    return "\n".join(lines)+"\n"
def sample():
    # Fixed isolated fixture, no arbitrary DSN/host/role CLI. Only column-granted reader.
    p=os.environ["PG_BIN"]+"/psql"
    raw=subprocess.check_output([p,"postgresql://sample_reader@127.0.0.1:55493/postgres","-X","-q","-A","-t","-v","ON_ERROR_STOP=1","-f",str(Path(__file__).with_name("sample.sql"))],text=True)
    return json.loads(raw,parse_float=Decimal)
if __name__=="__main__":
    s=sample(); Path(sys.argv[1]).write_text(json.dumps(s,default=str,sort_keys=True)+"\n") if len(sys.argv)==2 else None
    sys.stdout.write(render(s))
