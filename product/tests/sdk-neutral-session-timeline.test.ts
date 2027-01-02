import assert from "node:assert/strict";
import {test} from "node:test";
import {WriteUnsettled} from "../sdk/transport/transport.ts";
import {ScopeChanged} from "../sdk/engine/cache.ts";
import {barrier,dashboard,fingerprint,inspection,json,principal,receipt,sameBody,timeline,visible} from "./sdk-neutral-protocol-timeline.ts";

test("verified station principal renews credential, replays only its own unsettled journal",async()=>{
 const {client,traffic,calls}=timeline(c=>{
  if(c.path==="/read")return json(visible());
  if(c.token==="Bearer initial")throw new TypeError("ack lost");
  return json(receipt);
 });
 await client.read(dashboard);
 await assert.rejects(client.apply(inspection,{key:"rotation",retries:0}),(e:unknown)=>e instanceof WriteUnsettled&&e.code==="CLIENT.WRITE_UNSETTLED");
 await assert.rejects(client.replaceSession("foreign"),{name:"ScopeConflict",code:"CLIENT.SCOPE_CONFLICT"});
 await assert.rejects(client.replaceSession("denied"),{code:"WIRE.UNAUTHENTICATED"});
 assert.deepEqual(await client.retryPending(),[]);
 assert.deepEqual(client.pending(),["rotation"]);
 assert.ok(traffic().every(c=>c.token==="Bearer initial"));
 const done=await client.replaceSession("renewed");
 assert.equal(done.length,1);assert.equal(done[0].replayed,true);
 const writes=traffic().filter(c=>c.path==="/apply");
 assert.equal(writes.length,3);sameBody(writes,inspection,"rotation");
 assert.deepEqual(writes.map(c=>c.token),["Bearer initial","Bearer initial","Bearer renewed"]);
 assert.deepEqual(client.pending(),[]);
 assert.equal((await client.read(dashboard)).stored,true);
 assert.deepEqual(await client.session(),{actorId:"41"});
 assert.equal(calls.filter(c=>c.path==="/session").length,4);
});

test("anonymous pending journal cannot move to authenticated actor",async()=>{
 const {client,traffic}=timeline(()=>{throw new TypeError("lost")},{token:null});
 await assert.rejects(client.apply(inspection,{key:"anonymous",retries:0}),WriteUnsettled);
 await assert.rejects(client.replaceSession("renewed"),{name:"ScopeConflict",code:"CLIENT.SCOPE_CONFLICT"});
 assert.deepEqual(client.pending(),["anonymous"]);
 assert.equal(traffic().length,1);assert.equal(traffic()[0].token,null);
});

test("session discovery fails before mutation and encodes only exact signed principal IDs",async t=>{
 const lost=timeline(()=>{throw Error("unexpected apply")},{session:()=>{throw new TypeError("session unavailable")}});
 await assert.rejects(lost.client.apply(inspection,{key:"never-sent",retries:0}),TypeError);
 assert.deepEqual(lost.traffic(),[]);assert.deepEqual(lost.client.pending(),[]);
 for(const actor of [1,"01","-0","9223372036854775808","-9223372036854775809",null]){
  await t.test("invalid "+JSON.stringify(actor),async()=>{
   const {client,traffic}=timeline(()=>json(receipt),{session:()=>json(principal(actor,1000))});
   await assert.rejects(client.apply(inspection,{retries:0}),{code:"CLIENT.PROTOCOL_ERROR"});
   assert.deepEqual(traffic(),[]);assert.deepEqual(client.pending(),[]);
  });
 }
 for(const actor of ["9223372036854775807","-9223372036854775808"]){
  await t.test("exact "+actor,async()=>{
   const {client,calls}=timeline(()=>json(receipt),{session:()=>json(principal(actor))});
   assert.deepEqual(await client.session(),{actorId:actor});assert.deepEqual(await client.session(),{actorId:actor});
   assert.deepEqual(calls.map(c=>c.path),["/session"]);
   assert.equal((await client.apply(inspection,{retries:0})).ok,true);
   await client.replaceSession("renewed");
   assert.deepEqual(await client.session(),{actorId:actor});
  });
 }
});

