// BIZ-02 on a real service: a refused bulk apply lists every failed target when the request says `report: "all"` (still all or nothing,
// nothing extra for a caller who fails allow, no existence oracle), and a `failure collect` fan-out exposes `step.failures`, which
// survives a hard restart. TypeScript and Python read the list through `bulkFailures` / `bulk_failures`.
//   AIP_TEST_DATABASE_URL=... AIP_TEST_ADMIN_URL=... AIP_BIN=<path to aip> node --test product/tests/manual/ordinary-bulk-failure-report-native.test.mjs
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {readFileSync} from "node:fs";
import {cleanupTemp,startFixture} from "../../test-support/service-fixture.mjs";
import {pythonRun,sdkEntry,tsClient,until} from "../final-support.mjs";
const definition=readFileSync(new URL("../fixtures/ordinary-bulk-failure-report/app.aip",import.meta.url),"utf8");
const worker=`
export async function gate(input, ctx) {
  if (input.level === 99) throw ctx.reject("CUSTOM", "custom refusal");
  if (input.level === 77) await new Promise((resolve) => setTimeout(resolve, 2500));
  return { ok: true };
}
`;
// Owner 1 (alice): lots 1..4 ready, 2/3 below the bar, 4 already shipped, 6 ready. Owner 2 (bob): lot 5 (ready). 99 does not exist.
const seed="INSERT INTO ${S}.member(id) VALUES (1),(2);"+
 "INSERT INTO ${S}.lot(id,owner_id,level,shipped) VALUES (1,1,80,false),(2,1,55,false),(3,1,40,false),(4,1,90,true),(5,2,80,false),(6,1,75,false);";
after(cleanupTemp);
const plain=(body)=>{const {failures,requestId,...rest}=body;return rest;};
const NOT_READY={target:"",code:"WIRE.RULE_REFUSED",appCode:"NOT_READY"};

test("a refused bulk apply lists every failed target, stays all or nothing, and tells an outsider nothing more",{timeout:600000},async()=>{
 const f=await startFixture({definition,actors:{alice:1,bob:2},extensions:{"r.mjs":worker},sdkImport:sdkEntry,wire:"decimal",seed});
 try{
  const apply=(token,key,request)=>f.post("/apply",{key,request},{token}).then(r=>r.body);
  const shipped=()=>f.sql("SELECT string_agg(id::text, ',' ORDER BY id) FROM ${S}.lot WHERE shipped");
  const ship=(ids,report)=>({apply:"Lot.ship",target:{ids:ids.map(String)},...(report?{report:"all"}:{})});
  const journal=()=>f.sql("SELECT count(*) FROM ${S}.aip_idem WHERE key<>'ok-with'");

  // 1. All pass: the result is the same with and without the option, no `failures` key.
  const passed=await apply("alice","ok-with",ship([1,6],true));
  assert.equal(passed.ok,true,JSON.stringify(passed));
  assert.equal(Object.hasOwn(passed,"failures"),false);
  assert.equal(shipped(),"1,4,6");
  f.sql("UPDATE ${S}.lot SET shipped=false WHERE id IN (1,6)");

  // 2. Several failures: every one is listed in id order with its own code; nothing is written and no idempotency record is kept.
  const ids=[1,2,3,4,5,99];
  const all=await apply("alice","many-with",ship(ids,true));
  const first=await apply("alice","many-without",ship(ids));
  assert.equal(all.ok,false);
  assert.deepEqual(plain(all),plain(first),"without the option the answer is byte-identical to today's single first refusal: "+JSON.stringify(first));
  assert.equal(first.code,"WIRE.RULE_REFUSED");assert.equal(first.appCode,"NOT_READY");
  assert.deepEqual(all.failures,[
   {target:"2",code:"WIRE.RULE_REFUSED",appCode:"NOT_READY"},
   {target:"3",code:"WIRE.RULE_REFUSED",appCode:"NOT_READY"},
   {target:"4",code:"WIRE.INVALID_STATE"},
   {target:"5",code:"WIRE.MISSING_TARGET"},
   {target:"99",code:"WIRE.MISSING_TARGET"},
  ],"another owner's lot and a lot that does not exist are indistinguishable");
  assert.equal(shipped(),"4","all or nothing: lot 1 was valid and still is not shipped");
  assert.equal(journal(),"0","a refusal keeps no idempotency record");

  // 3. A caller who fails allow everywhere learns no declared name and no state.
  const outsider=await apply("bob","bob-with",ship([1,2,3,4],true));
  assert.equal(outsider.ok,false);
  assert.deepEqual(outsider.failures.map(e=>e.code),["WIRE.MISSING_TARGET","WIRE.MISSING_TARGET","WIRE.MISSING_TARGET","WIRE.MISSING_TARGET"]);
  assert.equal(JSON.stringify(outsider).includes("NOT_READY"),false,JSON.stringify(outsider));
  assert.equal(JSON.stringify(outsider).includes("INVALID_STATE"),false,JSON.stringify(outsider));

  // 4. The cap bounds the list: at most `maxRows` targets, one more is refused as a whole with no list.
  const capped=await apply("alice","cap-ok",ship([1,2,3,4,5,99],true));
  assert.equal(capped.failures.length,5);
  const over=await apply("alice","cap-over",ship([1,2,3,4,5,6,99],true));
  assert.equal(over.code,"WIRE.BULK_LIMIT",JSON.stringify(over));
  assert.equal(Object.hasOwn(over,"failures"),false);

  // 4b. A `where` target names no rows up front, so the option is refused for it (it would enumerate failing rows); without it the
  // request is unchanged.
  const whereRequest={apply:"Lot.ship",target:{where:[{field:"id",op:"eq",value:"2"}]}};
  const byWhere=await apply("alice","where-with",{...whereRequest,report:"all"});
  assert.equal(byWhere.code,"WIRE.BAD_REQUEST",JSON.stringify(byWhere));
  assert.equal(Object.hasOwn(byWhere,"failures"),false);
  const whereAlone=await apply("alice","where-without",whereRequest);
  assert.deepEqual([whereAlone.code,whereAlone.appCode],["WIRE.RULE_REFUSED","NOT_READY"],JSON.stringify(whereAlone));

  // 5. The option is strict.
  for(const bad of ["first",true,["all"],null]){
   const r=await apply("alice","bad-"+JSON.stringify(bad),{...ship([1],false),report:bad});
   assert.equal(r.code,"WIRE.BAD_VALUE",JSON.stringify(r));
  }

  // 6. TypeScript: the typed client sends the option and bulkFailures reads the list.
  const alice=await tsClient(f,"alice");
  const {bulkFailures}=await import("file://"+sdkEntry);
  const viaTs=await alice.apply({apply:"Lot.ship",target:{ids:ids.map(String)},report:"all"},{key:"ts-many"});
  assert.equal(viaTs.ok,false);
  assert.deepEqual(bulkFailures(viaTs),all.failures);
  assert.equal(bulkFailures(await alice.apply({apply:"Lot.ship",target:{ids:ids.map(String)}},{key:"ts-plain"})),undefined,"no option, no list");

  // 7. Python: the dynamic client with a generated request type, and the generated helper (which takes no option).
  const py=pythonRun(f,`
from aip_sdk import bulk_failures
import binding
request = {"apply": "Lot.ship", "target": {"ids": ["1", "2", "3", "4", "5", "99"]}, "report": "all"}
dynamic = client.apply(request, key="py-many")
typed: binding.ApplyInput = {"apply": "Lot.ship", "target": {"ids": ["1", "2", "3", "4", "5", "99"]}, "report": "all"}
via_type = client.apply(typed, key="py-typed")
plain = binding.apply_lot_ship(client, {"ids": ["1", "2", "3", "4", "5", "99"]}, key="py-plain")
print(json.dumps({"dynamic": bulk_failures(dynamic), "typed": bulk_failures(via_type), "plain": bulk_failures(plain)}))
`,{token:"alice"});
  assert.deepEqual(py,{dynamic:all.failures,typed:all.failures,plain:null});
  assert.equal(shipped(),"4");
 }finally{await f.stop();}
});

