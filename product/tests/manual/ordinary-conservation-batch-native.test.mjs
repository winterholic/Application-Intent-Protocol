// Independently specified conservation workbench batches. Manual native test;
// no user authority boundary or existing historical gate is modified.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {createHash} from "node:crypto";
import {readFileSync} from "node:fs";
import {cleanupTemp,startFixture} from "../../test-support/service-fixture.mjs";
import {pythonRun,tsClient,sdkEntry} from "../final-support.mjs";

const definition=readFileSync(new URL("../fixtures/ordinary-conservation-batch/app.aip",import.meta.url),"utf8");
const seed="INSERT INTO ${S}.conservation_clerk(id) VALUES(1); INSERT INTO ${S}.conservation_bench(id,label) VALUES(1,'paper bench'),(2,'glass bench'); "+
 "INSERT INTO ${S}.conservation_piece(id,bench_id,label,documented) VALUES(1,1,'folio',false),(2,1,'print',false),(3,1,'sketch',false),(4,1,'map',false),(5,1,'ledger',true),(6,2,'vial',false),(7,2,'bead',false);";
const infrastructure=schema=>"aip_infra_"+createHash("sha256").update(schema).digest("hex").slice(0,52);
after(cleanupTemp);

for(const wire of ["decimal","safe"])test("ordinary scope-coherent exact conservation target batches ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{clerk:1},sdkImport:sdkEntry});
 try{
  let client=await tsClient(f,"clerk");
  const id=n=>wire==="safe"?Number(n):String(n);
  const canonical=x=>{assert.equal(typeof x,wire==="safe"?"number":"string");return String(x);};
  const op=(ids)=>({apply:"ConservationPiece.document",target:{ids:ids.map(id)}});
  const relabel=(target,label)=>({apply:"ConservationPiece.relabel",target:{ids:[id(target)]},values:{label}});
  const state=()=>JSON.parse(f.sql("SELECT json_build_object('rows',(SELECT json_agg(json_build_array(id::text,bench_id::text,label,documented) ORDER BY id) FROM ${S}.conservation_piece),'keys',(SELECT COALESCE(json_agg(key ORDER BY key),'[]'::json) FROM ${S}.aip_idem),'audits',(SELECT count(*) FROM "+infrastructure(f.schema)+".aip_audit))"));
  const readQuery={read:"ConservationPiece",select:["id","bench","label","documented"],sort:[{field:"id",dir:"asc"}],limit:12};
  const verifyReads=async(expected)=>{
   const rows=(await client.read(readQuery)).rows;
   assert.deepEqual(rows.map(x=>[canonical(x.id),canonical(x.bench),x.label,x.documented]),expected);
   const py=pythonRun(f,`
rows=binding.read_conservation_piece(client,json.loads(os.environ["QUERY"]))
kind=int if binding.ID_WIRE=="safe-number-v13" else str
for row in rows:
 assert type(row["id"]) is kind and type(row["bench"]) is kind
print(json.dumps([[str(row["id"]),str(row["bench"]),row["label"],row["documented"]] for row in rows]))
`,{token:"clerk",env:{QUERY:JSON.stringify(readQuery)}});
   assert.deepEqual(py,expected);
  };
  const refuse=async(p,before,code)=>{
   const r=await p;assert.equal(r.ok,false,JSON.stringify(r));assert.equal(r.code,code,JSON.stringify(r));assert.deepEqual(state(),before);
  };
  const raw=(request,key)=>f.post("/apply",{request,key},{token:"clerk"}).then(x=>x.body);
  const original=[["1","1","folio",false],["2","1","print",false],["3","1","sketch",false],["4","1","map",false],["5","1","ledger",true],["6","2","vial",false],["7","2","bead",false]];
  const initial=state();assert.deepEqual(initial,{rows:original,keys:[],audits:0});
  await verifyReads(original);

  // All rows are ordinary visible test-owned data; the only cross-bench rule
  // is the explicitly declared sameScope. No auth/hidden-row inference tested.
  // Raw wire negative controls avoid SDK-local short circuit obscuring the
  // actual server decision. Every failed key remains uncommitted.
  await refuse(raw(op([]),"empty"),initial,"WIRE.BAD_REQUEST");
  await refuse(raw(op([1,1]),"duplicate"),initial,"WIRE.DUPLICATE_TARGET");
  await refuse(raw(op([1,2,3,4]),"over-cap"),initial,"WIRE.BULK_LIMIT");
  await refuse(raw(op([1,99]),"absent"),initial,"WIRE.MISSING_TARGET");
  await refuse(raw(op([1,6]),"mixed-benches"),initial,"WIRE.NOT_SAME_SCOPE");
  await refuse(raw(op([1,5]),"mixed-states"),initial,"WIRE.INVALID_STATE");
  assert.equal(f.sql("SELECT count(*) FROM ${S}.aip_idem"),"0");

  // Deliberately reverse target input ordering. Server returns the exact
  // canonical changed set, no other eligible same-bench rows are implicitly
  // selected, and the independent bench is unaffected.
  const first=await client.apply(op([3,1]),{key:"folio-sketch"});
  assert.equal(first.ok,true,JSON.stringify(first));assert.deepEqual(first.changed,[id(1),id(3)]);assert.deepEqual(first.unchanged,[]);
  const afterFirst=state();
  const expectedFirst=original.map(x=>["1","3"].includes(x[0])?[...x.slice(0,3),true]:x);
  assert.deepEqual(afterFirst,{rows:expectedFirst,keys:["folio-sketch"],audits:2});
  await verifyReads(expectedFirst);

  // Late mixed-scope operation in an actual atomic bundle rolls back a
  // preceding valid relabel. Retry the same previously uncommitted key with
  // an exact eligible scope; both intended target rows then document.
  const prefix=relabel(2,"print checked");
  await refuse(client.bundle({atomic:[prefix,op([2,6])]},{key:"amend-document"}),afterFirst,"WIRE.NOT_SAME_SCOPE");
  assert.equal(f.sql("SELECT count(*) FROM ${S}.aip_idem WHERE key='amend-document'"),"0");
  const corrected=[prefix,op([4,2])];
  const bundle=await client.bundle({atomic:corrected},{key:"amend-document"});
  assert.equal(bundle.ok,true,JSON.stringify(bundle));assert.deepEqual(bundle.applied.map(x=>x.changed),[[id(2)],[id(2),id(4)]]);assert.ok(bundle.applied.every(x=>Array.isArray(x.unchanged)&&x.unchanged.length===0));
  const afterBundle=state();
  const expectedBundle=expectedFirst.map(x=>x[0]==="2"?["2","1","print checked",true]:x[0]==="4"?[...x.slice(0,3),true]:x);
  assert.deepEqual(afterBundle,{rows:expectedBundle,keys:["amend-document","folio-sketch"],audits:5});
  await verifyReads(expectedBundle);

  // The exact previously rejected cross-bench key remains reusable with a
  // corrected independently scoped request. Generated Python drives this
  // second batch and validates both changed and unchanged sets.
  const second=pythonRun(f,`
kind=int if binding.ID_WIRE=="safe-number-v13" else str
r=binding.apply_conservation_piece_document(client,{"ids":[kind(7),kind(6)]},key="mixed-benches")
assert r["ok"] and r["changed"]==[kind(6),kind(7)] and r["unchanged"]==[]
print(json.dumps({"changed":r["changed"]}))
`,{token:"clerk"});
  assert.deepEqual(second,{changed:[id(6),id(7)]});
  const final=state();
  const expectedFinal=expectedBundle.map(x=>["6","7"].includes(x[0])?[...x.slice(0,3),true]:x);
  assert.deepEqual(final,{rows:expectedFinal,keys:["amend-document","folio-sketch","mixed-benches"],audits:7});
  // A different SDK process wrote this batch. Observe committed SQL through
  // a new TS client rather than assume cross-client cache invalidation.
  client=await tsClient(f,"clerk");
  await verifyReads(expectedFinal);

  // Fresh real service process: historical TS and Python requests replay
  // successful receipts rather than re-evaluate now-ineligible documented rows.
  await f.restart();client=await tsClient(f,"clerk");
  const again=await client.apply(op([3,1]),{key:"folio-sketch"});
  assert.equal(again.ok,true);assert.equal(again.replayed,true);assert.deepEqual(again.changed,first.changed);
  const replay=await client.bundle({atomic:corrected},{key:"amend-document"});
  assert.equal(replay.ok,true);assert.equal(replay.replayed,true);assert.deepEqual(replay.applied,bundle.applied);
  const pyReplay=pythonRun(f,`
kind=int if binding.ID_WIRE=="safe-number-v13" else str
r=binding.apply_conservation_piece_document(client,{"ids":[kind(7),kind(6)]},key="mixed-benches")
assert r["ok"] and r["replayed"] and r["changed"]==[kind(6),kind(7)] and r["unchanged"]==[]
print(json.dumps({"replayed":r["replayed"]}))
`,{token:"clerk"});
  assert.deepEqual(pyReplay,{replayed:true});await verifyReads(expectedFinal);assert.deepEqual(state(),final);
  console.log(JSON.stringify({wire,initial:initial.rows,afterFirst:afterFirst.rows,afterBundle:afterBundle.rows,final,replays:3}));
 }finally{await f.stop();}
});
