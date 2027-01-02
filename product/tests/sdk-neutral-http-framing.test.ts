import assert from "node:assert/strict";
import {test} from "node:test";
import {createServer} from "node:http";
import {once} from "node:events";
import {connect,WriteUnsettled} from "../sdk/transport/transport.ts";
import {correlation,dashboard,fingerprint,inspection,principal,receipt,visible} from "./sdk-neutral-protocol-timeline.ts";

// Actual native fetch framing over an owned ephemeral loopback listener. No
// requests or credentials are sent elsewhere; the fixture supplies wire frames,
// not a production backend or any historical application behavior.
type Packet={status:number;payload:string;media?:string;chunked?:boolean;location?:string};
type Exchange={route:string;body:unknown};
const frame=(status:number,value:unknown,extra:Partial<Packet>={}):Packet=>({status,payload:JSON.stringify(value),media:"application/json",...extra});
async function loopback(packets:Packet[],scenario:(client:ReturnType<typeof connect>,log:Exchange[])=>Promise<void>,maxResponseBytes=2048){
 const log:Exchange[]=[],faults:unknown[]=[];let next=0;
 const listener=createServer(async(req,res)=>{
  try{
   const bytes:Buffer[]=[];let size=0;
   for await(const part of req){size+=part.length;assert.ok(size<=4096);bytes.push(part)}
   assert.equal(req.method,"POST");assert.equal(req.headers.authorization,"Bearer calibration-test");
   const route=req.url??"",body=JSON.parse(Buffer.concat(bytes).toString("utf8"));
   let packet:Packet;
   if(route==="/session"){assert.deepEqual(body,{});packet=frame(200,principal())}
   else{
    assert.ok(route==="/read"||route==="/apply","unexpected endpoint or followed redirect");
    assert.equal(req.headers["x-aip-contract"],fingerprint);
    log.push({route,body});assert.ok(next<packets.length,"unexpected additional request");packet=packets[next++];
   }
   const headers:Record<string,string|number>={connection:"close","x-request-id":correlation};
   if(packet.media!==undefined)headers["content-type"]=packet.media;
   if(!packet.chunked)headers["content-length"]=Buffer.byteLength(packet.payload);
   if(packet.location!==undefined)headers.location=packet.location;
   res.writeHead(packet.status,headers);
   if(packet.chunked){for(let i=0;i<packet.payload.length;i+=257)res.write(packet.payload.slice(i,i+257));res.end()}
   else res.end(packet.payload);
  }catch(error){faults.push(error);if(!res.headersSent)res.writeHead(500,{connection:"close"});res.end()}
 });
 listener.listen(0,"127.0.0.1");await once(listener,"listening");
 try{
  const addr=listener.address();assert.ok(addr&&typeof addr!=="string");
  const client=connect("http://127.0.0.1:"+addr.port,"calibration-test",fetch,{contractFingerprint:fingerprint,maxResponseBytes});
  await scenario(client,log);
  assert.deepEqual(faults,[]);assert.equal(next,packets.length);
 }finally{
  listener.closeAllConnections();await new Promise<void>((resolve,reject)=>listener.close(error=>error?reject(error):resolve()));
 }
}
const rows={...visible(),contractFingerprint:fingerprint};
const committed={...receipt,contractFingerprint:fingerprint};
const goodRead=frame(200,rows);
const protocol=(error:unknown)=>!!error&&typeof error==="object"&&"code" in error&&error.code==="CLIENT.PROTOCOL_ERROR";

test("actual HTTP media and bounded content framing refuse non-contract bodies before cache admission",async t=>{
 const huge={...rows,rows:["x".repeat(10000)]};
 for(const [name,packet] of [
  ["proxy HTML",{status:502,payload:"<html><body>Gateway unavailable</body></html>",media:"text/html"}],
  ["declared large",frame(200,huge)],
  ["chunked large",frame(200,huge,{chunked:true})]
 ] as [string,Packet][])await t.test(name,()=>loopback([packet,frame(200,rows,{media:"application/json; charset=utf-8"})],async(client,log)=>{
  await assert.rejects(client.read(dashboard),protocol);
  assert.equal(client.cache.size(),0);assert.equal(log.length,1);
  assert.deepEqual((await client.read(dashboard)).rows,rows.rows);
  assert.equal((await client.read(dashboard)).cached,true);assert.equal(log.length,2);
 }));
});

test("actual contradictory read status cannot settle positive JSON and negative JSON retains diagnostics",async t=>{
 for(const status of [401,429,502,307])await t.test("status "+status,()=>loopback([
  frame(status,rows,status===307?{location:"/not-an-api"}:{}),frame(201,rows)
 ],async(client,log)=>{
  if(status===307)await assert.rejects(client.read(dashboard));
  else await assert.rejects(client.read(dashboard),(error:any)=>protocol(error)&&error.requestId===correlation&&error.retry===undefined);
  assert.equal(log.length,1);assert.equal(client.cache.size(),0);
  assert.deepEqual((await client.read(dashboard)).rows,rows.rows);
  assert.equal(log.length,2);
 }));
 const table=[{status:401,code:"WIRE.UNAUTHENTICATED",retry:"reauthenticate"},{status:429,code:"WIRE.RATE_LIMITED",retry:"later"},{status:500,code:"WIRE.INTERNAL",retry:"never"}];
 await loopback([...table.map(x=>frame(x.status,{ok:false,code:x.code,retry:x.retry})),goodRead],async(client,log)=>{
  for(const refusal of table){
   await assert.rejects(client.read(dashboard),(error:any)=>error.code===refusal.code&&error.retry===refusal.retry&&error.requestId===correlation);
   assert.equal(client.cache.size(),0);
  }
  assert.deepEqual((await client.read(dashboard)).rows,rows.rows);assert.equal(log.length,4);
 });
});

test("actual positive error-status write envelopes cannot falsely settle a journal",async t=>{
 for(const status of [307,429,502])await t.test("status "+status,()=>loopback([
  frame(status,committed,status===307?{location:"/not-an-api"}:{}),frame(200,committed)
 ],async(client,log)=>{
  await assert.rejects(client.apply(inspection,{key:"frame-check",retries:0}),(e:unknown)=>e instanceof WriteUnsettled&&e.key==="frame-check"&&(status===307||e.requestId===correlation));
  assert.deepEqual(client.pending(),["frame-check"]);assert.equal(log.length,1);
  assert.equal((await client.apply(inspection,{key:"frame-check",retries:0})).ok,true);
  assert.deepEqual(client.pending(),[]);assert.deepEqual(log,[{route:"/apply",body:{request:inspection,key:"frame-check"}},{route:"/apply",body:{request:inspection,key:"frame-check"}}]);
 }));
});

test("actual default retry budget and later recovery preserve exact implicit key and body",async()=>{
 await loopback([429,502,500,200].map(status=>frame(status,committed)),async(client,log)=>{
  let key="";
  await assert.rejects(client.apply(inspection),(e:unknown)=>{if(!(e instanceof WriteUnsettled))return false;key=e.key;return e.requestId===correlation});
  assert.ok(key);assert.deepEqual(client.pending(),[key]);
  assert.equal(log.length,3);assert.deepEqual(log,Array(3).fill({route:"/apply",body:{request:inspection,key}}));
  assert.equal((await client.apply(inspection,{retries:0})).ok,true);
  assert.deepEqual(client.pending(),[]);assert.deepEqual(log,Array(4).fill(log[0]));
 });
});
