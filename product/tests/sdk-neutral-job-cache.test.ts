import assert from "node:assert/strict";
import {test} from "node:test";
import {connect} from "../sdk/transport/transport.ts";

// Test protocol only: independent calibration background run affects cached
// inspection views; no actual external worker or authorization is simulated.
const fp="5".repeat(64),runId="e55fc53c-104d-4d69-a6ce-317f0a7af322",operation="recalculate";
const query={read:"CalibrationSummary",select:["id"]};
const json=(body:unknown)=>new Response(JSON.stringify(body),{headers:{"content-type":"application/json"}});
const receipt=(state:string,extra:Record<string,unknown>={})=>({ok:true,contractFingerprint:fp,run:{id:runId,operation,state,attempt:state==="QUEUED"?0:1,...extra}});
type Step={path:string,body:unknown,error?:boolean};
function transport(steps:Step[]){
 let reads=0,actions=0;const observed:{path:string,body:unknown}[]=[];
 const client=connect("https://calibration.invalid","fixture-token",async(input,init)=>{
  const path=new URL(String(input)).pathname;
  if(path==="/session")return json({ok:true,principal:{actorId:"12"},remainingMs:60000});
  const body=JSON.parse(String(init?.body));
  if(path==="/read"){
   assert.deepEqual(body,{query});
   return json({ok:true,contractFingerprint:fp,deps:["CalibrationSummary","Instrument"],rows:[{revision:++reads}],maxAgeMs:60000});
  }
  observed.push({path,body});const s=steps[actions++];assert.ok(s,"unplanned managed request");assert.equal(path,s.path);
  if(s.error)throw new TypeError("fixture connection lost");
  return json(s.body);
 },{contractFingerprint:fp});
 return {client,observed,reads:()=>reads,actions:()=>actions};
}
const enqueue={operation,input:{},key:"calibration-key"};

test("neutral job observation invalidates cached views only after terminal or result receipts",async t=>{
 const cases:[
  string,string,unknown,unknown,boolean
 ][]=[
  ["queued admission","/jobs/enqueue",enqueue,receipt("QUEUED"),false],
  ["running observation","/jobs/status",{id:runId},receipt("RUNNING"),false],
  ["successful terminal","/jobs/status",{id:runId},receipt("SUCCEEDED"),true],
  ["failed terminal","/jobs/status",{id:runId},receipt("FAILED"),true],
  ["cancelled terminal","/jobs/status",{id:runId},receipt("CANCELLED"),true],
  ["result retrieval","/jobs/result",{id:runId},{ok:true,contractFingerprint:fp,id:runId,operation,output:{}},true]
 ];
 for(const [label,path,body,response,invalidates] of cases)await t.test(label,async()=>{
  const f=transport([{path,body:response}]);const old=await f.client.read(query);
  assert.deepEqual(old.rows,[{revision:1}]);assert.equal((await f.client.read(query)).cached,true);assert.equal(f.reads(),1);
  await f.client.callManaged(path,body);
  assert.deepEqual(f.observed,[{path,body}]);assert.equal(f.actions(),1);
  const after=await f.client.read(query);
  assert.equal(after.cached,!invalidates);assert.deepEqual(after.rows,[{revision:invalidates?2:1}]);
  assert.equal(f.reads(),invalidates?2:1);
  assert.equal((await f.client.read(query)).cached,true);
 });
});

test("neutral uncertain managed mutations never auto-repeat or preserve stale views",async t=>{
 const responses=[
  {label:"transport lost",body:null,error:true,rejected:true},
  {label:"unknown commit",body:{ok:false,code:"WIRE.COMMIT_UNKNOWN"},error:false,rejected:true},
  {label:"bad envelope",body:{ok:"maybe"},error:false,rejected:true},
  {label:"unknown state",body:receipt("UNRECOGNIZED"),error:false,rejected:false},
  {label:"conflicting state aliases",body:receipt("RUNNING",{status:"SUCCEEDED"}),error:false,rejected:false},
  {label:"object state",body:{ok:true,contractFingerprint:fp,run:{id:runId,state:{toString:null}}},error:false,rejected:false}
 ];
 for(const path of ["/jobs/enqueue","/jobs/cancel"])for(const fault of responses)await t.test(path+" "+fault.label,async()=>{
  const f=transport([{path,body:fault.body,error:fault.error}]);
  await f.client.read(query);assert.equal((await f.client.read(query)).cached,true);
  const body=path==="/jobs/enqueue"?enqueue:{id:runId};
  const rpc=f.client.callManaged(path,body);
  if(fault.rejected)await assert.rejects(rpc);else await rpc; // raw transport invalidates; typed receipt validation owns refusal
  assert.equal(f.actions(),1);assert.deepEqual(f.observed,[{path,body}]);
  const refreshed=await f.client.read(query);
  assert.equal(refreshed.cached,false);assert.deepEqual(refreshed.rows,[{revision:2}]);assert.equal(f.reads(),2);
  assert.equal((await f.client.read(query)).cached,true);
 });
});
