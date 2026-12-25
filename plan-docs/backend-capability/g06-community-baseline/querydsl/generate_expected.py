"""Derive Java expected vectors from unchanged Python common contract, never observed responses."""
import sys,json
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parent.parent))
from contract import CASES,seed,expected_effect
s=seed();result={"initial":s,"cases":[]}
for c in CASES:
    s=expected_effect(s,c["effect"])
    result["cases"].append({"request":c,"state":s})
Path(__file__).with_name("expected.json").write_text(json.dumps(result,indent=2))