test("a collecting fan-out lists its failed items and the list survives a hard restart",{timeout:900000},async()=>{
 const f=await startFixture({definition,actors:{alice:1},extensions:{"r.mjs":worker},sdkImport:sdkEntry,wire:"decimal",seed});
 try{
  const enqueue=(key,input)=>f.post("/jobs/enqueue",{operation:"gateAll",input,key,delayMs:0},{token:"alice"}).then(r=>r.body);
  const status=(id)=>f.post("/jobs/status",{id},{token:"alice"}).then(r=>r.body.run);
  const result=(id)=>f.post("/jobs/result",{id},{token:"alice"}).then(r=>r.body);
  const settle=(id)=>until("workflow to settle",async()=>{const s=await status(id);return s&&!["QUEUED","RUNNING","CANCEL_REQUESTED"].includes(s.state)?s:null;},{tries:600});
  const expected={failures:["1:WIRE.RULE_REFUSED:NOT_READY","2:WIRE.EXTENSION_REJECTED","3:WIRE.RULE_REFUSED:NOT_READY"],failed:3};

  // Items: 80 ok, 55 refused at admission, 99 rejected by the worker, 40 refused at admission, 70 ok.
  const run=await enqueue("collect-1",{levels:[80,55,99,40,70]});
  assert.equal(run.ok,true,JSON.stringify(run));
  const done=await settle(run.run.id);
  assert.equal(done.state,"SUCCEEDED",JSON.stringify(done));
  const out=await result(run.run.id);
  assert.deepEqual(out.output,expected,JSON.stringify(out));

  // A run with nothing failed lists nothing; a run whose items all fail lists each one.
  const clean=await enqueue("collect-clean",{levels:[80,70]});
  assert.deepEqual((await result((await settle(clean.run.id)).id)).output,{failures:[],failed:0});

  // The result is stored, so a hard restart reads back the same list.
  await f.restart({signal:"SIGKILL"});
  assert.deepEqual((await result(run.run.id)).output,expected,"the list after a hard restart");

  // A restart in the middle of a run: item 2 is slow, the service is killed while it runs, and the restarted service finishes the
  // workflow with the same list computed from the stored item rows.
  const mid=await enqueue("collect-mid",{levels:[55,77,99]});
  assert.equal(mid.ok,true,JSON.stringify(mid));
  await until("first refusal to be recorded",async()=>Number(f.sql("SELECT count(*) FROM ${S}.aip_workflow_steps WHERE run_id='"+mid.run.id+"' AND state='FAILED'"))>=1,{tries:300});
  await f.restart({signal:"SIGKILL"});
  const midDone=await settle(mid.run.id);
  assert.equal(midDone.state,"SUCCEEDED",JSON.stringify(midDone));
  assert.deepEqual((await result(mid.run.id)).output,{failures:["0:WIRE.RULE_REFUSED:NOT_READY","2:WIRE.EXTENSION_REJECTED"],failed:2});
 }finally{await f.stop();}
});
