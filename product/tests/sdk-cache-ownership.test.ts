import assert from "node:assert/strict";
import {test} from "node:test";
import {cpSync, existsSync, mkdtempSync, rmSync} from "node:fs";
import {tmpdir} from "node:os";
import {join} from "node:path";
import {fileURLToPath, pathToFileURL} from "node:url";
import {createCache} from "../sdk/engine/cache.ts";
import {freezeDataTree as freezeOwnedDataTree} from "../sdk/engine/owned-data.ts";
import {freezeDataTree as freezeViaTransport} from "../sdk/transport/json-validation.ts";
import {connect as connectRaw} from "../sdk/transport/transport.ts";
import {connect as connectTyped} from "../sdk/index.ts";
test("formal cache snapshots nested result trees and separates each caller",async()=>{
 const cache=createCache({now:()=>0});
 const source={record:{values:[{label:"first"}]}};
 const query={read:"Fixture",select:["record"]};
 let calls=0;
 const fetch=async()=>{calls++;return {rows:[source],deps:["Fixture"],maxAgeMs:1000};};
 const first=await cache.read(query,fetch);
 source.record.values[0].label="mutated";
 const second=await cache.read(query,fetch);
 assert.equal(calls,1);
 assert.deepEqual(first.rows,[{record:{values:[{label:"first"}]}}]);
 assert.deepEqual(second.rows,first.rows);
 assert.notEqual(first.rows,second.rows);
 assert.notEqual(first.rows[0],second.rows[0]);
 for(const result of [first,second]){
  const row=result.rows[0] as typeof source;
  assert.ok(Object.isFrozen(result.rows));
  assert.ok(Object.isFrozen(row.record));
  assert.ok(Object.isFrozen(row.record.values[0]));
 }
 cache.onWrite({status:"ok",changed:["Fixture"]});
 assert.deepEqual((await cache.read(query,fetch)).rows,[source]);
 assert.equal(calls,2);
});

