import assert from "node:assert/strict";
import { test } from "node:test";
import { sessionInfo } from "../sdk/transport/session.ts";
import { createCache, ScopeChanged } from "../sdk/engine/cache.ts";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const corpus = [];
const add = (auth, actorId, remainingMs, accepted) => corpus.push({
  auth, reply:{ok:true,principal:{actorId},remainingMs}, accepted,
});
for (const actorId of ["0","1","-1","9223372036854775807","-9223372036854775808","00000000-0000-0000-0000-000000000001"]) add(true,actorId,1,true);
for (const actorId of ["01","-0","9223372036854775808","-9223372036854775809","1\n",1,null,"00000000-0000-0000-0000-00000000000A"]) add(true,actorId,1,false);
for (const remainingMs of [0,-1,1.25, true,null,"1",Number.MAX_SAFE_INTEGER+1]) add(true,"1",remainingMs,false);
add(true,"1",Number.MAX_SAFE_INTEGER,true);
add(false,null,null,true);
add(false,"1",null,false);
add(false,null,1,false);
for (const reply of [null,[],{}, {ok:false,principal:{actorId:"1"},remainingMs:1}, {ok:true,principal:[],remainingMs:1},{ok:true,principal:{actorId:null}},{ok:true,remainingMs:null}]) corpus.push({auth:false,reply,accepted:false});

test("session envelopes match in TypeScript and Python",()=>{
  const expected=corpus.map(item=>item.accepted);
  assert.deepEqual(corpus.map(item=>sessionInfo(item.reply,item.auth)!==undefined),expected);
  const python=spawnSync("python3",["-c",`
import json, sys
from aip_sdk import _session_info
items=json.load(sys.stdin)
print(json.dumps([_session_info(item["reply"],item["auth"]) is not None for item in items]))
`],{input:JSON.stringify(corpus),encoding:"utf8",env:{...process.env,PYTHONPATH:fileURLToPath(new URL("../python/",import.meta.url)),PYTHONDONTWRITEBYTECODE:"1"},timeout:10000});
  assert.equal(python.status,0,python.stderr);
  assert.deepEqual(JSON.parse(python.stdout),expected);
});

test("session deadline caps read storage and cache hits",async()=>{
  let now=10,calls=0;
  const cache=createCache({now:()=>now});
  const read=()=>cache.read({read:"Item"},async()=>({rows:[++calls],deps:[],maxAgeMs:1000}));
  cache.setDeadline(30);
  assert.equal((await read()).stored,true);
  now=29;
  assert.equal((await read()).cached,true);
  now=30;
  assert.equal((await read()).cached,false);
  assert.equal((await read()).stored,false);
  assert.equal(cache.size(),0);
  cache.setDeadline(60);
  assert.equal((await read()).stored,true);
  cache.setDeadline(0);
  assert.equal(cache.size(),0);
  assert.equal((await read()).stored,false);
});

test("an in-flight cache fill cannot outlive the observed session deadline",async()=>{
  let now=10,release;
  const cache=createCache({now:()=>now});
  cache.setDeadline(20);
  const gate=new Promise(resolve=>{release=resolve});
  const pending=cache.read("x",async()=>{await gate;return {rows:[1],deps:[],maxAgeMs:1000}});
  now=20;release();
  assert.equal((await pending).stored,false);
  assert.equal(cache.size(),0);
});

test("shortening session deadline invalidates existing entries; scope errors have typed code",async()=>{
  const cache=createCache({now:()=>10});
  cache.setActor("a");
  await cache.read("x",async()=>({rows:[1],deps:[],maxAgeMs:1000}));
  cache.setDeadline(20);
  assert.equal(cache.size(),0);
  assert.throws(()=>cache.setDeadline(NaN),RangeError);
  assert.equal(new ScopeChanged().code,"CLIENT.SCOPE_CHANGED");
});
