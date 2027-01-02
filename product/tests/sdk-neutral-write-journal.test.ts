import assert from "node:assert/strict";
import {test} from "node:test";
import {WriteUnsettled} from "../sdk/transport/transport.ts";
import {barrier,dashboard,inspection,json,receipt,sameBody,timeline,visible} from "./sdk-neutral-protocol-timeline.ts";

test("uncertain calibration journal retains implicit identity across retries and isolates a different intent",async()=>{
 let online=false;
 const {client,traffic}=timeline(c=>{if(!online)throw new TypeError("ack unavailable");return json(c.path==="/read"?visible():receipt)});
 await assert.rejects(client.apply(inspection,{retries:0}),WriteUnsettled);
 const key=client.pending()[0];
 assert.ok(key);
 await assert.rejects(client.apply(inspection,{retries:0}),WriteUnsettled);
 const other={apply:"Gauge.certify",target:{ids:["74"]}};
 online=true;
 const different=await client.apply(other,{retries:0});
 assert.equal(different.ok,true);
 assert.notEqual(traffic().at(-1)?.body.key,key);
 assert.deepEqual(client.pending(),[key]);
 assert.equal((await client.read(dashboard)).stored,false);
 const repaired=await client.apply(inspection,{retries:0});
 assert.equal(repaired.replayed,true);
 sameBody(traffic().filter(p=>p.body.key===key),inspection,key);
 assert.deepEqual(client.pending(),[]);
 assert.equal((await client.read(dashboard)).stored,true);
});

test("first refusal and retry-after-lost-ack have distinct journal settlement",async t=>{
 for(const code of ["WIRE.TOKEN_EXPIRED","WIRE.UNAUTHENTICATED","WIRE.BAD_REQUEST","WIRE.PAYLOAD_TOO_LARGE","WIRE.NOT_FOUND","WIRE.RATE_LIMITED","WIRE.DEPLOYMENT_CHANGED","WIRE.SCHEMA_MISMATCH","WIRE.SERVER_BUSY","WIRE.CIRCUIT_OPEN"]){
  await t.test(code,async()=>{
   const refusal={ok:false,code,retry:"later"};
   const first=timeline(c=>json(c.path==="/read"?visible():refusal));
   const refused=await first.client.apply(inspection,code==="WIRE.RATE_LIMITED"?{key:"initial-refusal"}:{key:"initial-refusal",retries:0});
   assert.deepEqual(refused,refusal);assert.deepEqual(first.client.pending(),[]);
   assert.equal(first.traffic().length,1);
   assert.equal((await first.client.read(dashboard)).stored,true);
   let attempt=0;
   const uncertain=timeline(()=>{if(++attempt===1)throw new TypeError("ack lost");return json(attempt<=3?refusal:receipt)});
   await assert.rejects(uncertain.client.apply(inspection,{key:"journal",retries:2}),(e:unknown)=>e instanceof WriteUnsettled&&e.retry==="later");
   assert.deepEqual(uncertain.client.pending(),["journal"]);
   assert.equal(uncertain.traffic().length,3);
   const recovered=await uncertain.client.retryPending();
   assert.equal(recovered.length,1);assert.equal(recovered[0].replayed,true);
   assert.deepEqual(uncertain.client.pending(),[]);
   assert.equal(uncertain.traffic().length,4);
   sameBody(uncertain.traffic(),inspection,"journal");
  });
 }
});

test("journal snapshot belongs to the original invocation, not caller or error object",async()=>{
 let attempt=0;
 const {client,traffic}=timeline(()=>{if(++attempt===1)throw new TypeError("ack lost");return json(receipt)});
 const original=structuredClone(inspection);
 await assert.rejects(client.apply(original,{key:"calibration",retries:0}),(e:unknown)=>{
  assert.ok(e instanceof WriteUnsettled);
  original.target.ids[0]="74";
  (e.request as typeof inspection).target.ids[0]="75";
  return true;
 });
 const collision=await client.apply(original,{key:"calibration",retries:0});
 assert.equal(collision.code,"WIRE.IDEMPOTENCY_MISMATCH");assert.equal(traffic().length,1);
 assert.equal((await client.retryPending())[0].replayed,true);
 sameBody(traffic(),inspection,"calibration");
 assert.deepEqual(client.pending(),[]);
});