test("equivalent JSON member order shares one cache identity, arrays and scalar types do not",async()=>{
 const cache=createCache({now:()=>0});let calls=0;
 const fetch=async()=>({rows:[{observation:++calls}],deps:["Entry"],maxAgeMs:1000});
 const a={read:"Entry",select:["id","value"],filter:[{field:"value",op:"eq",value:"same"}]};
 const b={filter:[{value:"same",op:"eq",field:"value"}],select:["id","value"],read:"Entry"};
 assert.equal((await cache.read(a,fetch)).cached,false);
 assert.equal((await cache.read(b,fetch)).cached,true);
 assert.equal(calls,1);
 assert.equal((await cache.read({...a,select:["value","id"]},fetch)).cached,false);
 assert.equal((await cache.read({...a,filter:[{field:"value",op:"eq",value:1}]},fetch)).cached,false);
 assert.equal((await cache.read({...a,filter:[{field:"value",op:"eq",value:"1"}]},fetch)).cached,false);
 assert.equal((await cache.read({...a,filter:[{field:"value",op:"eq",value:null}]},fetch)).cached,false);
 assert.equal((await cache.read({...a,filter:[{field:"value",op:"eq",value:false}]},fetch)).cached,false);
 assert.equal(calls,6);
 cache.onWrite({status:"ok",changed:["Entry"]});
 assert.equal((await cache.read(b,fetch)).cached,false);
 assert.equal((await cache.read(a,fetch)).cached,true);
 assert.equal(calls,7);
});
test("cache uses previous serialization for direct wrappers, omission and array nulls",async()=>{
 const cache=createCache({now:()=>0});let calls=0,serialized=0;
 const fetch=async()=>({rows:[{observation:++calls}],deps:["Entry"],maxAgeMs:1000});
 const original={toJSON(){serialized++;return {b:2,a:[undefined],omitted:undefined};}};
 assert.equal((await cache.read(original,fetch)).cached,false);
 assert.equal(serialized,1);
 assert.equal((await cache.read({a:[null],b:2},fetch)).cached,true);
 assert.equal((await cache.read({a:[],b:2},fetch)).cached,false);
 assert.equal((await cache.read({a:[null],b:2,omitted:null},fetch)).cached,false);
 assert.equal((await cache.read(undefined,fetch)).cached,false);
 assert.equal((await cache.read(()=>{},fetch)).cached,true);
 assert.equal(calls,4);
});
test("concurrent reordered keys share latest-observation fence and TTL",async()=>{
 let now=0;const cache=createCache({now:()=>now});let release!:()=>void;
 const held=new Promise<void>(resolve=>{release=resolve;});
 const a={read:"Entry",select:["id"],limit:1},b={limit:1,select:["id"],read:"Entry"};
 const stale=cache.read(a,async()=>{await held;return {rows:[{id:1,label:"old"}],deps:["Entry"],maxAgeMs:1000};});
 const fresh=await cache.read(b,async()=>({rows:[{id:1,label:"new"}],deps:["Entry"],maxAgeMs:100}));
 release();
 assert.deepEqual((await stale).rows,[{id:1,label:"old"}]);
 const hit=await cache.read(a,async()=>{throw Error("semantic cache hit should not refetch");});
 assert.equal(hit.cached,true);assert.deepEqual(hit.rows,fresh.rows);assert.notEqual(hit.rows,fresh.rows);
 now=100;
 const expired=await cache.read(a,async()=>({rows:[{id:2}],deps:["Entry"],maxAgeMs:100}));
 assert.equal(expired.cached,false);
 assert.deepEqual((await cache.read(b,async()=>{throw Error("expected same cache identity");})).rows,[{id:2}]);
});
test("installed-facing raw and typed reads share reordered objects but preserve wire and array order",async()=>{
 const fingerprint="a".repeat(64);
 for(const idWire of ["safe-number-v13","decimal-string-v13"] as const)for(const typed of [false,true]){
  const id=idWire==="safe-number-v13"?1:"1";
  const sent:unknown[]=[];
  const fixture:typeof fetch=async(url,init)=>{
   if(String(url).endsWith("/session"))return new Response(JSON.stringify({ok:true,principal:{actorId:"1"},remainingMs:60000}));
   const body=JSON.parse(String(init?.body));sent.push(body.query);
   return new Response(JSON.stringify({ok:true,contractFingerprint:fingerprint,rows:[{id,value:"same"}],deps:["Entry"],maxAgeMs:1000}));
  };
  const binding={fingerprint,idWire,readDescriptors:{Entry:{root:true,maxRows:10,fields:{id:{type:"Id",nullable:false},value:{type:"Text",nullable:false}},traverse:{}}},extensions:{},operations:{}} as any;
  const client=typed?connectTyped("https://fixture.example","token",binding,fixture):connectRaw("https://fixture.example","token",fixture,{contractFingerprint:fingerprint,idWire});
  const a={read:"Entry",select:["id","value"],sort:[{field:"id",dir:"asc"}]};
  const b={sort:[{dir:"asc",field:"id"}],select:["id","value"],read:"Entry"};
  const first=await client.read(a as never);const hit=await client.read(b as never);
  assert.equal(first.cached,false);assert.equal(hit.cached,true);
  assert.deepEqual(hit.rows,[{id,value:"same"}]);assert.notEqual(hit.rows,first.rows);
  const different={sort:[{dir:"asc",field:"id"}],select:["value","id"],read:"Entry"};
  assert.equal((await client.read(different as never)).cached,false);
  assert.equal(sent.length,2);
  // Canonical cache key does not rewrite the admitted HTTP request body.
  assert.equal(JSON.stringify(sent[0]),JSON.stringify(a));
  assert.equal(JSON.stringify(sent[1]),JSON.stringify(different));
 }
});
test("reordered keys do not bridge cache actor epochs or unknown mutation fences",async()=>{
 const cache=createCache({now:()=>0});
 const a={read:"Entry",select:["id"],limit:1},b={limit:1,select:["id"],read:"Entry"};
 cache.setActor("alpha");
 const fetch=(id:number)=>async()=>({rows:[{id}],deps:["Entry"],maxAgeMs:1000});
 assert.deepEqual((await cache.read(a,fetch(1))).rows,[{id:1}]);
 assert.equal((await cache.read(b,fetch(9))).cached,true);
 cache.setActor("beta");
 const beta=await cache.read(b,fetch(2));assert.equal(beta.cached,false);assert.deepEqual(beta.rows,[{id:2}]);
 cache.onWrite({status:"unknown"});
 assert.equal((await cache.read(a,fetch(3))).stored,false);
 assert.equal((await cache.read(b,fetch(4))).cached,false);
 cache.resolveUnknown();
 assert.deepEqual((await cache.read(a,fetch(5))).rows,[{id:5}]);
 assert.equal((await cache.read(b,fetch(9))).cached,true);
});
test("ordinary read protocol errors never populate another member ordering",async()=>{
 const fingerprint="a".repeat(64);let reads=0;
 const client=connectRaw("https://fixture.example","token",async url=>{
  if(String(url).endsWith("/session"))return new Response(JSON.stringify({ok:true,principal:{actorId:"1"},remainingMs:60000}));
  reads++;
  return new Response(JSON.stringify({ok:true,contractFingerprint:fingerprint,rows:reads===1?null:[{id:1}],deps:["Entry"],maxAgeMs:1000}),{headers:{"x-request-id":"fixture-cache-1"}});
 },{contractFingerprint:fingerprint});
 const a={read:"Entry",select:["id"],limit:1},b={limit:1,select:["id"],read:"Entry"};
 await assert.rejects(client.read(a),{code:"CLIENT.PROTOCOL_ERROR",requestId:"fixture-cache-1"});
 assert.equal((await client.read(b)).cached,false);
 assert.equal((await client.read(a)).cached,true);
 assert.equal(reads,2);
});


