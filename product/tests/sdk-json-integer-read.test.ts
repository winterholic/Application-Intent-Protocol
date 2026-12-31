import assert from "node:assert/strict";
import {test} from "node:test";
import {connect, type TypedReadOptions} from "../sdk/index.ts";
const fingerprint = "a".repeat(64);
const binding = { fingerprint,idWire:"safe-number-v13",readDescriptors:{
  Entry:{root:true,maxRows:10,fields:{id:{type:"Id",nullable:false},payload:{type:"Json",nullable:true},quantity:{type:"Int",nullable:false}},traverse:{child:{target:"Detail",select:["data"]}},traverseMany:{children:{target:"Detail",select:["data"],maxLimit:2}}},
  Detail:{root:false,maxRows:0,fields:{data:{type:"Json",nullable:true}},traverse:{}}
}} as any;
const select=["id","payload","quantity",{child:{select:["data"]}},{children:{select:["data"]}}];
const query={read:"Entry",select} as any;
const safe={id:1,payload:{max:9007199254740991,min:-9007199254740991,asText:"9007199254740993",fraction:0.1,none:null},quantity:2147483647,child:null,children:[{data:null}]};
const error={code:"CLIENT.PROTOCOL_ERROR"};
function queued(rows: unknown[], options?:TypedReadOptions) {
  let calls=0;
  const client=connect("https://api.example.test",null,binding,async url=>{
    const reply=String(url).endsWith("/session")?{ok:true,principal:{actorId:null},remainingMs:null}:{ok:true,contractFingerprint:fingerprint,rows:[rows[calls++]],deps:["Entry"],maxAgeMs:60000};
    return new Response(JSON.stringify(reply));
  },options);
  return {client,calls:()=>calls};
}
test("strict declared JSON integer check rejects before cache, retry succeeds; other scalar unchanged",async()=>{
  const strict:TypedReadOptions={rejectUnsafeJsonIntegers:true};
  const q=queued([{...safe,payload:{nested:[{big:9007199254740992}]}},safe],strict);
  await assert.rejects(q.client.read(query),error);
  assert.equal(q.client.cache.size(),0);
  assert.deepEqual((await q.client.read(query)).rows,[safe]);
  assert.equal((await q.client.read(query)).cached,true);
  assert.equal(q.calls(),2);
});
test("selected to-one / to-many JSON nested unsafe integers fail, default and explicit false remain unchanged",async()=>{
  const bads=[{...safe,payload:9007199254740992},{...safe,child:{data:{v:-9007199254740992}}},{...safe,children:[{data:[0,{v:9007199254740992}]}]}];
  for(const bad of bads){
    await assert.rejects(queued([bad],{rejectUnsafeJsonIntegers:true}).client.read(query),error);
    for(const opts of [undefined,{rejectUnsafeJsonIntegers:false}])
      assert.deepEqual((await queued([bad],opts).client.read(query)).rows,[bad]);
  }
});
test("option captured per client, no rejection of safe fractional parse and ordinary non-JSON projection",async()=>{
  const opts={rejectUnsafeJsonIntegers:true};
  const bad={...safe,payload:[9007199254740992]};
  const q=queued([bad],opts); opts.rejectUnsafeJsonIntegers=false;
  await assert.rejects(q.client.read(query),error);
  const narrow=queued([{id:1,quantity:2147483647}],{rejectUnsafeJsonIntegers:true});
  assert.deepEqual((await narrow.client.read({read:"Entry",select:["id","quantity"]} as any)).rows,[{id:1,quantity:2147483647}]);
});
test("strict selected JSON guard before each read subscription yield",async()=>{
  const body='id: '+'b'.repeat(64)+'\ndata: '+JSON.stringify({type:"snapshot",rows:[safe]})+'\n\n'+'id: '+'c'.repeat(64)+'\ndata: '+JSON.stringify({type:"changed",rows:[{...safe,payload:[9007199254740992]}]})+'\n\n';
  const client=connect("https://api.example.test",null,binding,async url=>String(url).endsWith("/session")?new Response(JSON.stringify({ok:true,principal:{actorId:null},remainingMs:null})):new Response(body,{headers:{"content-type":"text/event-stream"}}),{rejectUnsafeJsonIntegers:true});
  const sub=client.subscribeRead(query);
  assert.deepEqual((await sub.next()).value?.rows,[safe]);
  await assert.rejects(sub.next(),error);
});
