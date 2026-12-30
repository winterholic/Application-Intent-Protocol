// Read-only acceptance report. Run from any directory with Node.js 18+.
// node plan-docs/backend-capability/checklist-progress.mjs [--json | --self-test]
// This is backlog acceptance, NOT feature coverage or release readiness.
// Only DONE counts toward the displayed completion percentage. Never infer
// implementation completion from evidence-ledger prose or commit counts.
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

export function summarize(source) {
  const lines=source.split(/\r?\n/);
  const start=lines.findIndex(line=>line.startsWith("## 3. "));
  const end=lines.findIndex((line,i)=>i>start&&/^## /.test(line));
  if(start<0||end<0)throw new Error("Missing checklist section boundaries");
  const states=["OPEN","IN_PROGRESS","IMPLEMENTED_UNVERIFIED","BLOCKED_DECISION","BLOCKED_ENV","VERIFIED_PENDING_REVIEW","DONE","RESOLVED_BY_DESIGN"];
  const fresh=()=>Object.fromEntries(states.map(state=>[state,0]));
  const groups=[],ids=new Set(),totals=fresh(),items=[];
  let group;
  for(const line of lines.slice(start+1,end)){
    const heading=line.match(/^### ([A-Z]+)\. .+ \((\d+)개\)$/);
    if(heading){
      if(groups.some(g=>g.id===heading[1]))throw new Error("Duplicate group: "+heading[1]);
      group={id:heading[1],expected:Number(heading[2]),total:0,states:fresh()};
      groups.push(group);continue;
    }
    if(!/^\s*-\s+\[[ xX]\]/.test(line))continue;
    const row=line.match(/^- \[([ x])\] \*\*([A-Z]+-\d+(?:-[A-Z0-9]+)?) \[P[0-3]\] (.+) \[([A-Z_]+)\]\*\*/);
    if(!row||!group)throw new Error("Invalid checklist row: "+line.slice(0,120));
    const [,check,id,title,state]=row;
    if(!id.startsWith(group.id+"-"))throw new Error("Wrong group: "+id);
    if(ids.has(id))throw new Error("Duplicate ID: "+id);
    if(!states.includes(state))throw new Error("Unknown state: "+id+" "+state);
    if((check==="x")!==["DONE","RESOLVED_BY_DESIGN"].includes(state))throw new Error("Checkbox/state mismatch: "+id);
    ids.add(id);group.total++;group.states[state]++;totals[state]++;
    items.push({id,title,state});
  }
  if(!groups.length||!items.length)throw new Error("Empty checklist");
  for(const g of groups)if(g.total!==g.expected)throw new Error("Group count mismatch: "+g.id+" "+g.total+"/"+g.expected);
  const total=items.length;
  return {total,done:totals.DONE,donePercent:Number((100*totals.DONE/total).toFixed(1)),resolvedByDesign:totals.RESOLVED_BY_DESIGN,states:totals,groups,items};
}


function expectedAuditIds(){
  return Object.entries({A:12,B:11,C:13,D:12,E:9,F:11,G:9,H:7,I:11,J:10,K:2})
    .flatMap(([prefix,count])=>Array.from({length:count},(_,i)=>prefix+String(i+1).padStart(2,"0")));
}

function expandWorkIds(value,known){
  const result=new Set();
  for(const segment of value.split(",")){
    const m=segment.trim().match(/^([A-Z]+)-(\d{2}(?:~\d{2})?(?:\/\d{2}(?:~\d{2})?)*)$/);
    if(!m)throw new Error("Invalid work mapping: "+segment);
    for(const part of m[2].split("/")){
      const [first,last=first]=part.split("~").map(Number);
      if(first<1||last<first)throw new Error("Invalid work range: "+part);
      for(let n=first;n<=last;n++){
        const id=m[1]+"-"+String(n).padStart(2,"0");
        if(!known.has(id))throw new Error("Unknown mapped work ID: "+id);
        if(result.has(id))throw new Error("Duplicate mapped work ID: "+id);
        result.add(id);
      }
    }
  }
  return [...result];
}

export function summarizeAudit(source,items){
  const lines=source.split(/\r?\n/);
  const start=lines.findIndex(line=>line.startsWith("## 4-A. "));
  const evidenceStart=lines.findIndex((line,i)=>i>start&&line.startsWith("### 4-A-1. "));
  const end=lines.findIndex((line,i)=>i>evidenceStart&&line.startsWith("## "));
  if(start<0||evidenceStart<0||end<0)throw new Error("Missing audit section boundaries");
  const expected=new Set(expectedAuditIds()),known=new Set(items.map(item=>item.id));
  const evidence=new Map(),rows=new Map(),used=new Set();
  const cells=line=>line.slice(1,-1).split("|").map(cell=>cell.trim());
  for(const line of lines.slice(evidenceStart+1,end)){
    if(!/^\| V/.test(line))continue;
    if(!line.endsWith("|"))throw new Error("Malformed evidence row");
    const [id,sha,link,tests,passed,limits,...extra]=cells(line);
    if(extra.length||!/^V\d{2,}$/.test(id)||!/^`[a-f0-9]{40}`$/.test(sha??"")||!tests||!passed||!limits)throw new Error("Malformed evidence row: "+id);
    const job=link?.match(/^\[(\d+)\]\(https:\/\/github\.com\/winterholic\/Application-Intent-Protocol\/actions\/runs\/(\d+)\/job\/(\d+)\)$/);
    if(!job||job[1]!==job[3])throw new Error("Invalid job reference: "+id);
    if(evidence.has(id))throw new Error("Duplicate evidence ID: "+id);
    evidence.set(id,{id,sha:sha.slice(1,-1),run:job[2],job:job[3],tests,passed,limits});
  }
  for(const line of lines.slice(start+1,evidenceStart)){
    if(!/^\| [A-Z]\d/.test(line))continue;
    if(!line.endsWith("|"))throw new Error("Malformed audit row");
    const [id,feature,historical,work,state,...extra]=cells(line);
    if(extra.length||!feature||!historical||!work||!state||!expected.has(id))throw new Error("Invalid audit row: "+id);
    if(rows.has(id))throw new Error("Duplicate audit ID: "+id);
    const workIds=expandWorkIds(work,known);
    const refs=[...new Set(state.match(/\bV\d+\b/g)??[])];
    const linked=state.startsWith("부분 실행 증거: ");
    if((linked&&!refs.length)||(!linked&&state!=="미검증"))throw new Error("Invalid audit evidence state: "+id);
    for(const ref of refs){
      if(!evidence.has(ref))throw new Error("Unknown evidence reference: "+id+" "+ref);
      used.add(ref);
    }
    rows.set(id,{id,feature,historical,workIds,evidenceIds:refs,state:linked?"PARTIAL_EVIDENCE":"UNVERIFIED"});
  }
  for(const id of expected)if(!rows.has(id))throw new Error("Missing audit ID: "+id);
  for(const id of evidence.keys())if(!used.has(id))throw new Error("Unreferenced evidence ID: "+id);
  const linked=[...rows.values()].filter(row=>row.state==="PARTIAL_EVIDENCE").length;
  return {total:rows.size,linked,unverified:rows.size-linked,evidenceGroups:evidence.size,rows:[...rows.values()],evidence:[...evidence.values()]};
}

function auditSelfTest(){
  const ids=expectedAuditIds();
  const sha="a".repeat(40);
  const evidenceRow="| V01 | "+String.fromCharCode(96)+sha+String.fromCharCode(96)+" | [2](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/1/job/2) | test.rs | test passed | fixture only |";
  const first="| A01 | feature | old | G-01~02 | 부분 실행 증거: V01 — partial |";
  const unverified="| A02 | feature | old | G-01 | 미검증 |";
  const valid=["## 4-A. mapping",first,...ids.slice(1).map(id=>unverified.replace("A02",id)),"### 4-A-1. evidence",evidenceRow,"## 5. next"].join("\n");
  const items=[{id:"G-01"},{id:"G-02"}];
  const parsed=summarizeAudit(valid,items);
  if(parsed.total!==107||parsed.linked!==1||parsed.unverified!==106||parsed.evidenceGroups!==1||parsed.rows[0].workIds.length!==2||parsed.evidence[0].sha!==sha)throw new Error("Incorrect audit aggregation");
  const cases=[
    ["missing",valid.replace(unverified+"\n","")],
    ["duplicate",valid.replace(unverified,first)],
    ["unknown audit",valid.replace("A02","A99")],
    ["unknown work",valid.replace("G-01~02","G-01~03")],
    ["duplicate work",valid.replace("G-01~02","G-01/01")],
    ["reversed range",valid.replace("G-01~02","G-02~01")],
    ["unknown evidence",valid.replace("V01 — partial","V99 — partial")],
    ["missing reference",valid.replace("V01 — partial","partial")],
    ["unknown state",valid.replace("미검증","완료")],
    ["duplicate evidence",valid.replace(evidenceRow,evidenceRow+"\n"+evidenceRow)],
    ["unused evidence",valid.replace(evidenceRow,evidenceRow+"\n"+evidenceRow.replace("V01","V02"))],
    ["bad sha",valid.replace(sha,"abc")],
    ["mismatched job",valid.replace("[2](","[3](")],
    ["missing boundary",valid.replace("### 4-A-1.","### OTHER.")],
  ];
  for(const [name,input] of cases){
    let rejected=false;try{summarizeAudit(input,items)}catch{rejected=true}
    if(!rejected)throw new Error("Expected audit rejection: "+name);
  }
  return cases.length+1;
}

function selfTest(){
  const valid="## 3. checklist\n### G. Example (2개)\n- [x] **G-01 [P0] accepted [DONE]** — evidence\n- [ ] **G-02 [P1] waiting [IMPLEMENTED_UNVERIFIED]** — source\n## 4. measurement\n- [x] **G-99 [P0] ledger [DONE]**";
  const report=summarize(valid);
  if(report.total!==2||report.done!==1||report.donePercent!==50||report.states.IMPLEMENTED_UNVERIFIED!==1)throw new Error("Incorrect status aggregation");
  const resolved=summarize(valid.replace("[IMPLEMENTED_UNVERIFIED]","[RESOLVED_BY_DESIGN]").replace("- [ ] **G-02","- [x] **G-02"));
  if(resolved.done!==1||resolved.resolvedByDesign!==1)throw new Error("Design resolution counted as implementation");
  for(const [name,input] of [
    ["duplicate",valid.replace("G-02","G-01")],
    ["mismatch",valid.replace("[x] **G-01","[ ] **G-01")],
    ["count",valid.replace("(2개)","(3개)")],
    ["state",valid.replace("[IMPLEMENTED_UNVERIFIED]","[UNKNOWN]")],
    ["group",valid.replace("G-02","DATA-02")],
    ["boundary",valid.replace("## 4.","### 4.")],
    ["malformed",valid.replace("[P1]","[P9]")],
  ]){
    let rejected=false;try{summarize(input)}catch{rejected=true}
    if(!rejected)throw new Error("Expected rejection: "+name);
  }
  return 9;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
try {
  const args=process.argv.slice(2);
  if(args.length>1||args.some(arg=>!["--json","--self-test"].includes(arg)))throw new Error("Usage: checklist-progress.mjs [--json | --self-test]");
  if(args[0]==="--self-test"){
    console.log("Self-tests passed: "+(selfTest()+auditSelfTest()));
  }else{
    const source=readFileSync(new URL("./framework-completeness-checklist-2026-12-06.md",import.meta.url),"utf8");
    const report=summarize(source);
    report.audit=summarizeAudit(source,report.items);
    if(args[0]==="--json")console.log(JSON.stringify(report,null,2));
    else{
      console.log("Accepted backlog: "+report.done+"/"+report.total+" ("+report.donePercent+"%)");
      console.log("Design resolutions (not implementation): "+report.resolvedByDesign);
      console.table(report.groups.map(g=>({group:g.id,total:g.total,...g.states})));
      console.log("State totals:",report.states);
      console.log("Historical audit: "+report.audit.linked+"/"+report.audit.total+" partial evidence links; "+report.audit.unverified+" unverified; "+report.audit.evidenceGroups+" evidence groups.");
      console.log("No acceptance, support, or release status is changed by this report.");
    }
  }
}catch(error){console.error(error.message);process.exitCode=1;}
}
