import assert from "node:assert/strict";
import {test} from "node:test";
import {connect} from "../sdk/transport/transport.ts";
import {connectTypedExtensions} from "../sdk/transport/typed.ts";
import {readSse} from "../sdk/transport/infrastructure.ts";
import type {OperationBinding} from "../sdk/engine/generic.ts";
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

const encode = (value: string) => new TextEncoder().encode(value);
function heldDisposal(bytes: Uint8Array, media = "text/event-stream") {
  let rejectCleanup!: (error: unknown) => void;
  const cleanup = new Promise<void>((_, reject) => { rejectCleanup = reject; });
  // Rejection happens only after SDK requested cancellation. Own the fixture's
  // unused promise on a baseline failure where that cancellation never ran.
  cleanup.catch(() => {});
  let cancellations = 0;
  const body = new ReadableStream<Uint8Array>({
    start(controller) { controller.enqueue(bytes); },
    cancel() { cancellations++; return cleanup; },
  });
  return {
    response: new Response(body, { headers: { "content-type": media, "x-request-id": "fixture-stream-1" } }),
    body,
    count: () => cancellations,
    release: () => rejectCleanup(new Error("synthetic late cancellation failure")),
  };
}
async function promptly<T>(pending: Promise<T>): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([pending, new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(new Error("stream completion waited for underlying cleanup")), 500);
    })]);
  } finally {
    clearTimeout(timer);
  }
}
const session = () => new Response(JSON.stringify({ok:true,principal:{actorId:"1"},remainingMs:60000}));
function lowLevel(response: Response, action: "operation" | "query") {
  let requests = 0;
  const client = connect("https://fixture.example", "token", async url => {
    if(String(url).endsWith("/session")) return session();
    requests++;
    return response;
  }, {contractFingerprint:fingerprint, validateRead:()=>{}});
  return { iterator: action==="operation" ? client.streamOperation("chat",{prompt:"hi"},()=>{},()=>{},{maxChunks:3})
    : client.subscribeRead({read:"Order",select:["id"]}), count:()=>requests };
}
const snapshot = "id: " + "b".repeat(64) + '\ndata: {"type":"snapshot","rows":[{"id":1}]}\n\n';
test("SSE parser returns and classifies malformed UTF-8 before deferred cleanup settles", async () => {
  for(const bytes of [encode(frame("message",{label:"one"})),new Uint8Array([0xff])]){
    const held=heldDisposal(bytes);
    const parser=readSse(held.response);
    try {
      if(bytes[0]===0xff) await promptly(assert.rejects(parser.next(),{...error,requestId:"fixture-stream-1"}));
      else {
        assert.equal((await parser.next()).value?.data,JSON.stringify({label:"one"}));
        assert.equal((await promptly(parser.return())).done,true);
      }
      assert.equal(held.count(),1);
      assert.equal(held.body.locked,false);
    } finally {held.release();}
    // A late cancellation rejection is observed by the SDK.
    await new Promise(resolve=>setImmediate(resolve));
  }
});
test("invalid media and pre-aborted parser dispose unused bodies without awaiting cleanup",async()=>{
  for(const abort of [false,true]){
    const held=heldDisposal(encode(""),abort?"text/event-stream":"text/plain");
    const controller=new AbortController();
    const reason=new DOMException("caller stopped","AbortError");
    if(abort)controller.abort(reason);
    try{
      const pending=readSse(held.response,controller.signal).next();
      await promptly(assert.rejects(pending,abort?reason:{...error,requestId:"fixture-stream-1"}));
      assert.equal(held.count(),1);
      assert.equal(held.body.locked,false);
    }finally{held.release();}
    await new Promise(resolve=>setImmediate(resolve));
  }
});
test("low-level operation and query return, malformed frame and media refuse promptly",async()=>{
  for(const action of ["operation","query"] as const)for(const mode of ["return","malformed","media"] as const){
    const bytes=mode==="malformed"?encode(action==="operation"?frame("chunk",{seq:2,chunk:{text:"one"}}):frame("message",{type:"changed",rows:[]})):encode(action==="operation"?good:snapshot);
    const held=heldDisposal(bytes,mode==="media"?"text/plain":"text/event-stream");
    const client=lowLevel(held.response,action);
    try{
      if(mode==="return"){
        assert.equal((await client.iterator.next()).done,false);
        assert.equal((await promptly(client.iterator.return(undefined as never))).done,true);
      }else await promptly(assert.rejects(client.iterator.next(),{...error,requestId:"fixture-stream-1"}));
      assert.equal(client.count(),1);
      assert.equal(held.count(),1);
      assert.equal(held.body.locked,false);
    }finally{held.release();}
    await new Promise(resolve=>setImmediate(resolve));
  }
});
type Ops={chat:{input:{prompt:string};chunk:{text:string};output:{tokens:number}}};
test("typed operation error and early abort settle result independently of cleanup on both wires",async()=>{
  for(const idWire of ["safe-number-v13","decimal-string-v13"] as const)for(const abort of [false,true]){
    const binding:OperationBinding<{}, {}, {}, {}, Ops>={
      fingerprint,idWire,readDescriptors:{},extensions:{},
      operations:{chat:{input:{prompt:{type:"Text",nullable:false}},chunk:{text:{type:"Text",nullable:false}},
        output:{tokens:{type:"Int",nullable:false}},lifetime:"stream",effect:"none",deadlineMs:30000,maxChunks:3,maxBytes:1000,
        dependencies:{worker:[],authorization:["database","principal","deployment"]}}},
    };
    const held=heldDisposal(encode(abort?good:frame("chunk",{seq:1,chunk:{text:3}})));
    let requests=0;
    const client=connectTypedExtensions("https://fixture.example","token",binding,async url=>{
      if(String(url).endsWith("/session"))return session();
      requests++;return held.response;
    });
    const stream=client.stream("chat",{prompt:"hi"});
    const iterator=stream[Symbol.asyncIterator]();
    try{
      if(abort){
        assert.deepEqual(await iterator.next(),{done:false,value:{text:"one"}});
        const pending=iterator.next();
        stream.cancel();
        await promptly(assert.rejects(pending,{name:"AbortError"}));
        await promptly(assert.rejects(stream.result,{name:"AbortError"}));
      }else{
        await promptly(assert.rejects(iterator.next(),{...error,requestId:"fixture-stream-1"}));
        await promptly(assert.rejects(stream.result,{...error,requestId:"fixture-stream-1"}));
      }
      assert.equal(requests,1);assert.equal(held.count(),1);assert.equal(held.body.locked,false);
    }finally{held.release();}
    await new Promise(resolve=>setImmediate(resolve));
  }
});
