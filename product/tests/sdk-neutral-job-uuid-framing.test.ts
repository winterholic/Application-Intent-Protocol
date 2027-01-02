import assert from "node:assert/strict";
import {test} from "node:test";
import {createServer} from "node:http";
import {createJobsClient,type JobsBinding} from "../sdk/transport/jobs.ts";
import {connect} from "../sdk/transport/transport.ts";
import type {OperationDescriptors} from "../sdk/engine/generic.ts";

// Distinct neutral metrology example. These fixtures model the public SDK
// receipt shapes, not an application backend or any external authority.
const fingerprint="c".repeat(64);
const runId="0d0f6c00-29e0-4d8c-9000-6f5603e491ad";
const surfaceId="d2e65442-00d1-4b06-a6bb-e705eb987123";
const receiptId="4cda6905-c076-4af0-9527-408df5f3301a";
const envelope=(value:Record<string,unknown>)=>({ok:true,contractFingerprint:fingerprint,...value});
type Metrology={measure:{input:{surface:string};output:{reading:string}}};
const operations={
 measure:{
  input:{surface:{type:"Uuid",nullable:false}},
  output:{reading:{type:"Uuid",nullable:false}},
  lifetime:"durable" as const,effect:"managed" as const,deadlineMs:60000,
  dependencies:{worker:["database"],authorization:["database"]}
 }
} satisfies OperationDescriptors<Metrology>;
const descriptor:JobsBinding<Metrology>={fingerprint,idWire:"decimal-string-v13",operations};

test("neutral durable measurement carries declared UUID input and independently verified UUID output",async()=>{
 const calls:Array<{route:string;body:unknown}>=[];
 let invalidResult=false;
 const client=createJobsClient(async(route,body)=>{
  calls.push({route,body});
  if(route==="/jobs/enqueue")return envelope({run:{id:runId,operation:"measure",state:"QUEUED",attempt:0}});
  assert.equal(route,"/jobs/result");
  return envelope({id:runId,operation:"measure",output:{reading:invalidResult?"not-a-uuid":receiptId}});
 },descriptor);
 const pending=await client.enqueue("measure",{surface:surfaceId},{key:"measurement-1"});
 assert.equal(pending.status,"QUEUED");assert.equal(pending.id,runId);
 assert.deepEqual(calls,[{route:"/jobs/enqueue",body:{operation:"measure",input:{surface:surfaceId},key:"measurement-1",delayMs:0}}]);
 assert.deepEqual(await client.result(runId,"measure"),{reading:receiptId});
 assert.deepEqual(calls.at(-1),{route:"/jobs/result",body:{id:runId}});
 for(const bad of ["456",surfaceId.toUpperCase()]){
  await assert.rejects(client.enqueue("measure",{surface:bad},{key:"measurement-invalid"}),{code:"WIRE.BAD_VALUE"});
 }
 assert.equal(calls.length,2,"neither malformed input reached the transport");
 invalidResult=true;
 await assert.rejects(client.result(runId,"measure"),{code:"CLIENT.PROTOCOL_ERROR"});
 assert.equal(calls.length,3,"malformed result is a receipt failure, not a local input refusal");
});