test("old read and old pure operation cannot publish after credential generation advances",async t=>{
 for(const kind of ["read","operation"] as const)await t.test(kind,async()=>{
  const hold=barrier();
  const {client,traffic}=timeline(async c=>{
   if(c.token==="Bearer initial")await hold.hold();
   return json(c.path==="/read"?{...visible(c.token),contractFingerprint:fingerprint}:{ok:true,contractFingerprint:fingerprint,output:c.token});
  },{settings:{contractFingerprint:fingerprint}});
  const invoke=()=>kind==="read"?client.read(dashboard):client.callOperation("calculateCalibration",{});
  const pending=invoke();const rejection=assert.rejects(pending,ScopeChanged);await hold.entered;
  try{await client.replaceSession("renewed")}finally{hold.release()}
  await rejection;assert.equal(client.cache.size(),0);
  const current=await invoke();
  if(kind==="read")assert.deepEqual((current as {rows:unknown[]}).rows,["Bearer renewed"]);else assert.equal(current,"Bearer renewed");
  assert.deepEqual(traffic().map(c=>c.token),["Bearer initial","Bearer renewed"]);
 });
});

test("serialized renewals retain last token and same-token renewal expires old read generation",async()=>{
 const gate=barrier();
 const {client,traffic,calls}=timeline(c=>json(visible(c.token)),{session:async c=>{if(c.token==="Bearer intermediate")await gate.hold();return json(principal())}});
 await client.read(dashboard);assert.equal((await client.read(dashboard)).cached,true);
 const first=client.replaceSession("intermediate");await gate.entered;
 const second=client.replaceSession("latest");
 try{assert.deepEqual(calls.filter(c=>c.path==="/session").map(c=>c.token),["Bearer initial","Bearer intermediate"])}finally{gate.release()}
 await Promise.all([first,second]);
 assert.equal((await client.read(dashboard)).cached,false);assert.equal(traffic().at(-1)?.token,"Bearer latest");
 await client.replaceSession("latest");
 assert.equal((await client.read(dashboard)).cached,false);
 assert.deepEqual(traffic().map(c=>c.token),["Bearer initial","Bearer latest","Bearer latest"]);
});

test("active old-write flight cannot overwrite recovered outcome or become discardable during renewal",async t=>{
 for(const recovered of [true,false])await t.test(recovered?"new generation replay settles":"new generation loss keeps fence",async()=>{
  const hold=barrier();
  const {client,traffic}=timeline(async c=>{
   if(c.path==="/read")return json(visible());
   if(c.token==="Bearer initial"){await hold.hold();if(!recovered)throw new TypeError("initial ack lost");return json({ok:false,code:"WIRE.TOKEN_EXPIRED"})}
   if(!recovered)throw new TypeError("renewed ack lost");return json(receipt);
  });
  const write=client.apply(inspection,{key:"rotation-flight",retries:0});
  const result=recovered?write:assert.rejects(write,WriteUnsettled);
  await hold.entered;
  try{
   const renewed=await client.replaceSession("renewed");
   assert.equal(renewed.length,recovered?1:0);
   if(recovered){assert.equal(renewed[0].replayed,true);assert.deepEqual(client.pending(),[])}
   else{
    assert.equal(client.discardPending("rotation-flight"),false);
    assert.deepEqual(client.pending(),["rotation-flight"]);assert.equal((await client.read(dashboard)).stored,false);
   }
  }finally{hold.release()}
  const oldResult=await result;
  if(recovered)assert.equal((oldResult as {replayed?:boolean}).replayed,true);
  else assert.equal(client.discardPending("rotation-flight"),true);
  assert.deepEqual(client.pending(),[]);assert.equal((await client.read(dashboard)).stored,true);
  const writes=traffic().filter(c=>c.path==="/apply");
  assert.deepEqual(writes.map(c=>c.token),["Bearer initial","Bearer renewed"]);sameBody(writes,inspection,"rotation-flight");
 });
});

