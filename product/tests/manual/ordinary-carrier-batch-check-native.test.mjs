// Independently specified transport assignment check with immutable carrier
// membership. No legacy authority, global invariant or external DB claim.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {createHash} from "node:crypto";
import {readFileSync} from "node:fs";
import {cleanupTemp,startFixture} from "../../test-support/service-fixture.mjs";
import {pythonRun,tsClient,sdkEntry} from "../final-support.mjs";

const definition=readFileSync(new URL("../fixtures/ordinary-carrier-batch-check/app.aip",import.meta.url),"utf8");
const seed="INSERT INTO ${S}.transport_clerk(id) VALUES(1); INSERT INTO ${S}.specimen_batch(id,label) VALUES(1,'mineral lot'),(2,'fiber lot'); "+
 "INSERT INTO ${S}.specimen_carrier(id,batch_id,label) VALUES(1,1,'padded cradle'),(2,2,'flat tray'),(3,1,'sealed case');";
const infrastructure=schema=>"aip_infra_"+createHash("sha256").update(schema).digest("hex").slice(0,52);
after(cleanupTemp);

for(const wire of ["decimal","safe"])test("ordinary relational carrier batch commit check ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{clerk:1},sdkImport:sdkEntry});
 try{
  let client=await tsClient(f,"clerk");
  const id=n=>wire==="safe"?Number(n):String(n);
  const canonical=x=>{assert.equal(typeof x,wire==="safe"?"number":"string");return String(x);};
  const create=(batch,carrier,note)=>({create:"TransportAssignment",values:{batch:id(batch),carrier:id(carrier),note}});
  const revise=(target,values)=>({apply:"TransportAssignment.revise",target:{ids:[target]},values});
  const bundle=(atomic,key)=>client.bundle({atomic},{key});
  const state=()=>JSON.parse(f.sql("SELECT json_build_object('rows',(SELECT COALESCE(json_agg(json_build_array(a.id::text,a.batch_id::text,a.carrier_id::text,a.note,c.batch_id::text,c.label) ORDER BY a.id),'[]'::json) FROM ${S}.transport_assignment a JOIN ${S}.specimen_carrier c ON c.id=a.carrier_id),'carriers',(SELECT json_agg(json_build_array(id::text,batch_id::text,label) ORDER BY id) FROM ${S}.specimen_carrier),'keys',(SELECT COALESCE(json_agg(key ORDER BY key),'[]'::json) FROM ${S}.aip_idem),'audits',(SELECT count(*) FROM "+infrastructure(f.schema)+".aip_audit))"));
  const readQuery={read:"TransportAssignment",select:["id","batch","note",{carrier:{select:["id","label"]}}],sort:[{field:"id",dir:"asc"}],limit:12};
  const verifyReads=async(rows)=>{
   const expected=rows.map(x=>x.filter((_,i)=>i!==4));
   const got=(await client.read(readQuery)).rows.map(x=>[canonical(x.id),canonical(x.batch),canonical(x.carrier.id),x.note,x.carrier.label]);
   assert.deepEqual(got,expected);
   const py=pythonRun(f,`
rows=binding.read_transport_assignment(client,json.loads(os.environ["QUERY"]))
kind=int if binding.ID_WIRE=="safe-number-v13" else str
for row in rows:
 assert type(row["id"]) is kind and type(row["batch"]) is kind and type(row["carrier"]["id"]) is kind
print(json.dumps([[str(row["id"]),str(row["batch"]),str(row["carrier"]["id"]),row["note"],row["carrier"]["label"]] for row in rows]))
`,{token:"clerk",env:{QUERY:JSON.stringify(readQuery)}});
   assert.deepEqual(py,expected);
   assert.equal(f.sql("SELECT count(*) FROM ${S}.transport_assignment a JOIN ${S}.specimen_carrier c ON c.id=a.carrier_id WHERE a.batch_id<>c.batch_id"),"0");
  };
  const refusal=async(p,before)=>{
   const r=await p;assert.equal(r.ok,false,JSON.stringify(r));assert.equal(r.code,"WIRE.CHECK_FAILED",JSON.stringify(r));assert.deepEqual(state(),before);
  };
  const initial=state();
  const carriers=[["1","1","padded cradle"],["2","2","flat tray"],["3","1","sealed case"]];
  assert.deepEqual(initial,{rows:[],carriers,keys:[],audits:0});
  for(const [table,column] of [["specimen_batch","batch_id"],["specimen_carrier","carrier_id"]]){
   assert.equal(f.sql("SELECT count(*) FROM pg_constraint WHERE conrelid='${S}.transport_assignment'::regclass AND confrelid='${S}."+table+"'::regclass AND contype='f' AND convalidated AND conkey=ARRAY[(SELECT attnum FROM pg_attribute WHERE attrelid='${S}.transport_assignment'::regclass AND attname='"+column+"')] AND confkey=ARRAY[(SELECT attnum FROM pg_attribute WHERE attrelid='${S}."+table+"'::regclass AND attname='id')]"),"1");
  }

  // Two existing parent records are valid individually but not as an
  // inconsistent pair. The commit-time relational check must reject the
  // creation, rather than invent or weaken FK semantics.
  await refusal(bundle([create(1,2,"mismatch")],"retry-create"),initial);
  const r=await bundle([create(1,1,"crate A")],"assign-first");
  assert.equal(r.ok,true,JSON.stringify(r));assert.equal(r.created.length,1);
  const first=r.created[0].id;canonical(first);
  const secondValues=create(2,2,"crate B").values;
  const second=pythonRun(f,`
v=json.loads(os.environ["VALUES"])
r=binding.create_transport_assignment(client,v,key="assign-second")
assert r["ok"] and len(r["created"])==1
print(json.dumps({"id":r["created"][0]["id"]}))
`,{token:"clerk",env:{VALUES:JSON.stringify(secondValues)}}).id;
  canonical(second);assert.notEqual(String(first),String(second));
  // Fresh independent TS connection after separate generated Python mutation.
  client=await tsClient(f,"clerk");
  const original=[[String(first),"1","1","crate A","1","padded cradle"],[String(second),"2","2","crate B","2","flat tray"]];
  const before=state();assert.deepEqual(before,{rows:original,carriers,keys:["assign-first","assign-second"],audits:2});
  await verifyReads(original);

  // A single inconsistent reference update and a late inconsistent update
  // after a valid note amendment are each rejected by the same declared
  // relational check. Full previous rows and journal/audit remain exact.
  await refusal(client.apply(revise(first,{carrier:id(2)}),{key:"bad-carrier"}),before);
  const prefix=revise(second,{note:"crate B checked"});
  await refusal(bundle([prefix,revise(first,{batch:id(2)})],"repair-assignment"),before);
  assert.equal(f.sql("SELECT count(*) FROM ${S}.aip_idem WHERE key IN ('retry-create','bad-carrier','repair-assignment')"),"0");

  // Both changed FK values are individually valid; a temporary mismatch
  // within one atomic bundle is repaired before commit, preserving assignment
  // identity. The exact previously refused key can now settle.
  const corrected=[prefix,revise(first,{batch:id(2)}),revise(first,{carrier:id(2)})];
  const repaired=await bundle(corrected,"repair-assignment");
  assert.equal(repaired.ok,true,JSON.stringify(repaired));assert.deepEqual(repaired.applied.map(x=>x.changed),[[second],[first],[first]]);
  const repairedRows=[[String(first),"2","2","crate A","2","flat tray"],[String(second),"2","2","crate B checked","2","flat tray"]];
  const repairedState=state();assert.deepEqual(repairedState,{rows:repairedRows,carriers,keys:["assign-first","assign-second","repair-assignment"],audits:5});
  await verifyReads(repairedRows);

  // Separate corrected creation using the originally failed create key.
  const validCreate=create(1,3,"crate C");
  const added=await bundle([validCreate],"retry-create");assert.equal(added.ok,true,JSON.stringify(added));assert.equal(added.created.length,1);
  const third=added.created[0].id;canonical(third);assert.ok(![first,second].map(String).includes(String(third)));
  const finalRows=[...repairedRows,[String(third),"1","3","crate C","1","sealed case"]];
  const final=state();assert.deepEqual(final,{rows:finalRows,carriers,keys:["assign-first","assign-second","repair-assignment","retry-create"],audits:6});
  await verifyReads(finalRows);

  // Genuine service restart; corrected atomic receipt and original Python
  // create receipt replay without modifying any persisted reference or note.
  await f.restart();client=await tsClient(f,"clerk");
  const again=await bundle(corrected,"repair-assignment");assert.equal(again.ok,true);assert.equal(again.replayed,true);assert.deepEqual(again.applied,repaired.applied);
  const addedAgain=await bundle([validCreate],"retry-create");assert.equal(addedAgain.ok,true);assert.equal(addedAgain.replayed,true);assert.deepEqual(addedAgain.created,added.created);
  const replay=pythonRun(f,`
r=binding.create_transport_assignment(client,json.loads(os.environ["VALUES"]),key="assign-second")
assert r["ok"] and r["replayed"] and len(r["created"])==1
kind=int if binding.ID_WIRE=="safe-number-v13" else str
assert type(r["created"][0]["id"]) is kind
print(json.dumps({"id":str(r["created"][0]["id"]),"replayed":True}))
`,{token:"clerk",env:{VALUES:JSON.stringify(secondValues)}});
  assert.deepEqual(replay,{id:String(second),replayed:true});
  await verifyReads(finalRows);assert.deepEqual(state(),final);
  console.log(JSON.stringify({wire,original,repaired:repairedRows,final,replays:3}));
 }finally{await f.stop();}
});
