#!/usr/bin/env python3
"""FINAL-17 support-proposal.md 생성기. 분류(1~8)를 4단계(지원/선택/실험/제외)로 접고 SUPPORT.md와의 차이를 적는다.

사용: gen-support.py <tasks.json> <out.md> <eval-sha>
"""
import json, os, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import matrix_data_1, matrix_data_2, matrix_data_3  # noqa: F401
from matrix_data_1 import ITEMS

tasks = {t["id"]: t for t in json.load(open(sys.argv[1]))}
out, eval_sha = sys.argv[2], sys.argv[3]
TIER = {1: "지원", 2: "선택", 3: "실험", 4: "제외", 5: "제외", 6: "실험", 7: "제외", 8: "제외"}
groups = {t: [] for t in ("지원", "선택", "실험", "제외")}
for it in ITEMS:
    if it["sub"] == "프로세스":
        continue
    groups[TIER[it["cls"]]].append(it)

def table(items, reason_col):
    lines = ["| ID | 항목 | 분류 | " + reason_col + " |", "|---|---|---|---|"]
    for it in items:
        lines.append(f"| {it['id']} | {tasks[it['id']]['title']} | {it['cls']} | {it['cav'].replace('|', '/').replace(chr(10), ' ') or '-'} |")
    return "\n".join(lines)

tmpl = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "support-proposal.md.tmpl"), encoding="utf-8").read()
tmpl = tmpl.replace("@@EVAL@@", eval_sha).replace("@@OV@@", str(len([i for i in ITEMS if i["ov"] and tasks[i["id"]]["status"] in ("DONE", "RESOLVED_BY_DESIGN")])))
for name, key in (("지원", "SUP"), ("선택", "OPT"), ("실험", "EXP"), ("제외", "EXC")):
    tmpl = tmpl.replace(f"@@{key}_COUNT@@", str(len(groups[name])))
tmpl = tmpl.replace("@@SUP@@", table(groups["지원"], "조건·한계"))
tmpl = tmpl.replace("@@OPT@@", table(groups["선택"], "켜는 조건·한계"))
tmpl = tmpl.replace("@@EXP@@", table(groups["실험"], "실험인 이유"))
tmpl = tmpl.replace("@@EXC@@", table(groups["제외"], "제외인 이유"))
open(out, "w", encoding="utf-8").write(tmpl)
print({k: len(v) for k, v in groups.items()})
