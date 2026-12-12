// Read-only acceptance report. Run from any directory with Node.js 18+.
// node plan-docs/backend-capability/checklist-progress.mjs [--json | --self-test]
// This is backlog acceptance, NOT feature coverage or release readiness.
// Only DONE counts toward the displayed completion percentage. Never infer
// implementation completion from evidence-ledger prose or commit counts.
import { readFileSync } from "node:fs";

function summarize(source) {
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

try {
  const args=process.argv.slice(2);
  if(args.length>1||args.some(arg=>!["--json","--self-test"].includes(arg)))throw new Error("Usage: checklist-progress.mjs [--json | --self-test]");
  if(args[0]==="--self-test"){
    console.log("Self-tests passed: "+selfTest());
  }else{
    const source=readFileSync(new URL("./framework-completeness-checklist-2026-12-06.md",import.meta.url),"utf8");
    const report=summarize(source);
    if(args[0]==="--json")console.log(JSON.stringify(report,null,2));
    else{
      console.log("Accepted backlog: "+report.done+"/"+report.total+" ("+report.donePercent+"%)");
      console.log("Design resolutions (not implementation): "+report.resolvedByDesign);
      console.table(report.groups.map(g=>({group:g.id,total:g.total,...g.states})));
      console.log("State totals:",report.states);
      console.log("No acceptance, support, or release status is changed by this report.");
    }
  }
}catch(error){console.error(error.message);process.exitCode=1;}
