import assert from "node:assert/strict";
import {test} from "node:test";
import {connect} from "../sdk/transport/transport.ts";
const fingerprint="a".repeat(64);
const frame=(event:string,data:unknown)=>"event: "+event+"\ndata: "+JSON.stringify(data)+"\n\n";
const done=frame("done",{ok:true,output:{tokens:1},chunks:1,contractFingerprint:fingerprint});
const good=frame("chunk",{seq:1,chunk:{text:"one"}});
const error={code:"CLIENT.PROTOCOL_ERROR"};
function stream(body:string){
  const client=connect("https://fixture.example",null,async url=>{
    if(String(url).endsWith("/session"))return new Response(JSON.stringify({ok:true,principal:{actorId:null},remainingMs:null}));
    return new Response(body,{headers:{"content-type":"text/event-stream","x-request-id":"fixture-stream-1"}});
  },{contractFingerprint:fingerprint});
  return client.streamOperation("chat",{prompt:"hi"},()=>{},()=>{},{maxChunks:3});
}
test("formal TS stream admits the canonical two-member chunk envelope",async()=>{
  const iterator=stream(good+done);
  assert.deepEqual(await iterator.next(),{done:false,value:{text:"one"}});
  assert.deepEqual(await iterator.next(),{done:true,value:{output:{tokens:1},chunks:1}});
});
test("formal TS stream rejects noncanonical chunk envelope before yielding",async()=>{
  for(const invalid of [
    {seq:1,chunk:{text:"one"},extra:true},
    {seq:1,other:{text:"one"}},
    {seq:1,chunk:["one"]},
    {seq:2,chunk:{text:"one"}},
    {seq:1,chunk:null}
  ]){
    const iterator=stream(frame("chunk",invalid)+done);
    await assert.rejects(iterator.next(),{...error,requestId:"fixture-stream-1"});
  }
});
test("invalid chunk after a valid one cannot produce a terminal result",async()=>{
  const iterator=stream(good+frame("chunk",{seq:2,chunk:{text:"two"},extra:true})+done);
  assert.equal((await iterator.next()).done,false);
  await assert.rejects(iterator.next(),error);
});
