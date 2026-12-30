// SEC-03: actual typed write → durable audit → operator read-only CLI.
import assert from "node:assert/strict";
import {createHash} from "node:crypto";
import {after,test} from "node:test";
import {binary,cleanupTemp,run,startFixture} from "../test-support/service-fixture.mjs";
import {pythonRun,sdkEntry,tsClient} from "./final-support.mjs";
const definition=`resource Curator { fields { id: Id } rows read when true }
actor Curator
resource Exhibit {
 fields { id: Id; owner: Curator; reviewed: Bool; label: Text(1..30) }
 rows read when owner = actor
 transition review { from reviewed = false; allow owner = actor; to reviewed = true }
 transition rename { from true; allow owner = actor; patch label }
 expose read { select id,reviewed,label; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
 expose apply review { target id; bulk maxRows 1 }
 expose apply rename { target id; bulk maxRows 1 }
}`;
const seed="INSERT INTO ${S}.curator(id) VALUES(1),(2); INSERT INTO ${S}.exhibit(id,owner_id,reviewed,label) VALUES(10,1,false,'A'),(20,2,false,'B'),(30,1,false,'C');";
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary operator audit trace, filters and pages ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{alice:1,bob:2},sdkImport:sdkEntry});
 try{
  const id=n=>wire==="safe"?n:String(n),apply=n=>({apply:"Exhibit.review",target:{ids:[id(n)]}});
  const infra="aip_infra_"+createHash("sha256").update(f.schema).digest("hex").slice(0,52);
  const oracle=()=>JSON.parse(f.sql("SELECT COALESCE(json_agg(json_build_object('id',id,'actorId',actor_id,'via',via,'requestKey',request_key,'resource',resource,'transition',transition,'targetId',target_id,'before',before,'after',after,'traceId',trace_id) ORDER BY id DESC),'[]'::json) FROM "+infra+".aip_audit"));
  const fields=r=>({id:r.id,actorId:r.actorId,via:r.via,requestKey:r.requestKey,resource:r.resource,transition:r.transition,targetId:r.targetId,before:r.before,after:r.after,traceId:r.traceId});
  const audit=(...args)=>JSON.parse(run(binary,["service","audit","--config",f.configPath,"list",...args]));
  assert.deepEqual(oracle(),[]);assert.deepEqual(audit().audit,[]);
  const trace="47f4dfe3a6ee4935a1c5590d77e5faaf";
  const raw=(await f.post("/apply",{request:apply(10),key:"trace-review"},{token:"alice",headers:{traceparent:"00-"+trace+"-b7ad6b7169203331-01"}})).body;
  assert.equal(raw.ok,true,JSON.stringify(raw));assert.deepEqual(raw.changed,[id(10)]);
  const alice=await tsClient(f,"alice");
  const rename={apply:"Exhibit.rename",target:{ids:[id(10)]},values:{label:"A reviewed"}};
  const renamed=await alice.apply(rename,{key:"ts-rename"});assert.equal(renamed.ok,true);
  const py=pythonRun(f,`
n=20 if binding.ID_WIRE=="safe-number-v13" else "20"
r=binding.apply_exhibit_review(client,{"ids":[n]},key="python-review")
print(json.dumps(r))
`,{token:"bob"});assert.equal(py.ok,true);assert.deepEqual(py.changed,[id(20)]);
  const pre=oracle();assert.equal(pre.length,3);assert.equal(pre[2].traceId,trace);
  for(const row of pre)assert.match(row.traceId,/^[0-9a-f]{32}$/u);
  assert.equal(new Set(pre.map(r=>r.traceId)).size,3);
  assert.deepEqual(pre.map(r=>[r.actorId,r.targetId,r.transition,r.requestKey]),[[2,20,"review","python-review"],[1,10,"rename","ts-rename"],[1,10,"review","trace-review"]]);
  assert.deepEqual(pre[0].before,{reviewed:false});assert.deepEqual(pre[0].after,{reviewed:true});
  assert.deepEqual(pre[1].before,{label:"A"});assert.deepEqual(pre[1].after,{label:"A reviewed"});
  assert.deepEqual(pre[2].before,{reviewed:false});assert.deepEqual(pre[2].after,{reviewed:true});
  const failed=await alice.bundle({atomic:[apply(30),apply(30)]},{key:"rolled-back"});
  assert.equal(failed.ok,false,JSON.stringify(failed));assert.equal(failed.code,"WIRE.INVALID_STATE");
  const denied=await alice.apply(apply(20),{key:"hidden-other"});assert.equal(denied.ok,false);assert.equal(denied.code,"WIRE.MISSING_TARGET");
  const replay=await alice.apply(rename,{key:"ts-rename"});assert.equal(replay.ok,true);assert.equal(replay.replayed,true);
  assert.equal(f.sql("SELECT reviewed FROM ${S}.exhibit WHERE id=30"),"f");
  assert.deepEqual(oracle(),pre);
  const all=audit();assert.equal(all.ok,true);assert.equal(all.nextBeforeId,null);
  assert.deepEqual(all.audit.map(fields),pre);
  for(const row of all.audit){assert.equal(row.operator,null);assert.equal(row.subjectId,null);assert.equal(row.delegationId,null);assert.match(row.recordedAt,/Z$/u);}
  const first=audit("--limit","2");assert.deepEqual(first.audit.map(fields),pre.slice(0,2));assert.equal(first.nextBeforeId,pre[1].id);
  const rest=audit("--limit","2","--before-id",String(first.nextBeforeId));assert.deepEqual(rest.audit.map(fields),pre.slice(2));assert.equal(rest.nextBeforeId,null);
  const intersect=audit("--resource","Exhibit","--actor","1","--target-id","10","--via","apply","--trace-id",trace,"--request-key","trace-review");
  assert.deepEqual(intersect.audit.map(fields),[pre[2]]);
  for(const args of [["--actor","2","--trace-id",trace],["--request-key","rolled-back"],["--request-key","hidden-other"],["--since","2099-01-01T00:00:00Z"]])assert.deepEqual(audit(...args).audit,[]);
  const invalid=run(binary,["service","audit","--config",f.configPath,"list","--limit","0"],{allowFail:true});
  assert.notEqual(invalid.status,0);assert.equal(JSON.parse(invalid.stderr).code,"BAD_AUDIT_QUERY");
  // The operator tool is not an HTTP route on the ordinary data service.
  const route=await f.post("/audit",{}, {token:"alice"});assert.equal(route.body.ok,false);assert.equal(route.body.code,"WIRE.NOT_FOUND");
  for(const token of [f.tokens.alice,f.tokens.bob])assert.equal(JSON.stringify(all).includes(token),false);
  await f.restart();assert.deepEqual(audit().audit.map(fields),pre);assert.deepEqual(oracle(),pre);
  console.log(JSON.stringify({wire,auditCount:all.audit.length,filters:intersect.audit.length,pageSizes:[first.audit.length,rest.audit.length],failed:failed.code,denied:denied.code,route:route.body.code}));
 }finally{await f.stop();}
});