type Framing="short"|"fixed"|"chunked"|"eof";
type Planned={route:"/events/read"|"/apply";framing:Framing;cursor?:string};
const confirmed="confirmed:station:43";
const initial="station:42";
const stream="calibration-receipts";
const request={apply:"Gauge.certify",target:{ids:[73]}};
const key="calibration-framing";
const requestId="req_metrology_frame";
test("actual loopback preserves journal identity and event cursor across incomplete HTTP framing", {timeout:15000},async()=>{
 const plan:Planned[]=[
  {route:"/events/read",framing:"short",cursor:"unconfirmed:station"},
  {route:"/apply",framing:"short"},
  {route:"/apply",framing:"fixed"},
  ...(["fixed","chunked","eof"] as const).map(framing=>({route:"/events/read" as const,framing,cursor:confirmed})),
  {route:"/events/read",framing:"short",cursor:"unconfirmed:watch"},
  {route:"/events/read",framing:"fixed",cursor:confirmed},
 ];
 const trace:Array<{route:string;body:unknown;raw:string;framing:Framing}>=[];
 const faults:unknown[]=[];
 let sessionCalls=0;
 const server=createServer(async(req,res)=>{
  try{
   const chunks:Buffer[]=[];let size=0;
   for await(const part of req){size+=part.length;assert.ok(size<=4096);chunks.push(part)}
   const raw=Buffer.concat(chunks).toString("utf8"),body=JSON.parse(raw),route=req.url??"";
   assert.equal(req.method,"POST");assert.equal(req.headers.authorization,"Bearer fixture-calibrator");
   let content:unknown,framing:Framing;
   if(route==="/session"){
    sessionCalls++;assert.deepEqual(body,{});
    content={ok:true,principal:{actorId:"41"},remainingMs:60000};framing="fixed";
   }else{
    const item=plan.shift();assert.ok(item,"unexpected extra request");
    assert.equal(route,item.route);assert.equal(req.headers["x-aip-contract"],fingerprint);
    framing=item.framing;trace.push({route,body,raw,framing});
    if(route==="/events/read"){
     assert.deepEqual(body,{stream,after:initial,limit:100});
     content=envelope({events:[{cursor:item.cursor,payload:{sample:43}}],cursor:item.cursor});
    }else{
     assert.deepEqual(body,{request,key});
     content=envelope({changed:[73],unchanged:[],tags:["Gauge"],replayed:framing!=="short"});
    }
   }
   const bytes=Buffer.from(JSON.stringify(content));
   res.setHeader("content-type","application/json");
   res.setHeader("connection","close");
   res.setHeader("x-request-id",requestId);
   if(framing==="fixed"||framing==="short")res.setHeader("content-length",bytes.length+(framing==="short"?23:0));
   else if(framing==="chunked")res.setHeader("transfer-encoding","chunked");
   else res.useChunkedEncodingByDefault=false;
   res.flushHeaders();
   res.end(bytes);
  }catch(error){faults.push(error);if(!res.headersSent)res.writeHead(500,{connection:"close"});res.end()}
 });
 await new Promise<void>((resolve,reject)=>{server.once("error",reject);server.listen(0,"127.0.0.1",resolve)});
 const address=server.address();assert.ok(address&&typeof address!=="string");
 try{
  const raw=connect("http://127.0.0.1:"+address.port,"fixture-calibrator",fetch,{contractFingerprint:fingerprint});
  const managed=createJobsClient(raw.callManaged,descriptor,raw.eventScope);
  await assert.rejects(managed.events.read(stream,{after:initial}),{code:"CLIENT.NETWORK_ERROR",requestId});
  assert.equal(trace.length,1);
  await assert.rejects(raw.apply(request,{key,retries:0}),{code:"CLIENT.WRITE_UNSETTLED",requestId});
  assert.deepEqual(raw.pending(),[key]);assert.equal(trace.length,2);
  const settled=await raw.retryPending();
  assert.equal(settled.length,1);assert.equal(settled[0].ok,true);assert.equal(settled[0].replayed,true);
  assert.deepEqual(raw.pending(),[]);assert.equal(trace.length,3);
  assert.equal(trace[1].raw,trace[2].raw,"same-key retry repeats the exact serialized request");
  for(const framing of ["fixed","chunked","eof"]){
   const page=await managed.events.read(stream,{after:initial});
   assert.deepEqual(page,{cursor:confirmed,events:[{cursor:confirmed,payload:{sample:43}}]});
   assert.equal(trace.at(-1)?.framing,framing);
  }
  // Queue already fixes the causal sequence: the short frame is observed
  // before the retry frame, without a timer or out-of-band test mutation.
  const watch=managed.events.watch(stream,{after:initial,intervalMs:50});
  try{
   assert.deepEqual(await watch.next(),{done:false,value:{cursor:confirmed,payload:{sample:43}}});
  }finally{await watch.return()}
  assert.equal(trace.length,8);
  assert.deepEqual(trace.filter(x=>x.route==="/events/read").map(x=>x.framing),["short","fixed","chunked","eof","short","fixed"]);
  assert.ok(trace.filter(x=>x.route==="/events/read").every(x=>(x.body as {after:string}).after===initial));
  assert.deepEqual(plan,[]);assert.deepEqual(faults,[]);assert.equal(sessionCalls,1);
 }finally{server.closeAllConnections();await new Promise<void>((resolve,reject)=>server.close(e=>e?reject(e):resolve()))}
});
