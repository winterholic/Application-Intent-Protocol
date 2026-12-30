#!/usr/bin/env python3
"""FINAL-17 feature-matrix.md 생성기.

사용: gen-matrix.py <repo> <logidx.json,...> <tasks.json> <csv107> <out.md> <eval-sha>
- ITEMS(matrix_data_*.py)의 자리표시자 {키/이름}을 CI 로그 색인(index-ci-logs.py 출력)으로 치환한다.
- 키 하나는 실행 목록(RUNS)의 우선순위 순서로 해석한다. 처음 결과가 있는 run을 쓴다.
"""
import csv, collections, json, os, re, subprocess, sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import matrix_data_1, matrix_data_2, matrix_data_3  # noqa: F401  (ITEMS 채움)
from matrix_data_1 import ITEMS
from matrix_data_audit import AUDIT, SUPPORT19

repo, idx_paths, tasks_path, csv_path, out_path, eval_sha = sys.argv[1:7]
index = {}
for p in idx_paths.split(","):
    index.update(json.load(open(p)))
tasks = {t["id"]: t for t in json.load(open(tasks_path))}

# 키 -> [(run id, head sha 앞 8자리, workflow, 결론, 메모)] 우선순위 순
RUNS = json.load(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "runs.json")))
KEYS = RUNS["keys"]
RUNINFO = RUNS["runs"]

def lookup(key, name):
    if key not in KEYS:
        return None
    for rid in KEYS[key]:
        rows = index.get(rid)
        if not rows:
            continue
        hit = [r for r in rows if os.path.basename(r[1]).removesuffix(".rs") == name]
        if not hit and name != "lib":
            hit = [r for r in rows if r[1] != "node" and name in r[2]]
        if name == "lib":
            hit = [r for r in rows if os.path.basename(r[1]) == "lib.rs"]
        if hit:
            c = collections.Counter(res for res in {(r[2], r[3]) for r in hit} for res in [res[1]])  # 같은 이름의 중복 실행은 한 번으로 센다
            return rid, c
    return None

missing = []
def sub(m):
    key, name = m.group(1), m.group(2)
    got = lookup(key, name)
    if not got and any(os.path.exists(os.path.join(repo, "product/tests", name + ext)) for ext in (".test.mjs", ".mjs", ".py", ".test.ts")):
        rid = KEYS[key][0]
        return f"`{name}` 단계 성공 [{RUNINFO[rid]['label']}]" if RUNINFO[rid]["conclusion"] == "success" else f"`{name}` 미실행 [{RUNINFO[rid]['label']}]"
    if not got:
        missing.append(f"{key}/{name}")
        return f"`{name}`[{key}: 결과 줄 없음]"
    rid, c = got
    info = RUNINFO[rid]
    parts = []
    if c.get("ok"): parts.append(f"{c['ok']} ok")
    if c.get("FAILED"): parts.append(f"{c['FAILED']} FAILED")
    if c.get("ignored"): parts.append(f"{c['ignored']} ignored")
    return f"`{name}` {'/'.join(parts)} [{info['label']}]"

def render(s):
    s = s.replace("}{", "}, {")
    return re.sub(r"\{(\w+)/([\w.:-]+)\}", sub, s)

NAMES = {1: "1 기본 경로 실검증", 2: "2 선택 기능 실검증", 3: "3 특정 어댑터만", 4: "4 확장으로 구현 가능",
         5: "5 외부 앱 조합 필요", 6: "6 구현됐으나 미검증", 7: "7 의도적 제외", 8: "8 실제 미구현"}

def esc(s):
    return s.replace("|", "\\|").replace("\n", " ")

# ---- 실행 목록
def changed_since(sha):
    try:
        out = subprocess.run(["git", "-C", repo, "diff", "--name-only", sha, eval_sha], capture_output=True, text=True, check=True).stdout.split("\n")
    except Exception:
        return "계산 불가"
    out = [f for f in out if f and not f.startswith(("plan-docs/", "docs/")) and not f.endswith(".md")]
    src = [f for f in out if re.match(r"(crates|spikes)/[^/]+/src/", f)]
    tests = [f for f in out if "/tests/" in f or f.startswith("product/tests/")]
    wf = [f for f in out if f.startswith(".github/")]
    other = [f for f in out if f not in src and f not in tests and f not in wf]
    head = ", ".join(sorted({f.split("/src/")[0] + "/src" for f in src})[:5])
    return f"src {len(src)}, tests {len(tests)}, workflow {len(wf)}, 기타 {len(other)}" + (f" (src: {head})" if head else "")

legend = ["| 키 | run id | workflow | head SHA | 결론 | 평가 SHA까지 비문서 변경 | 메모 |", "|---|---|---|---|---|---|---|"]
for rid, info in RUNINFO.items():
    legend.append(f"| {info['label']} | {rid} | {info['workflow']} | `{info['sha']}` | {info['conclusion']} | {changed_since(info['sha'])} | {esc(info.get('note',''))} |")