test("fresh identity observation failure clears cache, fences active calls, preserves journal",async t=>{
 for(const previouslyExpired of [false,true])await t.test(previouslyExpired?"after expiry observation":"clean verified generation",async()=>{
 let mode:"normal"|"expired"|"different"="normal";const readHold=barrier(),writeHold=barrier();let hold=false;
 const {client,traffic}=timeline(async c=>{
  if(hold&&c.token==="Bearer initial")await (c.path==="/read"?readHold:writeHold).hold();
  return json(c.path==="/read"?visible(c.token):receipt);
 },{session:c=>json(c.token==="Bearer renewed"?principal():mode==="expired"?{ok:false,code:"WIRE.TOKEN_EXPIRED"}:principal(mode==="different"?"42":"41"))});
 assert.deepEqual(await client.checkSession(),{actorId:"41",remainingMs:60000});
 if(previouslyExpired){
  await client.read(dashboard);assert.equal((await client.read(dashboard)).cached,true);
  mode="expired";await assert.rejects(client.checkSession(),{code:"WIRE.TOKEN_EXPIRED"});
  assert.equal(client.cache.size(),0);assert.equal((await client.read(dashboard)).stored,false);assert.deepEqual(await client.session(),{actorId:"41"});
 }
 mode="normal";hold=true;
 const read=client.read(dashboard),write=client.apply(inspection,{key:"principal-fence",retries:2});
 const rr=assert.rejects(read,{code:"CLIENT.SCOPE_CHANGED"}),wr=assert.rejects(write,WriteUnsettled);
 await Promise.all([readHold.entered,writeHold.entered]);
 try{
  mode="different";await assert.rejects(client.checkSession(),{code:"WIRE.UNAUTHENTICATED"});
  const count=traffic().length;
  await assert.rejects(client.read(dashboard),{code:"WIRE.UNAUTHENTICATED"});
  await assert.rejects(client.apply(inspection,{key:"blocked",retries:0}),{code:"WIRE.UNAUTHENTICATED"});
  assert.equal(traffic().length,count);assert.deepEqual(client.pending(),["principal-fence"]);assert.deepEqual(await client.session(),{actorId:"41"});
 }finally{readHold.release();writeHold.release()}
 await Promise.all([rr,wr]);
 assert.deepEqual(client.pending(),["principal-fence"]);
 assert.equal(traffic().filter(c=>c.path==="/apply").length,1);
 assert.equal((await client.replaceSession("renewed"))[0].replayed,true);
 assert.deepEqual(client.pending(),[]);assert.equal((await client.read(dashboard)).stored,true);
 });
});

test("fresh session check in flight cannot overwrite renewed generation",async()=>{
 const gate=barrier();let initialChecks=0;
 const {client}=timeline(()=>json(receipt),{session:async c=>{
  if(c.token==="Bearer initial"&&++initialChecks===2)await gate.hold();
  return json(principal());
 }});
 await client.session();const check=client.checkSession();const refused=assert.rejects(check,{code:"CLIENT.SCOPE_CHANGED"});
 await gate.entered;try{await client.replaceSession("renewed")}finally{gate.release()}
 await refused;assert.deepEqual(await client.checkSession(),{actorId:"41",remainingMs:60000});
});

test("pure operation accepts explicit null only and rejects overflow without leaking body lock",async()=>{
 let index=0;const frames=[new Response(JSON.stringify({ok:true,contractFingerprint:fingerprint})),new Response(JSON.stringify({ok:true,contractFingerprint:fingerprint,output:null})),new Response('{"ok":true,"contractFingerprint":"'+fingerprint+'","output":1e999}')];
 const {client,traffic}=timeline(()=>frames[index++],{settings:{contractFingerprint:fingerprint}});
 await assert.rejects(client.callOperation("calculateCalibration",{value:Infinity}),{code:"WIRE.BAD_VALUE"});assert.deepEqual(traffic(),[]);
 await assert.rejects(client.callOperation("calculateCalibration",{}),{code:"CLIENT.PROTOCOL_ERROR"});
 assert.equal(await client.callOperation("calculateCalibration",{}),null);
 await assert.rejects(client.callOperation("calculateCalibration",{}),{code:"CLIENT.PROTOCOL_ERROR"});
 assert.equal(frames[2].body?.locked,false);assert.equal(traffic().length,3);
});

test("fresh session metadata rejects malformed observed lifetime and supports anonymous shape",async()=>{
 for(const remainingMs of [0,1.5,true,Number.MAX_SAFE_INTEGER+1,null]){
  const {client,traffic}=timeline(()=>json(receipt),{session:()=>json(principal("41",remainingMs))});
  await assert.rejects(client.checkSession(),{code:"CLIENT.PROTOCOL_ERROR"});
  assert.deepEqual(traffic(),[]);
 }
 const {client}=timeline(()=>json(receipt),{token:null});
 assert.deepEqual(await client.checkSession(),{actorId:null,remainingMs:null});
});
