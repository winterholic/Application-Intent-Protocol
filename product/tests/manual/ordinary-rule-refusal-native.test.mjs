// BIZ-03 on a real service: `error NAME "msg"` and `require cond else NAME`. One predicate (`ready`) feeds a row policy, a transition's
// require and two operations' requires, so changing it in that one place flips all three. A refusal is `WIRE.RULE_REFUSED` with the
// declared appCode and msg, rolls the whole write back and is never shown to a caller who fails `allow`.
//   AIP_TEST_DATABASE_URL=... AIP_TEST_ADMIN_URL=... AIP_BIN=<path to aip> node --test product/tests/manual/ordinary-rule-refusal-native.test.mjs
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {readFileSync} from "node:fs";
import {cleanupTemp,startFixture} from "../../test-support/service-fixture.mjs";
import {pythonRun,sdkEntry,tsClient,until} from "../final-support.mjs";
const definition=readFileSync(new URL("../fixtures/ordinary-rule-refusal/app.aip",import.meta.url),"utf8");
const worker=`
export function quote(input) { return { ok: true }; }
export function reserve(input) { return { ok: true }; }
export async function dispatchLot(input, ctx) { await ctx.data.apply("Lot", "dispatch", [input.lot], "dispatch-" + input.lot); return { ok: true }; }
export function funded(input) { return { ok: true }; }
export function gate(input) { return { ok: true }; }
export async function callGate(input, ctx) { return await ctx.jobs.run("gateJob", { level: input.level }, "child"); }
export async function catchGate(input, ctx) {
  try { return await ctx.jobs.run("gateJob", { level: input.level }, "child"); }
  catch (error) { return { ok: error.code === "WIRE.RULE_REFUSED" }; }
}
export async function shipVia(input, ctx) { await ctx.data.apply("Lot", "ship", [input.lot], "shipvia-" + input.lot); return { code: "SHIPPED" }; }
`;
const seed="INSERT INTO ${S}.member(id,credit) VALUES (1,5),(2,0);"+
 "INSERT INTO ${S}.lot(id,owner_id,level,shipped) VALUES (1,1,80,false),(2,1,55,false),(3,2,80,false),(4,1,90,false),(5,1,85,false),(6,1,55,false),(7,1,55,false);"+
 "INSERT INTO ${S}.listing(id,score) VALUES (1,50),(2,70),(3,55);";
const REFUSED={ok:false,code:"WIRE.RULE_REFUSED",appCode:"NOT_READY",msg:"Lot is not ready to ship"};
after(cleanupTemp);
const shape=(body)=>({ok:body.ok,code:body.code,appCode:body.appCode,msg:body.msg});
const unauthorized=(body,why)=>{assert.equal(body.ok,false,why);assert.notEqual(body.code,"WIRE.RULE_REFUSED",why+": "+JSON.stringify(body));assert.equal(body.appCode,undefined,why+": "+JSON.stringify(body));};

