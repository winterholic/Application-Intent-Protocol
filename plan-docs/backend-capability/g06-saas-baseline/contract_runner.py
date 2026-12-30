"""Framework-neutral request/action/oracle contract for G06, no FastAPI dependency."""
import copy,json
from pathlib import Path
CASES=json.loads(Path(__file__).with_name("cases.json").read_text())["cases"]
EXPECTED_IDS=tuple(c["id"] for c in CASES)
# Expected independent seed and state transitions, not inferred from responses.
def seed():
    return {"orgs":[{"id":1,"name":"Acme"},{"id":2,"name":"Globex"}],
            "users":[dict(id=i,org=o,name=n,email=e,role=r) for i,o,n,e,r in [(1,1,"Alice","alice@acme.test","OWNER"),(2,1,"Bob","bob@acme.test","MEMBER"),(3,1,"Vera","vera@acme.test","VIEWER"),(4,2,"Carol","carol@globex.test","ADMIN"),(5,2,"Dave","dave@globex.test","MEMBER")]],
            "projects":[dict(id=1,org=2,name="Globex roadmap",status="ACTIVE",owner=4,version=0)],
            "tasks":[dict(id=1,org=2,project=1,title="globex-secret-task",description="confidential",assignee=5,creator=4,status="TODO",priority=3,version=0)],
            "receipts":0}
def expected_effect(state,effect):
    s=copy.deepcopy(state)
    if effect=="project": s["projects"].append(dict(id=2,org=1,name="Launch",status="ACTIVE",owner=1,version=0))
    elif effect=="task": s["tasks"].append(dict(id=2,org=1,project=2,title="write spec",description="first draft",assignee=2,creator=2,status="TODO",priority=1,version=0))
    elif effect=="edit-1": s["tasks"][1].update(title="v2",version=1)
    elif effect=="edit-2": s["tasks"][1].update(priority=5,assignee=None,version=2)
    elif effect=="edit-receipt": s["tasks"][1].update(description="replayed",version=3);s["receipts"]=1
    elif effect!="none": raise AssertionError(f"unknown case effect {effect}")
    return s


def run_cases(request, oracle, cases=CASES):
    """request(case)->(HTTP status, normalized JSON), oracle()->full ordered rows/count."""
    ids=[c["id"] for c in cases]
    if len(ids)!=19 or len(set(ids))!=19 or tuple(ids)!=EXPECTED_IDS:
        raise AssertionError("missing/duplicate case IDs")
    expected=seed()
    if oracle()!=expected:
        raise AssertionError("initial seed differs")
    results=[]
    for case in cases:
        status,body=request(case)
        expected=expected_effect(expected,case["effect"])
        actual=oracle()
        if status!=case["status"]: raise AssertionError((case["id"],"status",status,case["status"]))
        if body!=case["body"]: raise AssertionError((case["id"],"body",body,case["body"]))
        if actual!=expected: raise AssertionError((case["id"],"state differs"))
        results.append(case["id"])
        print("PASS",case["id"],"http+body+full-business-state",flush=True)
    return results
