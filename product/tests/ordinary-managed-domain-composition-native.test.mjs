// Managed service-init counterpart to copied-domain checks in adopted storage.
// Independent ordinary work-ticket domain; no external schema or default authority.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {createHash} from "node:crypto";
import {cleanupTemp,startFixture} from "../test-support/service-fixture.mjs";
import {pythonRun,sdkEntry,tsClient} from "./final-support.mjs";
const definition=`
resource Clerk { fields { id: Id } }
actor Clerk
resource Marker {
 fields { id: Id; label: Text(1..3); units: Int(0..5); note: Text(1..3)? }
 rows read when true
 expose create { allow actor != null; fields label, units, note }
 expose read { select id, label, units, note; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
resource WorkTicket {
 fields { id: Id; title: Text; quantity: Int; memo: Text?; short: Text(1..3)?; done: Bool }
 rows read when true
 expose read { select id, title, quantity, memo, short, done; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
 transition copy { allow actor != null; from true; to short = title }
 transition complete { allow actor != null; from done = false; to done = true; create Marker {label = title; units = quantity; note = memo} }
 transition mark { allow actor != null; from done = false; to done = true }
 expose apply copy { target id; bulk maxRows 2 }
 expose apply complete { target id; bulk maxRows 2 }
 expose apply mark { target id; bulk maxRows 2 }
 expose compose { bulk maxRows 2; transitions mark; create Marker from title, quantity, memo }
}
`;
const seed="INSERT INTO ${S}.clerk(id) VALUES (1); INSERT INTO ${S}.work_ticket(id,title,quantity,memo,short,done) VALUES "+
"(1,'界🧊a',5,NULL,NULL,false),(2,'long',2,NULL,NULL,false),(3,'ok',6,NULL,NULL,false),"+
"(4,'ok',2,'long',NULL,false),(5,'',1,NULL,NULL,false),(6,'ok',-1,NULL,NULL,false),"+
"(7,'ok',2,'',NULL,false),(8,'é',0,'界',NULL,false),(9,'雪',1,NULL,NULL,false),"+
"(10,'ok',3,'🧊',NULL,false),(11,'too long',99,'too long',NULL,false);";
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("managed typed write and compose copied domains ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{clerk:1},sdkImport:sdkEntry});
 try{
  const id=n=>wire==="safe"?n:String(n),ids=ns=>ns.map(id);
  const infra="aip_infra_"+createHash("sha256").update(f.schema).digest("hex").slice(0,52);
  // Observe actual service-init-generated columns and constraints, not a hand-created table.
  const columns=JSON.parse(f.sql("SELECT json_agg(json_build_array(column_name,data_type,is_nullable) ORDER BY column_name) FROM information_schema.columns WHERE table_schema='${S}' AND table_name='marker'"));
  assert.deepEqual(columns,[["id","bigint","NO"],["label","text","NO"],["note","text","YES"],["units","bigint","NO"]]);
  const constraints=JSON.parse(f.sql("SELECT COALESCE(json_agg(pg_get_constraintdef(oid) ORDER BY contype,conname),'[]'::json) FROM pg_constraint WHERE conrelid='${S}.marker'::regclass"));
  assert.ok(constraints.some(c=>c.includes("PRIMARY KEY (id)")));
  assert.ok(constraints.some(c=>c.includes("char_length(label)")));
  assert.ok(constraints.some(c=>c.includes("char_length(note)")));
  const state=()=>JSON.parse(f.sql("SELECT json_build_array((SELECT json_agg(json_build_array(id,done,short) ORDER BY id) FROM ${S}.work_ticket),(SELECT COALESCE(json_agg(json_build_array(label,units,note) ORDER BY id),'[]'::json) FROM ${S}.marker),(SELECT count(*) FROM "+infra+".aip_audit))"));
  const initial=state();
  const client=await tsClient(f,"clerk");
  const apply=(name,ns,key)=>client.apply({apply:"WorkTicket."+name,target:{ids:ids(ns)}},{key});
  const values={label:{item:"title"},units:{item:"quantity"},note:{item:"memo"}};
  const compose=(ns,key,vs=values)=>client.compose({compose:"WorkTicket",targets:{ids:ids(ns)},steps:[{transition:"mark"},{create:"Marker",values:vs}]},{key});
  const refuses=[];
  for(const [name,n,key] of [
   ["copy",2,"copy-high"],["copy",5,"copy-low"],
   ["complete",2,"internal-text-high"],["complete",3,"internal-int-high"],["complete",4,"internal-note-high"],
   ["complete",5,"internal-text-low"],["complete",6,"internal-int-low"],["complete",7,"internal-note-low"],
   ["compose",2,"compose-text-high"],["compose",3,"compose-int-high"],["compose",4,"compose-note-high"],
   ["compose",5,"compose-text-low"],["compose",6,"compose-int-low"],["compose",7,"compose-note-low"]
  ]){
   const r=name==="compose"?await compose([1,n],key):await apply(name,[1,n],key);
   assert.equal(r.ok,false,JSON.stringify({name,key,r,state:state()}));assert.equal(r.code,"WIRE.BAD_VALUE",JSON.stringify(r));
   assert.deepEqual(state(),initial,JSON.stringify({name,key}));
   assert.equal(f.sql("SELECT count(*) FROM ${S}.aip_idem WHERE key='"+key+"'"),"0");
   assert.equal(f.sql("SELECT count(*) FROM "+infra+".aip_audit WHERE request_key='"+key+"'"),"0");
   refuses.push(key);
  }
  const copied=await apply("copy",[1,8],"valid-copy");assert.equal(copied.ok,true);assert.deepEqual(copied.changed,ids([1,8]));
  const completed=await apply("complete",[1,8],"valid-complete");assert.equal(completed.ok,true);assert.deepEqual(completed.changed,ids([1,8]));
  const composed=await compose([9,10],"valid-compose");assert.equal(composed.ok,true);
  const override=await compose([11],"valid-override",{label:{const:"ok"},units:{const:2}});assert.equal(override.ok,true);
  const py=pythonRun(f,`
ids=[9,10] if binding.ID_WIRE=="safe-number-v13" else ["9","10"]
steps=[{"transition":"mark"},{"create":"Marker","values":{"label":{"item":"title"},"units":{"item":"quantity"},"note":{"item":"memo"}}}]
replay=client.compose("WorkTicket",ids,steps,key="valid-compose")
rows=binding.read_marker(client,{"read":"Marker","select":["label","units","note"],"sort":[{"field":"id"}]})
print(json.dumps({"replay":replay,"rows":rows}))
`,{token:"clerk"});
  assert.equal(py.replay.replayed,true);
  const expected=[["界🧊a",5,null],["é",0,"界"],["雪",1,null],["ok",3,"🧊"],["ok",2,null]];
  assert.deepEqual(state()[1],expected);assert.deepEqual(py.rows.map(r=>[r.label,r.units,r.note]),expected);
  assert.deepEqual(state()[0].filter(r=>r[1]).map(r=>r[0]),[1,8,9,10,11]);
  assert.equal(state()[0][0][2],"界🧊a");assert.equal(state()[0][7][2],"é");assert.equal(state()[2],10);
  console.log(JSON.stringify({wire,fingerprint:f.fingerprint,columns,constraints,refused:refuses,state:state(),replayed:py.replay.replayed}));
 }finally{await f.stop();}
});