test("active same-key callers share one physical attempt, cannot discard its cache fence",async t=>{
 for(const retry of [false,true])await t.test(retry?"automatic same-key recovery":"active refusal then explicit discard",async()=>{
  const gate=barrier();let writes=0;
  const {client,traffic}=timeline(async c=>{
   if(c.path==="/read")return json(visible());
   if(++writes===1){await gate.hold();throw new TypeError("ack lost")}
   return json(receipt);
  });
  const options=retry?{key:"active"}:{key:"active",retries:0};
  const one=client.apply(inspection,options);
  const first=retry?one:assert.rejects(one,WriteUnsettled);
  await gate.entered;
  const two=client.apply(inspection,options);
  const second=retry?two:assert.rejects(two,WriteUnsettled);
  try{
   assert.equal(client.discardPending("active"),false);
   assert.equal((await client.read(dashboard)).stored,false);
   assert.equal((await client.apply({...inspection,target:{ids:["75"]}},{key:"active"})).code,"WIRE.IDEMPOTENCY_MISMATCH");
   assert.deepEqual(client.pending(),["active"]);assert.equal(writes,1);
  }finally{gate.release()}
  const outcomes=await Promise.all([first,second]);
  if(retry){
   assert.deepEqual(outcomes[0],outcomes[1]);assert.equal(writes,2);assert.deepEqual(client.pending(),[]);
  }else{
   assert.equal(writes,1);assert.equal(client.discardPending("absent"),false);
   assert.equal(client.discardPending("active"),true);assert.equal(client.discardPending("active"),false);assert.deepEqual(client.pending(),[]);
  }
  sameBody(traffic().filter(c=>c.path==="/apply"),inspection,"active");
  assert.equal((await client.read(dashboard)).stored,true);
 });
});

test("retry batch rechecks later records after a blocked earlier item",async()=>{
 const hold=barrier();let recovering=false;
 const {client,traffic}=timeline(async c=>{
  if(!recovering)throw new TypeError("lost");
  if(c.body.key==="held")await hold.hold();
  return json(receipt);
 });
 for(const key of ["held","removed","finished"])await assert.rejects(client.apply(inspection,{key,retries:0}),WriteUnsettled);
 recovering=true;
 const batch=client.retryPending();await hold.entered;
 try{
  assert.equal(client.discardPending("removed"),true);
  assert.equal((await client.apply(inspection,{key:"finished",retries:0})).replayed,true);
 }finally{hold.release()}
 assert.deepEqual((await batch).map(x=>x.key),["held"]);
 assert.deepEqual(traffic().map(c=>c.body.key),["held","removed","finished","held","finished"]);
 assert.deepEqual(client.pending(),[]);
});

test("local invalid write JSON never reaches transport or creates pending ownership",async()=>{
 const {client,calls}=timeline(()=>{throw Error("unexpected dispatch")});
 const cycle:{self?:unknown}={};cycle.self=cycle;
 for(const value of [{bad:73n},cycle])await assert.rejects(client.apply(value,{key:"invalid",retries:0}),{code:"WIRE.BAD_VALUE",message:"Invalid write request JSON"});
 assert.deepEqual(calls,[]);assert.deepEqual(client.pending(),[]);
});

test("malformed reports of committed success or refusal cannot erase uncertain keys",async t=>{
 const malformed=[{}, {ok:true},{ok:false},{ok:true,tags:[73]},...[""," ","BAD_VALUE","CLIENT.PROTOCOL_ERROR","WIRE.","WIRE.1BAD","WIRE.bad","WIRE.BAD_VALUE\n","WIRE.BAD VALUE","WIRE.BAD.VALUE",null,123].map(code=>({ok:false,code}))];
 for(const frame of malformed)await t.test(JSON.stringify(frame),async()=>{
  // Even on the first response, malformed receipt shape cannot settle a key.
  const first=timeline(()=>json(frame));
  await assert.rejects(first.client.apply(inspection,{key:"first-frame",retries:0}),WriteUnsettled);
  assert.deepEqual(first.client.pending(),["first-frame"]);assert.equal(first.traffic().length,1);
  let attempt=0;
  const {client,traffic}=timeline(()=>{if(++attempt===1)throw new TypeError("ack lost");return json(attempt===2?frame:receipt)});
  await assert.rejects(client.apply(inspection,{retries:0}),WriteUnsettled);
  const key=client.pending()[0];
  await assert.rejects(client.apply(inspection,{retries:0}),WriteUnsettled);
  assert.deepEqual(client.pending(),[key]);
  const recovered=await client.apply(inspection,{retries:0});
  assert.equal(recovered.replayed,true);assert.equal(recovered.recovered,true);
  assert.deepEqual(client.pending(),[]);assert.equal(traffic().length,3);sameBody(traffic(),inspection,key);
 });
 for(const code of ["WIRE.INVALID_STATE","WIRE.FUTURE_REFUSAL_2"])await t.test(code,async()=>{
  let n=0;const {client,traffic}=timeline(()=>{if(++n===1)throw new TypeError("ack lost");return json({ok:false,code})});
  await assert.rejects(client.apply(inspection,{retries:0}),WriteUnsettled);
  const key=client.pending()[0];
  assert.equal((await client.apply(inspection,{retries:0})).code,code);
  assert.deepEqual(client.pending(),[]);assert.equal(traffic().length,2);sameBody(traffic(),inspection,key);
 });
});