for(const threshold of [60,50])test("one predicate at "+threshold+" decides row visibility, the transition require and both operation requires",{timeout:300000},async()=>{
 const wire="decimal";
 const f=await startFixture({definition:definition.replace("l >= 60","l >= "+threshold),actors:{alice:1,bob:2},extensions:{"r.mjs":worker},sdkImport:sdkEntry,wire,seed});
 try{
  const strict=threshold===60;
  const lot=(id)=>JSON.parse(f.sql("SELECT row_to_json(t) FROM (SELECT shipped FROM ${S}.lot WHERE id="+id+") t"));
  const apply=(token,key,request)=>f.post("/apply",{key,request},{token}).then(r=>r.body);
  const ship=(token,key,id)=>apply(token,key,{apply:"Lot.ship",target:{ids:[String(id)]}});
  const quote=(token,level)=>f.post("/operation",{operation:"quote",input:{level}},{token}).then(r=>r.body);
  const enqueue=(token,key,operation,input)=>f.post("/jobs/enqueue",{operation,input,key,delayMs:0},{token}).then(r=>r.body);

  // 1. Row visibility follows the predicate.
  const listings=(await f.post("/read",{query:{read:"Listing",select:["id"],sort:[{field:"id",dir:"asc"}]}},{token:"alice"})).body;
  assert.equal(listings.ok,true,JSON.stringify(listings));
  assert.deepEqual(listings.rows.map(r=>String(r.id)),strict?["2"]:["1","2","3"]);

  // 2. The transition's require follows it on a row the caller can see, and a refusal writes nothing.
  const lowShip=await ship("alice","ship-2-"+threshold,2);
  if(strict){
   assert.deepEqual(shape(lowShip),shape(REFUSED),JSON.stringify(lowShip));
   assert.equal(lot(2).shipped,false);
   assert.equal(f.sql("SELECT count(*) FROM ${S}.aip_idem WHERE key='ship-2-"+threshold+"'"),"0","a refusal keeps no idempotency record");
   const again=await ship("alice","ship-2-"+threshold,2);
   assert.deepEqual(shape(again),shape(REFUSED),"the same key meets the same refusal");
  } else {
   assert.equal(lowShip.ok,true,JSON.stringify(lowShip));
   assert.equal(lot(2).shipped,true);
  }
  // A plain `from` failure stays INVALID_STATE, never the typed error.
  const fine=await ship("alice","ship-1-"+threshold,1);
  assert.equal(fine.ok,true,JSON.stringify(fine));
  const twice=await ship("alice","ship-1b-"+threshold,1);
  assert.equal(twice.ok,false);assert.equal(twice.code,"WIRE.INVALID_STATE",JSON.stringify(twice));assert.equal(twice.appCode,undefined);

  // 3. A caller who fails allow never sees the typed error, whether the row is hidden from them or they are not its owner.
  unauthorized(await ship("bob","bob-ship-6-"+threshold,6),"another owner's lot");
  unauthorized(await ship("bob","bob-ship-404-"+threshold,999),"a lot that does not exist");
  const own=await ship("bob","bob-ship-3-"+threshold,3);
  assert.equal(own.ok,true,JSON.stringify(own));

  // 4. The operation's requires run after its allow plan: the entitled caller gets the typed error, the other one does not.
  const low=await quote("alice",55);
  const high=await quote("alice",70);
  assert.equal(high.ok,true,JSON.stringify(high));
  if(strict)assert.deepEqual(shape(low),shape(REFUSED),JSON.stringify(low));else assert.equal(low.ok,true,JSON.stringify(low));
  unauthorized(await quote("bob",55),"a caller without credit");
  assert.equal((await quote("bob",55)).code,"WIRE.ACCESS_DENIED");

  // 5. A job's requires decide at enqueue: a refusal creates no run, declaration order picks the first false one.
  const jobsBefore=f.sql("SELECT count(*) FROM ${S}.aip_jobs");
  const reserveLow=await enqueue("alice","reserve-low-"+threshold,"reserve",{level:55});
  const reserveTop=await enqueue("alice","reserve-top-"+threshold,"reserve",{level:1000});
  unauthorized(await enqueue("bob","reserve-bob-"+threshold,"reserve",{level:55}),"an enqueue without credit");
  if(strict){
   assert.deepEqual(shape(reserveLow),shape(REFUSED),JSON.stringify(reserveLow));
   assert.equal(f.sql("SELECT count(*) FROM ${S}.aip_jobs"),jobsBefore,"a refused enqueue leaves no run");
  } else assert.equal(reserveLow.ok,true,JSON.stringify(reserveLow));
  assert.deepEqual(shape(reserveTop),{ok:false,code:"WIRE.RULE_REFUSED",appCode:"NO_CREDIT",msg:"Not enough credit"},JSON.stringify(reserveTop));
  const reserveOk=await enqueue("alice","reserve-ok-"+threshold,"reserve",{level:70});
  assert.equal(reserveOk.ok,true,JSON.stringify(reserveOk));

  // 6. A bundle is all or nothing: the second step is refused and the first is rolled back.
  const bundle=await apply("alice","bundle-"+threshold,{atomic:[{apply:"Lot.ship",target:{ids:["4"]}},{apply:"Lot.ship",target:{ids:["7"]}}]});
  if(strict){
   assert.deepEqual(shape(bundle),shape(REFUSED),JSON.stringify(bundle));
   assert.equal(lot(4).shipped,false,"the first step of a refused bundle is rolled back");
   assert.equal(lot(7).shipped,false);
  } else {
   assert.equal(bundle.ok,true,JSON.stringify(bundle));
   assert.equal(lot(4).shipped,true);
  }

  // 7. A write extension whose ctx.apply is refused ends as the business rejection with the same appCode and text.
  const viaLow=await apply("alice","via-6-"+threshold,{extension:"Lot.shipVia",input:{lot:"6"}});
  if(strict){
   assert.deepEqual(shape(viaLow),{ok:false,code:"WIRE.EXTENSION_REJECTED",appCode:"NOT_READY",msg:"Lot is not ready to ship"},JSON.stringify(viaLow));
   assert.equal(lot(6).shipped,false);
  } else assert.equal(viaLow.ok,true,JSON.stringify(viaLow));

  // 8. A durable job whose ctx.apply is refused fails with the rejection columns filled: the appCode and text of the declaration.
  const run=await enqueue("alice","dispatch-5-"+threshold,"dispatchLot",{lot:"5"});
  assert.equal(run.ok,true,JSON.stringify(run));
  const low2=await enqueue("alice","dispatch-2-"+threshold,"dispatchLot",{lot:"2"});
  assert.equal(low2.ok,true,JSON.stringify(low2));
  const settle=async(id)=>until("job to settle",async()=>{const s=(await f.post("/jobs/status",{id},{token:"alice"})).body;return s.run&&!["QUEUED","RUNNING","CANCEL_REQUESTED"].includes(s.run.state)?s.run:null;});
  const okRun=await settle(run.run.id);
  assert.equal(okRun.state,"SUCCEEDED",JSON.stringify(okRun));
  const badRun=await settle(low2.run.id);
  if(strict){
   assert.equal(badRun.state,"FAILED",JSON.stringify(badRun));
   assert.equal(badRun.error,"WIRE.EXTENSION_REJECTED");
   assert.deepEqual(badRun.rejection,{appCode:"NOT_READY",message:"Lot is not ready to ship"});
   assert.equal(f.sql("SELECT reject_code FROM ${S}.aip_jobs WHERE id='"+low2.run.id+"'"),"NOT_READY");
  } else assert.equal(lot(2).shipped,true);

  // 10. A child admitted by a parent job or by a workflow step meets its own `require`: the parent ctx.jobs gets the typed error, a
  // workflow step fails with the declared name, and the refusal is journaled so that a replay answers the same.
  const parentLow=await enqueue("alice","callgate-low-"+threshold,"callGate",{level:55});
  const parentCatch=await enqueue("alice","catchgate-low-"+threshold,"catchGate",{level:55});
  const parentHigh=await enqueue("alice","callgate-high-"+threshold,"callGate",{level:70});
  const flowLow=await enqueue("alice","flow-low-"+threshold,"gateFlow",{level:55});
  const flowHigh=await enqueue("alice","flow-high-"+threshold,"gateFlow",{level:70});
  for(const r of [parentLow,parentCatch,parentHigh,flowLow,flowHigh])assert.equal(r.ok,true,JSON.stringify(r));
  const lowRun=await settle(parentLow.run.id),catchRun=await settle(parentCatch.run.id),highRun=await settle(parentHigh.run.id);
  const flowLowRun=await settle(flowLow.run.id),flowHighRun=await settle(flowHigh.run.id);
  assert.equal(highRun.state,"SUCCEEDED",JSON.stringify(highRun));
  assert.equal(flowHighRun.state,"SUCCEEDED",JSON.stringify(flowHighRun));
  if(strict){
   assert.equal(lowRun.state,"FAILED",JSON.stringify(lowRun));
   assert.equal(lowRun.error,"WIRE.EXTENSION_REJECTED");
   assert.deepEqual(lowRun.rejection,{appCode:"NOT_READY",message:"Lot is not ready to ship"},"the parent ctx.jobs got the typed refusal");
   assert.equal(catchRun.state,"SUCCEEDED",JSON.stringify(catchRun));
   const caught=(await f.post("/jobs/result",{id:parentCatch.run.id},{token:"alice"})).body;
   assert.deepEqual(caught.output??caught.result?.output??caught.run?.output,{ok:true},"the extension can catch WIRE.RULE_REFUSED from ctx.jobs.run: "+JSON.stringify(caught));
   const journal=JSON.parse(f.sql("SELECT result FROM ${S}.aip_effects WHERE run_id='"+parentLow.run.id+"' AND state='FAILED'"));
   assert.deepEqual(journal,{code:"WIRE.RULE_REFUSED",appCode:"NOT_READY",message:"Lot is not ready to ship"});
   assert.equal(f.sql("SELECT count(*) FROM ${S}.aip_jobs WHERE operation='gateJob' AND input->>'level'='55'"),"0","no child run is created for a refused child");
   assert.equal(flowLowRun.state,"FAILED",JSON.stringify(flowLowRun));
   assert.equal(flowLowRun.error,"WIRE.RULE_REFUSED");
   assert.equal(f.sql("SELECT error FROM ${S}.aip_workflow_steps WHERE run_id='"+flowLow.run.id+"' AND step='gate'"),"WIRE.RULE_REFUSED NOT_READY");
  } else {
   assert.equal(lowRun.state,"SUCCEEDED",JSON.stringify(lowRun));
   assert.equal(flowLowRun.state,"SUCCEEDED",JSON.stringify(flowLowRun));
  }

  // 11. An idempotent retry replays the run it already made, even when the business state no longer satisfies the requirement; a new key
  // meets the requirement as usual.
  const funded=await enqueue("alice","funded-"+threshold,"fundedJob",{n:1});
  assert.equal(funded.ok,true,JSON.stringify(funded));
  f.sql("UPDATE ${S}.member SET credit=1 WHERE id=1");
  const replayed=await enqueue("alice","funded-"+threshold,"fundedJob",{n:1});
  assert.equal(replayed.ok,true,JSON.stringify(replayed));
  assert.equal(replayed.run.id,funded.run.id,"the retry replays the admitted run");
  const fresh=await enqueue("alice","funded-new-"+threshold,"fundedJob",{n:1});
  assert.deepEqual(shape(fresh),{ok:false,code:"WIRE.RULE_REFUSED",appCode:"NO_CREDIT",msg:"Not enough credit"},JSON.stringify(fresh));

  // 9. The generated clients see the typed refusal (TypeScript result, Python result and the refusal helper).
  if(strict){
   const alice=await tsClient(f,"alice");
   const viaTs=await alice.apply({apply:"Lot.ship",target:{ids:["6"]}},{key:"ts-6"});
   assert.equal(viaTs.ok,false);assert.equal(viaTs.code,"WIRE.RULE_REFUSED");assert.equal(viaTs.appCode,"NOT_READY");assert.equal(viaTs.msg,"Lot is not ready to ship");
   const {ruleRefusal}=await import("file://"+sdkEntry);
   const refusal=ruleRefusal(viaTs);
   assert.equal(refusal?.appCode,"NOT_READY");assert.equal(refusal?.message,"Lot is not ready to ship");
   assert.equal(ruleRefusal({ok:false,code:"WIRE.EXTENSION_REJECTED",appCode:"NOT_READY",msg:"x"}),undefined,"only a declared refusal");
   assert.equal(ruleRefusal({ok:false,code:"WIRE.RULE_REFUSED",appCode:"not ready",msg:"x"}),undefined,"a malformed appCode is not trusted");
   await assert.rejects(()=>alice.operation("quote",{level:55}),(error)=>{assert.equal(error.code,"WIRE.RULE_REFUSED");assert.equal(error.appCode,"NOT_READY");assert.equal(error.message,"Lot is not ready to ship");return true;});
   const py=pythonRun(f,`
from aip_sdk import rule_refusal
result = client.apply({"apply": "Lot.ship", "target": {"ids": ["6"]}}, key="py-6")
refused = rule_refusal(result)
try:
    client.operation("quote", {"level": 55})
    raised = None
except Exception as error:
    raised = {"code": error.code, "app_code": error.app_code, "message": str(error)}
print(json.dumps({"code": result["code"], "app_code": refused.app_code if refused else None, "message": str(refused) if refused else None, "raised": raised}))
`,{token:"alice"});
   assert.deepEqual(py,{code:"WIRE.RULE_REFUSED",app_code:"NOT_READY",message:"Lot is not ready to ship",raised:{code:"WIRE.RULE_REFUSED",app_code:"NOT_READY",message:"Lot is not ready to ship"}});
  }
  console.log(JSON.stringify({threshold,listings:listings.rows.length,shipLow:shape(lowShip),quoteLow:shape(low),reserveLow:shape(reserveLow)}));
 }finally{await f.stop();}
});
