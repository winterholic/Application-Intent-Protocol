// Read-only RC-01 structural audit. Does not grant acceptance or execute product tests.
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { resolve } from 'node:path';
function audit({check,cross,matrix}){
  const errors=[];
  const fail=m=>errors.push(m);
  const rows=s=>s.split(/\r?\n/).filter(x=>/^\| [A-Z]+-\d+ \|/.test(x)).map(x=>x.split("|").slice(1,-1).map(y=>y.trim()));
  const section=(s,start,end)=>{const a=s.indexOf(start),b=s.indexOf(end,a+start.length);if(a<0||b<0){fail("missing section: "+start);return "";}return s.slice(a,b);};
  const index=(rs,label)=>{const m=new Map();for(const row of rs){if(m.has(row[0]))fail(label+": duplicate "+row[0]);m.set(row[0],row);}return m;};
  const expected=(groups)=>new Set(Object.entries(groups).flatMap(([g,n])=>Array.from({length:n},(_,i)=>g+"-"+String(i+1).padStart(2,"0"))));
  const same=(actual,wanted,label)=>{for(const id of wanted)if(!actual.has(id))fail(label+": missing "+id);for(const id of actual.keys())if(!wanted.has(id))fail(label+": unexpected "+id);};
  const oldExpected=expected({G:7,DATA:24,SEC:14,EXEC:12,JOB:12,HTTP:12,RT:14,OPS:12,DX:8,APP:11});
  const newExpected=expected({PHI:3,CLEAN:4,ARCH:5,LANG:4,DEFAULT:4,DATA:8,AUTH:5,SEC:4,HTTP:7,BIZ:4,FLOW:4,JOB:4,CACHE:3,RT:4,FILE:3,INT:5,EXT:4,SDK:4,AI:4,DX:4,OPS:6,BENCH:5,RC:5});
  const tasks=index(rows(section(check,"## 작업 목록","## 초기 수용 의존성")),"checklist");
  const historical=index(rows(section(matrix,"## 5. 126개 작업 표","## 6. 107개 감사 항목 표")),"historical matrix");
  const mappings=index(rows(section(cross,"| 기존 ID |","## 기존 행에 직접 대응하지 않는 신규 항목")),"crosswalk");
  same(tasks,newExpected,"checklist");same(historical,oldExpected,"historical matrix");same(mappings,oldExpected,"crosswalk");
  const states=new Set(["BASELINE_REVIEW","TODO","IN_PROGRESS","IMPLEMENTED_UNVERIFIED","VERIFIED_PENDING_REVIEW","DONE","BLOCKED_DECISION","BLOCKED_ENV","STALE","DEFERRED_APPROVED"]);
  const priorityCounts={},statusCounts={},p0Counts={},reverse=new Map([...tasks.keys()].map(id=>[id,[]]));
  for(const [id,row] of tasks){const priority=row[1],status=row[5];if(row.length!==6||!["P0","P1","P2"].includes(priority)||!states.has(status)||row.slice(2,5).some(value=>!value))fail("invalid checklist row: "+id);priorityCounts[priority]=(priorityCounts[priority]||0)+1;statusCounts[status]=(statusCounts[status]||0)+1;if(priority==="P0")p0Counts[status]=(p0Counts[status]||0)+1;}
  for(const [key,value] of Object.entries({P0:73,P1:27,P2:3}))if(priorityCounts[key]!==value)fail("priority denominator changed: "+key);
  for(const [id,row] of mappings){const h=historical.get(id);if(row.length!==4||!h||h[2]!==row[1]||h[3]!==row[2])fail("historical status/class mismatch: "+id);const targets=(row[3]||"").split(",").map(s=>s.trim());if(new Set(targets).size!==targets.length)fail("duplicate mapping: "+id);for(const target of targets){if(!reverse.has(target))fail("unknown new target: "+target);else reverse.get(target).push(id);}}
  const declared=section(cross,"## 기존 행에 직접 대응하지 않는 신규 항목","## 다음 수용 검토").match(/\b[A-Z]+-\d+\b/g)||[];
  if(new Set(declared).size!==declared.length)fail("duplicate unmapped declaration");
  const unmapped=[...reverse].filter(([,ids])=>!ids.length).map(([id])=>id);
  same(new Set(declared),new Set(unmapped),"unmapped disposition");
  const graph=new Map();
  const g=section(check,"## 초기 수용 의존성","### 첫 실행");
  for(const line of g.split(/\r?\n/)){const m=line.match(/^([A-Z]+-\d+):\s*(.*)$/);if(!m)continue;const [,id,tail]=m;if(graph.has(id))fail("duplicate graph node: "+id);const deps=tail.trim()?tail.trim().split(/\s+/):[];if(new Set(deps).size!==deps.length)fail("duplicate dependency: "+id);graph.set(id,deps);}
  same(graph,newExpected,"dependency graph");
  let edges=0;
  for(const [id,deps] of graph)for(const dep of deps){edges++;if(!tasks.has(dep))fail("unknown dependency: "+id+" -> "+dep);else if(tasks.get(id)?.[1]==="P0"&&tasks.get(dep)[1]!=="P0")fail("P0 depends on non-P0: "+id+" -> "+dep);}
  const seen=new Set(),active=new Set();function visit(id){if(active.has(id)){fail("dependency cycle at "+id);return;}if(seen.has(id))return;active.add(id);for(const dep of graph.get(id)||[])if(graph.has(dep))visit(dep);active.delete(id);seen.add(id);}for(const id of graph.keys())visit(id);
  // Traverse with a visited set even when the structural input is invalid;
  // cycles and unknown IDs are reported above, not allowed to hang diagnostics.
  const transitiveUnaccepted=id=>{
    const seen=new Set([id]),pending=[...(graph.get(id)||[])],out=[];
    while(pending.length){
      const dep=pending.pop();
      if(seen.has(dep))continue;
      seen.add(dep);
      if(!tasks.has(dep))continue;
      if(tasks.get(dep)[5]!=="DONE")out.push(dep);
      for(const ancestor of graph.get(dep)||[])pending.push(ancestor);
    }
    return out.sort();
  };
  const items=[...tasks].map(([id,row])=>({id,priority:row[1],status:row[5],title:row[2],acceptance:row[3],verification:row[4],historicalIds:reverse.get(id),dependencies:graph.get(id)||[],unacceptedDependencies:(graph.get(id)||[]).filter(dep=>tasks.get(dep)?.[5]!=="DONE"),transitiveUnacceptedDependencies:transitiveUnaccepted(id)}));
  const declaredDoneWithUnacceptedDependencies=items.filter(item=>item.status==="DONE"&&item.unacceptedDependencies.length).map(({id,unacceptedDependencies})=>({id,unacceptedDependencies}));
  const declaredDoneWithTransitiveUnacceptedDependencies=items.filter(item=>item.status==="DONE"&&item.transitiveUnacceptedDependencies.length).map(({id,transitiveUnacceptedDependencies})=>({id,unacceptedDependencies:transitiveUnacceptedDependencies}));
  return {errors,summary:{newTasks:tasks.size,oldTasks:historical.size,mappedOld:mappings.size,unmappedNew:unmapped,graphNodes:graph.size,graphEdges:edges,priorityCounts,statusCounts,p0Counts,p0NotDeclaredDone:(priorityCounts.P0||0)-(p0Counts.DONE||0),declaredDoneWithUnacceptedDependencies,declaredDoneWithTransitiveUnacceptedDependencies},items};
}
function controls(inputs){
  const baseline=audit(inputs);if(baseline.errors.length)throw Error(JSON.stringify(baseline.errors));
  const cases=[
    ["missing new row","check",s=>s.replace(/^\| CLEAN-01 \|.*\n/m,""),"checklist: missing CLEAN-01"],
    ["duplicate historical mapping","cross",s=>s.replace(/^\| G-01 \|.*$/m,m=>m+"\n"+m),"crosswalk: duplicate G-01"],
    ["unknown target","cross",s=>s.replace("PHI-01, RC-01","PHI-01, RC-99"),"unknown new target: RC-99"],
    ["historical class drift","cross",s=>s.replace("| G-01 | DONE |","| G-01 | IN_PROGRESS |"),"historical status/class mismatch: G-01"],
    ["unmapped disposition lost","cross",s=>s.replace("CLEAN-01, CLEAN-04","CLEAN-04"),"unmapped disposition: missing CLEAN-01"],
    ["unknown dependency","check",s=>s.replace("PHI-02: PHI-01","PHI-02: NOPE-01"),"unknown dependency: PHI-02 -> NOPE-01"],
    ["dependency cycle","check",s=>s.replace("PHI-01:\n","PHI-01: PHI-02\n"),"dependency cycle"],
    ["P0 priority inversion","check",s=>s.replace("PHI-01:\n","PHI-01: LANG-04\n"),"P0 depends on non-P0"],
    ["invalid status","check",s=>s.replace("| DONE |","| MAGIC |"),"invalid checklist row"],
    ["priority drift","check",s=>s.replace("| PHI-01 | P0 |","| PHI-01 | P1 |"),"priority denominator changed"]
  ];
  for(const [name,key,mutate,expected] of cases){const candidate=mutate(inputs[key]);if(candidate===inputs[key])throw Error("control did not mutate: "+name);const result=audit({...inputs,[key]:candidate});if(!result.errors.some(e=>e.includes(expected)))throw Error(name+": "+JSON.stringify(result.errors));}
  // A consistency diagnostic is not a semantic acceptance test. Build a
  // synthetic conflict without assuming how the real checklist is marked.
  const setStatus=(text,id,status)=>text.replace(new RegExp("^\\| "+id+" \\|.*$","m"),line=>line.replace(/\| [A-Z_]+ \|$/,"| "+status+" |"));
  const conflictCheck=setStatus(setStatus(inputs.check,"PHI-03","DONE"),"RC-01","IN_PROGRESS");
  const conflict=audit({...inputs,check:conflictCheck});
  if(conflict.errors.length||!conflict.summary.declaredDoneWithUnacceptedDependencies.some(item=>item.id==="PHI-03"&&item.unacceptedDependencies.includes("RC-01")))throw Error("DONE dependency conflict not reported");
  const cleared=audit({...inputs,check:setStatus(conflictCheck,"PHI-03","IN_PROGRESS")});
  if(cleared.errors.length||cleared.summary.declaredDoneWithUnacceptedDependencies.some(item=>item.id==="PHI-03"))throw Error("resolved declared conflict still reported");
  const chainCheck=setStatus(setStatus(setStatus(inputs.check,"CLEAN-01","IN_PROGRESS"),"CLEAN-02","DONE"),"CLEAN-03","DONE");
  const chain=audit({...inputs,check:chainCheck});
  const indirect=chain.items.find(item=>item.id==="CLEAN-03");
  if(chain.errors.length||indirect.unacceptedDependencies.length||indirect.transitiveUnacceptedDependencies.join(",")!=="CLEAN-01"||!chain.summary.declaredDoneWithTransitiveUnacceptedDependencies.some(item=>item.id==="CLEAN-03"&&item.unacceptedDependencies.join(",")==="CLEAN-01"))throw Error("indirect DONE dependency conflict not reported");
  const accepted=audit({...inputs,check:setStatus(chainCheck,"CLEAN-01","DONE")});
  if(accepted.errors.length||accepted.summary.declaredDoneWithTransitiveUnacceptedDependencies.some(item=>["CLEAN-02","CLEAN-03"].includes(item.id)))throw Error("resolved transitive conflict still reported");
  return [...cases.map(x=>x[0]),"declared DONE dependency conflict","cleared declared conflict","indirect DONE dependency conflict","cleared indirect conflict"];
}
const root=fileURLToPath(new URL('../',import.meta.url));
const paths={
  "check": "plan-docs/1.0-product-standard/04-IMPLEMENTATION-CHECKLIST.md",
  "cross": "plan-docs/1.0-product-standard/evidence/RC-01-crosswalk.md",
  "matrix": "plan-docs/final-1.0/matrix/feature-matrix.md"
};
const inputs=Object.fromEntries(Object.entries(paths).map(([k,p])=>[k,readFileSync(resolve(root,p),'utf8')]));
const flags=process.argv.slice(2);
if(flags.some(x=>!['--self-test','--json','--require-no-done-dependency-conflicts'].includes(x))){console.error('Usage: node tools/audit-product-standard.mjs [--self-test] [--json] [--require-no-done-dependency-conflicts]');process.exit(2);}
const result=audit(inputs);
if(flags.includes('--self-test')&&!result.errors.length)result.controlsPassed=controls(inputs).length;
if(flags.includes('--json'))console.log(JSON.stringify(result,null,2));else{console.log(JSON.stringify(result.summary,null,2));if(result.controlsPassed!==undefined)console.log('Negative controls passed:',result.controlsPassed);for(const e of result.errors)console.error(e);}
const requireConsistent=flags.includes('--require-no-done-dependency-conflicts');
if(requireConsistent&&result.summary.declaredDoneWithTransitiveUnacceptedDependencies.length)console.error('Declared DONE items have direct or transitive unaccepted dependencies; this is not an acceptance or release verdict.');
process.exitCode=result.errors.length||(requireConsistent&&result.summary.declaredDoneWithTransitiveUnacceptedDependencies.length)?1:0;
