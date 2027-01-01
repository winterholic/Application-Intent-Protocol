// CACHE-01/03: actual client-side read cache and related-projection dependency.
// Server sends no-store, not a server/distributed cache. Ordinary same-client
// mutation invalidates the nested Section result; no cross-client invalidation claim.
import assert from "node:assert/strict";
import {writeFileSync} from "node:fs";
import {join} from "node:path";
import {setTimeout as delay} from "node:timers/promises";
import {after,test} from "node:test";
import {pathToFileURL} from "node:url";
import {startFixture,cleanupTemp,root,run} from "../test-support/service-fixture.mjs";
const definition=`
actor Cataloguer
resource Cataloguer { fields { id: Id } }
resource Section {
  fields { id: Id; label: Text(1..60) }
  rows read when true
  transition rename { from true; allow actor != null; patch label }
  expose apply rename { target id; bulk maxRows 1 }
  expose read { select id,label; sort id; budget { rows 10; depth 1; deadline 2s; cost 100 } }
}
resource CatalogueEntry {
  fields { id: Id; title: Text(1..60); section: Section }
  rows read when true
  expose read {
    select id,title
    traverse section { select id,label }
    sort id
    budget { rows 10; depth 2; deadline 2s; cost 200 }
  }
}
`;
const seed=`
INSERT INTO \${S}.cataloguer(id) VALUES(1);
INSERT INTO \${S}.section(id,label) VALUES(1,'paper'),(2,'stone');
INSERT INTO \${S}.catalogue_entry(id,title,section_id) VALUES(1,'fold',1),(2,'print',1),(3,'tile',2);
`;
const query={read:"CatalogueEntry",select:["id","title",{section:{select:["id","label"]}}],sort:[{field:"id",dir:"asc"}]};
const reordered={sort:[{dir:"asc",field:"id"}],select:["id","title",{section:{select:["id","label"]}}],read:"CatalogueEntry"};
const sdk=process.env.AIP_INSTALLED_TS_SDK || join(root,"product/sdk/index.ts");
const pySdk=process.env.AIP_INSTALLED_PY_SDK || join(root,"product/python");
const {connect}=await import(pathToFileURL(sdk));
after(cleanupTemp);
for(const wire of ["decimal","safe"]) test("nested catalogue read cache dependency and TTL ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,sdkImport:sdk});
 try {
  const id=n=>wire==="safe"?n:String(n);
  const initial=[{id:id(1),title:"fold",section:{id:id(1),label:"paper"}},{id:id(2),title:"print",section:{id:id(1),label:"paper"}},{id:id(3),title:"tile",section:{id:id(2),label:"stone"}}];
  const final=[{...initial[0],section:{id:id(1),label:"printed paper"}},{...initial[1],section:{id:id(1),label:"printed paper"}},initial[2]];
  const db=()=>JSON.parse(f.sql("SELECT json_agg(json_build_array(e.id,e.title,s.id,s.label) ORDER BY e.id) FROM ${S}.catalogue_entry e JOIN ${S}.section s ON e.section_id=s.id"));
  const oracle=rows=>rows.map(r=>[Number(r.id),r.title,Number(r.section.id),r.section.label]);
  assert.equal(f.serviceFingerprint,f.fingerprint);
  const raw=await f.post("/read",{query});
  assert.equal(raw.body.ok,true,JSON.stringify(raw.body));
  assert.deepEqual(raw.body.rows,initial);
  const rawReordered=await f.post("/read",{query:reordered});
  assert.equal(rawReordered.body.ok,true,JSON.stringify(rawReordered.body));
  assert.deepEqual(rawReordered.body.rows,raw.body.rows);
  assert.deepEqual([...rawReordered.body.deps].sort(),[...raw.body.deps].sort());
  assert.deepEqual([...raw.body.deps].sort(),["CatalogueEntry","Section"]);
  assert.equal(typeof raw.body.maxAgeMs,"number");
  assert.ok(raw.body.maxAgeMs>0 && raw.body.maxAgeMs<=1000);
  assert.match(raw.headers.get("cache-control")??"",/\bprivate\b/u);
  assert.match(raw.headers.get("cache-control")??"",/\bno-store\b/u);
  assert.deepEqual(db(),oracle(initial));
  const {contract}=await import(join(f.dir,"binding.ts"));
  let calls=0;
  const counted=(url,options)=>{if(new URL(String(url)).pathname.endsWith("/read"))calls++;return fetch(url,options);};
  const ts=connect(f.base,f.tokens.user,contract,counted);
  const first=await ts.read(query);
  assert.equal(first.cached,false);assert.equal(first.stored,true);assert.deepEqual(first.rows,initial);assert.equal(calls,1);
  const hit=await ts.read(reordered);
  assert.equal(hit.cached,true);assert.deepEqual(hit.rows,initial);assert.equal(calls,1);
  const written=await ts.apply({apply:"Section.rename",target:{ids:[id(1)]},values:{label:"printed paper"}},{key:"catalogue-section-rename"});
  assert.equal(written.ok,true,JSON.stringify(written));assert.deepEqual(written.changed,[id(1)]);
  assert.ok(written.tags.includes("Section"));
  assert.deepEqual(db(),oracle(final));
  const changed=await ts.read(reordered);
  assert.equal(changed.cached,false);assert.deepEqual(changed.rows,final);assert.equal(calls,2);
  const hitAfter=await ts.read(query);
  assert.equal(hitAfter.cached,true);assert.deepEqual(hitAfter.rows,final);assert.equal(calls,2);
  const fresh=connect(f.base,f.tokens.user,contract);
  const latest=await fresh.read(query);
  assert.equal(latest.cached,false);assert.deepEqual(latest.rows,final);
  writeFileSync(join(f.dir,"read.py"),`
import json,sys
sys.path.insert(0,${JSON.stringify(pySdk)})
import aip_sdk
assert aip_sdk.__file__.startswith(${JSON.stringify(pySdk)})
from aip_sdk import Client
from binding import CONTRACT_FINGERPRINT, read_catalogue_entry
c=Client(${JSON.stringify(f.base)},${JSON.stringify(f.tokens.user)},contract_fingerprint=CONTRACT_FINGERPRINT)
query=${JSON.stringify(query)}
reordered=${JSON.stringify(reordered)}
print(json.dumps([read_catalogue_entry(c,query),read_catalogue_entry(c,reordered)]))
`);
  assert.deepEqual(JSON.parse(run("python3",[join(f.dir,"read.py")],{cwd:f.dir,env:{PYTHONDONTWRITEBYTECODE:"1"}})),[final,final]);
  const start=performance.now();
  await delay(1100);
  assert.ok(performance.now()-start>=1000);
  const expired=await ts.read(reordered);
  assert.equal(expired.cached,false);assert.deepEqual(expired.rows,final);assert.equal(calls,3);
  assert.deepEqual(db(),oracle(final));
  console.log(JSON.stringify({wire,fingerprint:f.fingerprint,deps:raw.body.deps,maxAgeMs:raw.body.maxAgeMs,cacheControl:raw.headers.get("cache-control"),writeTags:written.tags,actualReadCalls:calls,installedTS:process.env.AIP_INSTALLED_TS_SDK!==undefined,installedPython:process.env.AIP_INSTALLED_PY_SDK!==undefined,persisted:oracle(final)}));
 }finally{await f.stop();}
});
