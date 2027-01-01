// Independent historical procedure-reference lifecycle. Explicit manual native
// entrypoint: no legacy gate or production behavior changed.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {createHash} from "node:crypto";
import {readFileSync} from "node:fs";
import {cleanupTemp,startFixture} from "../../test-support/service-fixture.mjs";
import {pythonRun,tsClient,sdkEntry} from "../final-support.mjs";

const definition=readFileSync(new URL("../fixtures/ordinary-procedure-revisions/app.aip",import.meta.url),"utf8");
const seed="INSERT INTO ${S}.inspection_clerk(id) VALUES(1); INSERT INTO ${S}.inspection_method(id,label) VALUES(1,'surface observation'),(2,'fiber observation');";
const infrastructure=schema=>"aip_infra_"+createHash("sha256").update(schema).digest("hex").slice(0,52);
after(cleanupTemp);

for(const wire of ["decimal","safe"])test("ordinary historical inspection revision references ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{clerk:1},sdkImport:sdkEntry});
 try{
  let client=await tsClient(f,"clerk");
  const id=n=>wire==="safe"?Number(n):String(n);
  const canonical=x=>{assert.equal(typeof x,wire==="safe"?"number":"string");return String(x);};
  const state=()=>JSON.parse(f.sql("SELECT json_build_object('revisions',(SELECT COALESCE(json_agg(json_build_array(id::text,method_id::text,revision,instructions) ORDER BY method_id,revision,id),'[]'::json) FROM ${S}.method_revision),'inspections',(SELECT COALESCE(json_agg(json_build_array(id::text,procedure_id::text,specimen,result) ORDER BY id),'[]'::json) FROM ${S}.specimen_inspection),'keys',(SELECT COALESCE(json_agg(key ORDER BY key),'[]'::json) FROM ${S}.aip_idem),'audits',(SELECT count(*) FROM "+infrastructure(f.schema)+".aip_audit))"));
  const revision=(method,n,instructions)=>({create:"MethodRevision",values:{method:id(method),revision:n,instructions}});
  const inspection=(procedure,specimen,result)=>({create:"SpecimenInspection",values:{procedure,specimen,result}});
  const annotate=(target,result)=>({apply:"SpecimenInspection.annotate",target:{ids:[target]},values:{result}});
  const batch=(operations,key)=>client.bundle({atomic:operations},{key});
  const create=async(op,key)=>{const r=await batch([op],key);assert.equal(r.ok,true,JSON.stringify(r));assert.equal(r.created.length,1);canonical(r.created[0].id);return r.created[0].id;};
  const failed=async(p,before,code)=>{const r=await p;assert.equal(r.ok,false,JSON.stringify(r));assert.equal(r.code,code,JSON.stringify(r));assert.deepEqual(state(),before);};
  const evidence=()=>JSON.parse(f.sql("SELECT COALESCE(json_agg(json_build_array(i.id::text,i.specimen,i.result,r.id::text,r.revision,r.instructions) ORDER BY i.id),'[]'::json) FROM ${S}.specimen_inspection i JOIN ${S}.method_revision r ON r.id=i.procedure_id"));
  const readQuery={read:"SpecimenInspection",select:["id","specimen","result",{procedure:{select:["id","revision","instructions"]}}],sort:[{field:"id",dir:"asc"}],limit:10};
  const readRows=async()=>{const rows=(await client.read(readQuery)).rows;return rows.map(x=>[canonical(x.id),x.specimen,x.result,canonical(x.procedure.id),x.procedure.revision,x.procedure.instructions]);};
  const readPython=()=>pythonRun(f,`
rows=binding.read_specimen_inspection(client,json.loads(os.environ["QUERY"]))
kind=int if binding.ID_WIRE=="safe-number-v13" else str
for row in rows:
 assert type(row["id"]) is kind and type(row["procedure"]["id"]) is kind
print(json.dumps([[str(row["id"]),row["specimen"],row["result"],str(row["procedure"]["id"]),row["procedure"]["revision"],row["procedure"]["instructions"]] for row in rows]))
`,{token:"clerk",env:{QUERY:JSON.stringify(readQuery)}});
  assert.deepEqual(state(),{revisions:[],inspections:[],keys:[],audits:0});
  assert.equal(f.sql("SELECT count(*) FROM pg_constraint WHERE conrelid='${S}.specimen_inspection'::regclass AND confrelid='${S}.method_revision'::regclass AND contype='f' AND convalidated AND conkey=ARRAY[(SELECT attnum FROM pg_attribute WHERE attrelid='${S}.specimen_inspection'::regclass AND attname='procedure_id')] AND confkey=ARRAY[(SELECT attnum FROM pg_attribute WHERE attrelid='${S}.method_revision'::regclass AND attname='id')]"),"1");
  assert.equal(f.sql("SELECT count(*) FROM pg_index i WHERE i.indrelid='${S}.method_revision'::regclass AND i.indisunique AND NOT i.indisprimary AND (SELECT array_agg(a.attname::text ORDER BY k.n) FROM unnest(i.indkey::smallint[]) WITH ORDINALITY k(attnum,n) JOIN pg_attribute a ON a.attrelid=i.indrelid AND a.attnum=k.attnum)=ARRAY['method_id','revision']"),"1");

  // Independently seeded methods use a local unique revision-number namespace.
  // The first inspection explicitly captures the earlier revision's identity.
  const v1=await create(revision(1,1,"observe dry surface"),"method-one");
  const firstValues=inspection(v1,"specimen-A","dry surface clear").values;
  const first=pythonRun(f,`
values=json.loads(os.environ["VALUES"])
r=binding.create_specimen_inspection(client,values,key="inspection-first")
assert r["ok"] and len(r["created"])==1
print(json.dumps({"id":r["created"][0]["id"]}))
`,{token:"clerk",env:{VALUES:JSON.stringify(firstValues)}}).id;
  canonical(first);
  const beforePublish=[[String(first),"specimen-A","dry surface clear",String(v1),1,"observe dry surface"]];
  assert.deepEqual(evidence(),beforePublish);assert.deepEqual(await readRows(),beforePublish);assert.deepEqual(readPython(),beforePublish);

  // Publication creates a fresh row, not an overwrite. Same ordinal in an
  // independent method must be valid; a duplicate within one method must fail.
  const v2=await create(revision(1,2,"observe wet surface"),"method-two");
  const other=await create(revision(2,1,"count fiber strands"),"other-method");
  const second=await create(inspection(v2,"specimen-B","wet surface clear"),"inspection-second");
  assert.equal(new Set([v1,v2,other].map(String)).size,3);
  const published=state();
  assert.deepEqual(published.revisions,[[String(v1),"1",1,"observe dry surface"],[String(v2),"1",2,"observe wet surface"],[String(other),"2",1,"count fiber strands"]]);
  assert.deepEqual(published.inspections,[[String(first),String(v1),"specimen-A","dry surface clear"],[String(second),String(v2),"specimen-B","wet surface clear"]]);
  assert.deepEqual(published.keys,["inspection-first","inspection-second","method-one","method-two","other-method"]);assert.equal(published.audits,5);
  const afterPublication=[...beforePublish,[String(second),"specimen-B","wet surface clear",String(v2),2,"observe wet surface"]];
  assert.deepEqual(evidence(),afterPublication);assert.deepEqual(await readRows(),afterPublication);assert.deepEqual(readPython(),afterPublication);

  // Same-method duplicate and a late invalid publication both leave physical
  // state and receipts unchanged. Reuse the rejected key with a corrected
  // revision once absence of its receipt has been verified.
  await failed(batch([revision(1,2,"duplicate")],"duplicate-version"),published,"WIRE.ALREADY_EXISTS");
  await failed(batch([annotate(first,"must roll back"),revision(1,2,"invalid duplicate")],"amend-and-publish"),published,"WIRE.ALREADY_EXISTS");
  assert.equal(f.sql("SELECT count(*) FROM ${S}.aip_idem WHERE key IN ('duplicate-version','amend-and-publish')"),"0");
  const corrected=[annotate(first,"dry surface confirmed"),revision(1,3,"observe oblique light")];
  const settled=await batch(corrected,"amend-and-publish");
  assert.equal(settled.ok,true,JSON.stringify(settled));assert.deepEqual(settled.applied.map(x=>x.changed),[[first]]);
  assert.equal(settled.created.length,1);const v3=settled.created[0].id;canonical(v3);assert.ok(![v1,v2,other].map(String).includes(String(v3)));
  const final=state();
  assert.deepEqual(final.revisions,[...published.revisions.slice(0,2),[String(v3),"1",3,"observe oblique light"],published.revisions[2]]);
  assert.deepEqual(final.inspections,[[String(first),String(v1),"specimen-A","dry surface confirmed"],published.inspections[1]]);
  assert.deepEqual(final.keys,[...published.keys,"amend-and-publish"].sort());assert.equal(final.audits,7);
  const expected=[[String(first),"specimen-A","dry surface confirmed",String(v1),1,"observe dry surface"],afterPublication[1]];
  assert.deepEqual(evidence(),expected);assert.deepEqual(await readRows(),expected);assert.deepEqual(readPython(),expected);

  // Real restart, both durable receipts, current nested projection from
  // historical FK, and no replay of an obsolete specimen value.
  await f.restart();
  client=await tsClient(f,"clerk");
  const again=await batch(corrected,"amend-and-publish");
  assert.equal(again.ok,true);assert.equal(again.replayed,true);assert.deepEqual(again.applied,settled.applied);assert.deepEqual(again.created,settled.created);
  const py=pythonRun(f,`
values=json.loads(os.environ["VALUES"])
r=binding.create_specimen_inspection(client,values,key="inspection-first")
assert r["ok"] and r["replayed"] and len(r["created"])==1
kind=int if binding.ID_WIRE=="safe-number-v13" else str
assert type(r["created"][0]["id"]) is kind
rows=binding.read_specimen_inspection(client,json.loads(os.environ["QUERY"]))
for row in rows:
 assert type(row["id"]) is kind and type(row["procedure"]["id"]) is kind
print(json.dumps({"id":str(r["created"][0]["id"]),"rows":[[str(row["id"]),row["specimen"],row["result"],str(row["procedure"]["id"]),row["procedure"]["revision"],row["procedure"]["instructions"]] for row in rows]}))
`,{token:"clerk",env:{VALUES:JSON.stringify(firstValues),QUERY:JSON.stringify(readQuery)}});
  assert.deepEqual(py,{id:String(first),rows:expected});assert.deepEqual(await readRows(),expected);assert.deepEqual(evidence(),expected);assert.deepEqual(state(),final);
  console.log(JSON.stringify({wire,beforePublish,afterPublication,final,historical:expected,replay:true}));
 }finally{await f.stop();}
});