test("formal cache engine owns data snapshots without a transport implementation",async()=>{
 const root=mkdtempSync(join(tmpdir(),"aip-sdk-engine-only-"));
 try{
  cpSync(fileURLToPath(new URL("../sdk/engine/",import.meta.url)),join(root,"engine"),{recursive:true});
  assert.equal(existsSync(join(root,"transport")),false);
  const isolated=await import(pathToFileURL(join(root,"engine/cache.ts")).href) as typeof import("../sdk/engine/cache.ts");
  const cache=isolated.createCache({now:()=>0});
  const source={nested:{values:[{label:"before"}]}};
  const fetch=async()=>({rows:[source],deps:["Fixture"],maxAgeMs:1000});
  const query={read:"Fixture",select:["nested"]};
  const first=await cache.read(query,fetch);
  source.nested.values[0].label="after";
  const second=await cache.read(query,fetch);
  assert.deepEqual(first.rows,[{nested:{values:[{label:"before"}]}}]);
  assert.deepEqual(second.rows,first.rows);
  assert.notEqual(second.rows,first.rows);
  const row=second.rows[0] as typeof source;
  assert.ok(Object.isFrozen(row.nested.values[0]));
  assert.equal(existsSync(join(root,"transport")),false);
 }finally{rmSync(root,{recursive:true,force:true});}
});


test("shared data ownership retains the old transport function identity",()=>{
 assert.equal(freezeViaTransport,freezeOwnedDataTree);
 const nested=Object.freeze({items:[{label:"owned"}]});
 const bytes=new Uint8Array([1,2]);
 const tree={nested,bytes};
 assert.equal(freezeOwnedDataTree(tree),tree);
 assert.ok(Object.isFrozen(tree));
 assert.ok(Object.isFrozen(nested.items));
 assert.ok(Object.isFrozen(nested.items[0]));
 assert.equal(Object.isFrozen(bytes),false);
});
