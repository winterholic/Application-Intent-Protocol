// Actual policy-only dependency conservation. Existing neutral exhibit
// definition is unchanged; parent fields are *not* selected in the child read.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {readFileSync} from "node:fs";
import {join} from "node:path";
import {pathToFileURL} from "node:url";
import {cleanupTemp,startFixture} from "../test-support/service-fixture.mjs";
import {sdkEntry} from "./final-support.mjs";
import {createCache} from "../sdk/engine/cache.ts";
const definition=readFileSync(new URL("./fixtures/ordinary-restoration-exhibits/app.aip",import.meta.url),"utf8");
const seed=[
 "INSERT INTO ${S}.keeper(id,supervisor) VALUES(1,false),(2,false)",
 "INSERT INTO ${S}.exhibit(id,owner_id,title,published,screened,retired) VALUES(9,1,'Conservation notes',false,false,false)",
 "INSERT INTO ${S}.conservation_note(id,exhibit_id,writer_id,summary,released,revision) VALUES(51,9,1,'Restored binding',true,0)"
].join(";")+";";
const query={read:"ConservationNote",select:["id","summary"],sort:[{field:"id",dir:"asc"}]};
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary policy-only relation dependency invalidates the same client cache "+wire,{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{owner:1,visitor:2},sdkImport:sdkEntry});
 try{
  const id=n=>wire==="safe"?n:String(n),expected=[{id:id(51),summary:"Restored binding"}];
  const before=(await f.post("/read",{query},{token:"owner"})).body;
  assert.equal(before.ok,true,JSON.stringify(before));assert.deepEqual(before.rows,expected);
  assert.ok(before.deps.includes("Exhibit"),"unselected parent policy dependency");assert.ok(before.deps.includes("ConservationNote"));
  assert.ok(typeof before.maxAgeMs==="number"&&before.maxAgeMs>0);
  const hidden=(await f.post("/read",{query},{token:"visitor"})).body;
  assert.equal(hidden.ok,true);assert.deepEqual(hidden.rows,[]);
  const {connect}=await import(pathToFileURL(sdkEntry).href);
  const {contract}=await import(pathToFileURL(join(f.dir,"binding.ts")).href);
  let reads=0;
  const counted=(url,options)=>{if(new URL(String(url)).pathname==="/read")reads++;return fetch(url,options)};
  const owner=connect(f.base,f.tokens.owner,contract,counted);
  const first=await owner.read(query);assert.equal(first.stored,true);assert.deepEqual(first.rows,expected);
  assert.equal((await owner.read(query)).cached,true);assert.equal(reads,1);
  // A separate low-level cache isolates native dependency/tag invalidation
  // from the high-level write's conservative unknown-outcome fence.
  const dependencyCache=createCache({now:()=>0});
  let dependencyReads=0;
  const readDependency=()=>dependencyCache.read(query,async()=>{
   dependencyReads++;
   const result=(await f.post("/read",{query},{token:"owner"})).body;
   assert.equal(result.ok,true,JSON.stringify(result));
   assert.deepEqual(result.rows,expected);
   assert.deepEqual(result.deps,before.deps);
   assert.ok(typeof result.maxAgeMs==="number"&&result.maxAgeMs>0);
   return result;
  });
  assert.equal((await readDependency()).stored,true);
  assert.equal((await readDependency()).cached,true);assert.equal(dependencyReads,1);
  assert.equal(dependencyCache.size(),1);
  const notesBefore=f.sql("SELECT jsonb_agg(to_jsonb(n) ORDER BY id)::text FROM ${S}.conservation_note n");
  assert.equal(owner.cache.size(),1);
  const write=await owner.apply({apply:"Exhibit.display",target:{ids:[id(9)]}},{key:"policy-only-publish"});
  assert.equal(write.ok,true,JSON.stringify(write));assert.ok(write.tags.includes("Exhibit"));
  assert.ok(!write.tags.includes("ConservationNote"),"no child row was written");
  assert.equal(owner.cache.size(),0,"same-client write fence clears resident cache");
  assert.equal(dependencyCache.size(),1,"actual native dependency entry remains until write tags are applied");
  dependencyCache.onWrite({status:"ok",changed:write.tags});
  assert.equal(dependencyCache.size(),0,"actual parent tags invalidate unselected policy dependency");
  const dependencyRefresh=await readDependency();
  assert.equal(dependencyRefresh.cached,false);assert.equal(dependencyRefresh.stored,true);
  assert.deepEqual(dependencyRefresh.rows,expected);assert.equal(dependencyReads,2);
  assert.equal((await readDependency()).cached,true);assert.equal(dependencyReads,2);
  const refreshed=await owner.read(query);assert.equal(refreshed.cached,false);assert.deepEqual(refreshed.rows,expected);assert.equal(reads,2);
  assert.equal((await owner.read(query)).cached,true);assert.equal(reads,2);
  const newlyVisible=(await f.post("/read",{query},{token:"visitor"})).body;
  assert.equal(newlyVisible.ok,true);assert.deepEqual(newlyVisible.rows,expected);
  assert.equal(f.sql("SELECT published FROM ${S}.exhibit WHERE id=9"),"t");
  assert.equal(f.sql("SELECT jsonb_agg(to_jsonb(n) ORDER BY id)::text FROM ${S}.conservation_note n"),notesBefore);
  console.log(JSON.stringify({wire,dependency:before.deps,tags:write.tags,ownerReads:reads,dependencyReads,visitorVisibilityChanged:true,scope:"same-client write fence plus separate native dependency/tag cache"}));
 }finally{await f.stop()}
});
