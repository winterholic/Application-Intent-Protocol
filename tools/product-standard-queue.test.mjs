import assert from "node:assert/strict";
import { test } from "node:test";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { buildQueue } from "./product-standard-queue.mjs";

function controls(build) {
  const task=(id,status="BASELINE_REVIEW",dependencies=[],priority="P0")=>({id,status,dependencies,priority,historicalIds:[],title:"Task "+id,acceptance:"Acceptance "+id,verification:"Verification "+id});
  const audit=items=>({errors:[],items});
  const check=(ok,message)=>{if(!ok)throw new Error(message)};
  const fails=(fn,part)=>{try{fn()}catch(e){check(String(e.message).includes(part),String(e.message));return}throw new Error("expected failure: "+part)};
  const cases=[
    ["transitive blockers and impact",()=>{const q=build(audit([task("ARCH-01"),task("AUTH-01","TODO",["ARCH-01"]),task("HTTP-01","IMPLEMENTED_UNVERIFIED",["AUTH-01"])]));check(q.items.find(r=>r.id==="ARCH-01").downstreamOpenP0===2,"impact");check(q.items.find(r=>r.id==="HTTP-01").acceptanceBlockedBy.join(",")==="ARCH-01,AUTH-01","transitive");check(q.batches.flatMap(b=>b.taskIds).length===3,"coverage");}],
    ["independent review requires accepted dependencies",()=>{const q=build(audit([task("ARCH-01","DONE"),task("AUTH-01","VERIFIED_PENDING_REVIEW",["ARCH-01"]),task("HTTP-01","VERIFIED_PENDING_REVIEW",["AUTH-01"])]));check(q.reviewCandidates.join(",")==="AUTH-01","review eligibility");check(q.releaseBlockedByP0,"not accepted");}],
    ["deferred and blocked remain visible, not runnable",()=>{const q=build(audit([task("ARCH-01","DEFERRED_APPROVED"),task("AUTH-01","BLOCKED_ENV"),task("HTTP-01","TODO",["AUTH-01","ARCH-01"])]));check(q.blocked.length===2,"blocked count");check(q.batches.flatMap(b=>b.taskIds).join(",")==="HTTP-01","no blocked task scheduled");check(q.items.find(r=>r.id==="HTTP-01").upstreamHardBlockers.length===2,"hard blockers");check(q.openP0.length===3,"denominator");}],
    ["stale evidence is revalidation, not acceptance",()=>{const q=build(audit([task("ARCH-01","STALE"),task("AUTH-01","DONE",["ARCH-01"])]));check(q.byLane.revalidate===1,"stale lane");check(q.completedWithOutstandingPrerequisites[0].id==="AUTH-01","inconsistency exposed");}],
    ["no automatic release approval",()=>{const q=build(audit([task("ARCH-01","DONE")]));check(!q.releaseBlockedByP0 && q.disclaimer.includes("No state or release approval"),"only P0 predicate");}],
    ["deterministic under input reorder",()=>{const a=[task("ARCH-01"),task("AUTH-01","TODO",["ARCH-01"]),task("HTTP-01","TODO",["ARCH-01"])];check(JSON.stringify(build(audit(a)))===JSON.stringify(build(audit([...a].reverse()))),"stable ordering");}],
    ["missing audit fails",()=>fails(()=>build({errors:["bad"],items:[task("A-01")]}),"structural audit")],
    ["duplicate id fails",()=>fails(()=>build(audit([task("A-01"),task("A-01")])),"duplicate task")],
    ["unknown dependency fails",()=>fails(()=>build(audit([task("A-01","TODO",["B-01"])])),"Unknown dependency")],
    ["cycle fails",()=>fails(()=>build(audit([task("A-01","TODO",["B-01"]),task("B-01","TODO",["A-01"])])),"Dependency cycle")],
    ["P0 to P1 inversion fails",()=>fails(()=>build(audit([task("A-01","TODO",["B-01"]),task("B-01","TODO",[],"P1")])),"Priority inversion")],
    ["unknown status fails",()=>fails(()=>build(audit([task("A-01","MAGIC")])),"Invalid or duplicate")],
    ["missing task details fail",()=>fails(()=>build(audit([{...task("A-01"),acceptance:""}])),"Missing task metadata")],
    ["task map preserves full criteria",()=>{const q=build(audit([task("ARCH-01"),task("AUTH-01","TODO",["ARCH-01"])]));const row=q.taskMap["AUTH-01"];check(row.title==="Task AUTH-01"&&row.acceptance==="Acceptance AUTH-01"&&row.verification==="Verification AUTH-01"&&row.acceptanceBlockedBy[0]==="ARCH-01","map metadata");check(Object.keys(q.taskMap).length===2,"map coverage");}],
  ];
  for(const [,run] of cases)run();
  return cases.map(([name])=>name);
}

test("queue controls preserve prioritization, dependencies and acceptance boundaries",()=>{
  assert.equal(controls(buildQueue).length,14);
});
test("real checklist produces every task exactly once without changing acceptance state",()=>{
  const path=fileURLToPath(new URL("./plan-product-standard.mjs",import.meta.url));
  const result=spawnSync(process.execPath,[path,"--json"],{encoding:"utf8",timeout:40000,maxBuffer:8*1024*1024});
  assert.equal(result.status,0,result.stderr || result.stdout);
  const queue=JSON.parse(result.stdout);
  assert.equal(queue.taskCount,103);
  assert.equal(new Set(queue.items.map(row=>row.id)).size,103);
  assert.equal(Object.values(queue.byLane).reduce((a,b)=>a+b,0),103);
  const scheduled=queue.batches.flatMap(b=>b.taskIds);
  assert.equal(new Set(scheduled).size,scheduled.length);
  assert.equal(scheduled.length+queue.byLane.done+queue.byLane.blocked+queue.byLane.deferred,103);
  assert.equal(queue.openP0.length,queue.items.filter(r=>r.priority==="P0"&&r.status!=="DONE").length);
  assert.equal(queue.disclaimer.includes("No state or release approval"),true);
  assert.equal(Object.keys(queue.taskMap).length,103);
  for (const row of queue.items) {
    const mapped=queue.taskMap[row.id];
    assert.ok(mapped.title && mapped.acceptance && mapped.verification,row.id);
    assert.deepEqual(mapped.dependencies,row.dependencies);
    assert.equal(mapped.status,row.status);
    assert.equal(mapped.acceptance,row.acceptance);
  }
});
test("invalid options do not start a planning run",()=>{
  const path=fileURLToPath(new URL("./plan-product-standard.mjs",import.meta.url));
  const r=spawnSync(process.execPath,[path,"--publish"],{encoding:"utf8",timeout:5000});
  assert.equal(r.status,2);
});