# ---- 126
by_cls = collections.Counter()
rows126 = ["| ID | 제목 | 체크리스트 | 분류 | 근거 | 주의·한계 |", "|---|---|---|---|---|---|"]
over = []
changed_cls = []
state_cls = collections.Counter()
for it in ITEMS:
    t = tasks[it["id"]]
    by_cls[it["cls"]] += 1
    state_cls[(t["status"], it["cls"])] += 1
    flag = " ⚠" if it["ov"] else ""
    rows126.append(f"| {it['id']} | {esc(t['title'])} | {t['status']} | {NAMES[it['cls']]}{flag} | {esc(render(it['ev']))} | {esc(render(it['cav']))} |")
    if it["ov"]:
        over.append(it)

# ---- 107
aud = list(csv.DictReader(open(csv_path)))
by_cls107 = collections.Counter()
rows107 = ["| ID | 기능 | 12-25 분류·레벨 | 연결 작업 | 재평가 | 근거·주의 |", "|---|---|---|---|---|---|"]
changed107 = []
for r in aud:
    c, note = AUDIT[r["id"]]
    by_cls107[c] += 1
    old = r["classification"]
    rows107.append(f"| {r['id']} | {esc(r['feature'])} | {old} {r['level']} | {r['currentTaskIds']} | {NAMES[c]} | {esc(render(note))} |")
    if (old == "BOUNDED_EXECUTED" and c >= 4) or (old in ("UNVERIFIED", "EXPLICITLY_EXCLUDED_GENERIC_SCOPE", "CANDIDATE_OR_TOOL_ONLY") and c <= 3) or (old == "DOCUMENTED_PATH_NOT_COMPLETE_EXECUTION" and c <= 3):
        changed107.append((r["id"], r["feature"], old, c))

# ---- 19
sup = []
for line in open(os.path.join(repo, "product/SUPPORT.md"), encoding="utf-8"):
    m = re.match(r"\| (\d+) \| (.+?) \| (?:\*\*)?(지원|조건부|제외)(?:\*\*)? \|", line)
    if m:
        sup.append((int(m.group(1)), m.group(2), m.group(3)))
by_cls19 = collections.Counter()
rows19 = ["| # | 후보 | SUPPORT.md 판정 | 재평가 | 1.0 제안 | 근거 | 비고 |", "|---|---|---|---|---|---|---|"]
for n, name, state in sup:
    c, ev, tier, note = SUPPORT19[n]
    by_cls19[c] += 1
    rows19.append(f"| {n} | {esc(name)} | {state} | {NAMES[c]} | {tier} | {esc(render(ev))} | {esc(render(note))} |")

doc = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "matrix-header.md.tmpl"), encoding="utf-8").read()
doc = doc.replace("@@EVAL@@", eval_sha)
doc = doc.replace("@@LEGEND@@", "\n".join(legend))
def count_table(counter, total):
    lines = ["| 분류 | 개수 |", "|---|---|"]
    for k in range(1, 9):
        lines.append(f"| {NAMES[k]} | {counter.get(k, 0)} |")
    lines.append(f"| 합계 | {total} |")
    return "\n".join(lines)
doc = doc.replace("@@COUNT126@@", count_table(by_cls, len(ITEMS)))
doc = doc.replace("@@COUNT107@@", count_table(by_cls107, len(aud)))
doc = doc.replace("@@COUNT19@@", count_table(by_cls19, len(sup)))
# 체크리스트 상태 x 분류
sc = ["| 체크리스트 상태 | " + " | ".join(NAMES[k].split(" ")[0] for k in range(1, 9)) + " | 합계 |", "|---|" + "---|" * 9]
for st in ("DONE", "RESOLVED_BY_DESIGN", "IN_PROGRESS", "BLOCKED_ENV"):
    cells = [str(state_cls.get((st, k), 0)) for k in range(1, 9)]
    sc.append(f"| {st} | " + " | ".join(cells) + f" | {sum(int(x) for x in cells)} |")
doc = doc.replace("@@STATE_CLS@@", "\n".join(sc))
doc = doc.replace("@@TABLE126@@", "\n".join(rows126))
doc = doc.replace("@@TABLE107@@", "\n".join(rows107))
doc = doc.replace("@@TABLE19@@", "\n".join(rows19))
ovl = ["| ID | 제목 | 체크리스트 | 재평가 | 이유 |", "|---|---|---|---|---|"]
for it in over:
    t = tasks[it["id"]]
    ovl.append(f"| {it['id']} | {esc(t['title'])} | {t['status']} | {NAMES[it['cls']]} | {esc(render(it['cav']))} |")
doc = doc.replace("@@TAIL@@", open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "matrix-tail.md.tmpl"), encoding="utf-8").read())
doc = doc.replace("@@OVERSTATED@@", "\n".join(ovl))
chg = ["| ID | 기능 | 12-25 분류 | 재평가 |", "|---|---|---|---|"] + [f"| {a} | {esc(b)} | {c} | {NAMES[d]} |" for a, b, c, d in changed107]
doc = doc.replace("@@CHANGED107@@", "\n".join(chg))
open(out_path, "w", encoding="utf-8").write(doc)
print("written", out_path, "126:", dict(by_cls), "107:", dict(by_cls107), "19:", dict(by_cls19), "overstated:", len(over), "107changed:", len(changed107))
print("missing placeholders:", missing)
