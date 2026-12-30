"""Use exact shared Teamdocs independent effect vectors, never observed response."""
import sys,json
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parent.parent))
from contract import CASES,seed,effect
assert json.loads(Path(__file__).resolve().parent.parent.joinpath("cases.json").read_text())["cases"]==CASES
s=seed();result={"initial":s,"cases":[]}
for c in CASES:
    s=effect(s,c["effect"])
    result["cases"].append({"request":c,"state":s})
Path(__file__).with_name("expected.json").write_text(json.dumps(result,indent=2))