test("explicit retryPending can observe an expired credential without declaring rollback",async()=>{
 let attempt=0;
 const {client,traffic}=timeline(()=>{if(++attempt===1)throw new TypeError("ack lost");return json(attempt===2?{ok:false,code:"WIRE.TOKEN_EXPIRED"}:receipt)});
 await assert.rejects(client.apply(inspection,{key:"expired-retry",retries:0}),WriteUnsettled);
 assert.deepEqual(await client.retryPending(),[]);
 assert.deepEqual(client.pending(),["expired-retry"]);
 assert.equal((await client.retryPending())[0].replayed,true);
 assert.deepEqual(client.pending(),[]);assert.equal(traffic().length,3);sameBody(traffic(),inspection,"expired-retry");
});

test("explicit abandonment after observed malformed refusal releases cache fence only on known key",async()=>{
 let writes=0;
 const {client,traffic}=timeline(c=>{
  if(c.path==="/read")return json(visible());
  if(++writes===1)throw new TypeError("ack lost");
  return json({ok:false,code:"WIRE.BAD_REQUEST"});
 });
 await assert.rejects(client.apply(inspection,{key:"discard-calibration",retries:0}),WriteUnsettled);
 assert.deepEqual(await client.retryPending(),[]);
 assert.deepEqual(client.pending(),["discard-calibration"]);
 assert.equal((await client.read(dashboard)).stored,false);
 assert.equal(client.discardPending("unrelated"),false);
 assert.equal(client.discardPending("discard-calibration"),true);
 assert.deepEqual(client.pending(),[]);assert.equal((await client.read(dashboard)).stored,true);
 sameBody(traffic().filter(c=>c.path==="/apply"),inspection,"discard-calibration");
});

test("preexecution refusal without retry hint is definitive only before the first lost acknowledgment",async t=>{
 for(const code of ["WIRE.TOKEN_EXPIRED","WIRE.UNAUTHENTICATED","WIRE.BAD_REQUEST","WIRE.PAYLOAD_TOO_LARGE","WIRE.NOT_FOUND"])await t.test(code,async()=>{
  const refusal={ok:false,code};
  const first=timeline(c=>json(c.path==="/read"?visible():refusal));
  assert.deepEqual(await first.client.apply(inspection,{key:"first-no-hint",retries:0}),refusal);
  assert.deepEqual(first.client.pending(),[]);assert.equal(first.traffic().length,1);
  assert.equal((await first.client.read(dashboard)).stored,true);
  let attempts=0;
  const uncertain=timeline(()=>{if(++attempts===1)throw new TypeError("ack lost");return json(attempts===2?refusal:receipt)});
  await assert.rejects(uncertain.client.apply(inspection,{key:"uncertain-no-hint",retries:1}),WriteUnsettled);
  assert.deepEqual(uncertain.client.pending(),["uncertain-no-hint"]);assert.equal(uncertain.traffic().length,2);
  const recovered=await uncertain.client.retryPending();
  assert.equal(recovered.length,1);assert.equal(recovered[0].replayed,true);
  assert.deepEqual(uncertain.client.pending(),[]);assert.equal(uncertain.traffic().length,3);
  sameBody(uncertain.traffic(),inspection,"uncertain-no-hint");
 });
});

test("repeated explicit-key invocation does not multiply pending fences before batch recovery",async()=>{
 let online=false;
 const {client,traffic}=timeline(c=>{
  if(c.path==="/read")return json(visible());
  if(!online)throw new TypeError("ack unavailable");
  return json(receipt);
 });
 for(let n=0;n<2;n++){
  await assert.rejects(client.apply(inspection,{key:"repeated-explicit",retries:0}),WriteUnsettled);
  assert.deepEqual(client.pending(),["repeated-explicit"]);
 }
 assert.equal((await client.read(dashboard)).stored,false);
 online=true;
 const recovered=await client.retryPending();
 assert.equal(recovered.length,1);assert.equal(recovered[0].replayed,true);
 assert.deepEqual(client.pending(),[]);assert.equal((await client.read(dashboard)).stored,true);
 const writes=traffic().filter(c=>c.path==="/apply");
 assert.equal(writes.length,3);sameBody(writes,inspection,"repeated-explicit");
});
