// Worker-free ordinary consumer actions: observe actual SDK HTTP requests
// without substituting a response; compare durable state by independent SQL.
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import {after,test} from "node:test";
import {cleanupTemp,startFixture} from "../test-support/service-fixture.mjs";
import {pythonRun,sdkEntry,tsClient} from "./final-support.mjs";
const pins=readFileSync(new URL("./fixtures/ordinary-conservation-watch-notes/app.aip",import.meta.url),"utf8");
const workshop=readFileSync(new URL("./fixtures/ordinary-workshop-preferences/app.aip",import.meta.url),"utf8");
const pinSeed=[
 "INSERT INTO ${S}.custodian(id) VALUES(1),(2)",
 "INSERT INTO ${S}.specimen(id,label,available) VALUES(11,'Paper map',true),(12,'Ink tray',true),(13,'Quarantined roll',false)",
 "INSERT INTO ${S}.watch_mark(id,owner_id,specimen_id) VALUES(90,2,11)",
 "INSERT INTO ${S}.condition_note(id,writer_id,specimen_id,detail) VALUES(80,2,11,'Other curator observation')"
].join(";")+";";
const workshopSeed="INSERT INTO ${S}.operator(id,console_name) VALUES(1,'North bench'),(2,'South bench'); INSERT INTO ${S}.instrument(id,label,available) VALUES(10,'Gauge',true),(11,'Clamp',true),(12,'Probe',true),(13,'Micrometer',true),(14,'Balance',false); INSERT INTO ${S}.selected_instrument(id,operator_id,instrument_id) VALUES(100,1,10),(101,2,13)";
function observeHttp(f){
 const original=globalThis.fetch,events=[];let allCount=0;
 globalThis.fetch=async(input,init)=>{
  const url=typeof input==="string"?input:input.url??String(input);
  if(url.startsWith(f.base+"/")&&init?.method==="POST"){
   const path=url.slice(f.base.length);allCount++;
   if(path!=="/session"){assert.equal(typeof init.body,"string");events.push({path,body:JSON.parse(init.body)})}
  }
  return original(input,init);
 };
 return {take(){return events.splice(0)},count(){return allCount},restore(){globalThis.fetch=original}};
}
const readEvent=query=>({path:"/read",body:{query}});
const writeEvent=(request,key)=>({path:"/apply",body:{request,key}});
function requireAck(result){
 if(!result.ok)throw Object.assign(Error("Refused"),{code:result.code});
 return result;
}
function createId(result,resource){
 requireAck(result);assert.equal(result.created.length,1);assert.equal(result.created[0].resource,resource);assert.notEqual(result.created[0].id,null);return result.created[0].id;
}
const watchQuery=specimen=>({read:"WatchMark",select:["id"],filter:[{field:"specimen",op:"eq",value:specimen}],limit:1});
const watchAdd=(owner,specimen)=>({atomic:[{create:"WatchMark",values:{owner,specimen}}]});
const watchDrop=target=>({apply:"WatchMark.drop",target:{ids:[target]}});
const noteAdd=(writer,specimen,detail)=>({atomic:[{create:"ConditionNote",values:{writer,specimen,detail}}]});
const noteEdit=(target,detail)=>({apply:"ConditionNote.revise",target:{ids:[target]},values:{detail}});
const noteDiscard=target=>({apply:"ConditionNote.discard",target:{ids:[target]}});
// Test-only independent consumer. Never resolve scope or business permission
// in client code: actual generated SDK and declared server policy decide.
function conservationActions(client,owner,newKey){
 return {
  async add(specimen){return createId(await client.bundle(watchAdd(owner,specimen),{key:newKey()}),"WatchMark")},
  async drop(specimen){
   const {rows}=await client.read(watchQuery(specimen));
   if(!rows.length)return false;
   requireAck(await client.apply(watchDrop(rows[0].id),{key:newKey()}));return true;
  },
  async toggle(specimen){
   if(await this.drop(specimen))return {selected:false,id:null};
   return {selected:true,id:await this.add(specimen)};
  },
  async annotate(specimen,detail){return createId(await client.bundle(noteAdd(owner,specimen,detail),{key:newKey()}),"ConditionNote")},
  async revise(id,detail){requireAck(await client.apply(noteEdit(id,detail),{key:newKey()}))},
  async discard(id){requireAck(await client.apply(noteDiscard(id),{key:newKey()}))}
 };
}
const sequence=prefix=>{let n=0;return ()=>prefix+(++n)};
const pinState=sql=>JSON.parse(sql("SELECT jsonb_build_object('marks',(SELECT jsonb_agg(to_jsonb(m) ORDER BY id) FROM ${S}.watch_mark m),'notes',(SELECT jsonb_agg(to_jsonb(n) ORDER BY id) FROM ${S}.condition_note n),'specimens',(SELECT jsonb_agg(to_jsonb(s) ORDER BY id) FROM ${S}.specimen s),'actors',(SELECT jsonb_agg(to_jsonb(a) ORDER BY id) FROM ${S}.custodian a))"));
const operatorQuery={read:"Operator",select:["id","consoleName"],sort:[{field:"id",dir:"asc"}]};
const selectionsQuery={read:"SelectedInstrument",select:["id","operator","instrument"],sort:[{field:"id",dir:"asc"}]};
const workshopState=sql=>JSON.parse(sql("SELECT jsonb_build_object('operators',(SELECT jsonb_agg(to_jsonb(o) ORDER BY id) FROM ${S}.operator o),'choices',(SELECT jsonb_agg(to_jsonb(c) ORDER BY id) FROM ${S}.selected_instrument c),'instruments',(SELECT jsonb_agg(to_jsonb(i) ORDER BY id) FROM ${S}.instrument i))"));
async function saveSettings(f,credential,shownOwner,title,desired,key){
 if(!credential)throw Object.assign(Error("No credential"),{code:"UI.NO_CREDENTIAL"});
 // A new official client deliberately avoids another client's stale cache.
 const client=await tsClient(f,credential);
 const owner=(await client.read(operatorQuery)).rows;
 if(owner.length!==1||owner[0].id!==shownOwner)throw Object.assign(Error("Screen scope changed"),{code:"UI.SCOPE_CHANGED"});
 const rows=(await client.read(selectionsQuery)).rows;
 const current=new Set(rows.map(r=>r.instrument)),want=new Set(desired);
 const atomic=[{apply:"Operator.configure",target:{ids:[shownOwner]},values:{consoleName:title}},
  ...rows.filter(r=>!want.has(r.instrument)).map(r=>({apply:"SelectedInstrument.drop",target:{ids:[r.id]}})),
  ...desired.filter(v=>!current.has(v)).map(v=>({create:"SelectedInstrument",values:{operator:shownOwner,instrument:v}}))];
 requireAck(await client.bundle({atomic},{key}));
 return atomic;
}
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary owned selection and condition annotations "+wire,{timeout:120000},async()=>{
 const f=await startFixture({definition:pins,seed:pinSeed,wire,actors:{one:1,two:2},sdkImport:sdkEntry});
 const observed=observeHttp(f);
 try{
  const id=n=>wire==="safe"?Number(n):String(n);
  const client=await tsClient(f,"one"),other=await tsClient(f,"two");
  const api=conservationActions(client,id(1),sequence("watch-"));
  const before=pinState(f.sql);
  const added=await api.toggle(id(11));assert.equal(added.selected,true);assert.equal(typeof added.id,wire==="safe"?"number":"string");
  assert.deepEqual(observed.take(),[readEvent(watchQuery(id(11))),writeEvent(watchAdd(id(1),id(11)),"watch-1")]);
  assert.deepEqual(pinState(f.sql).marks.map(r=>[r.owner_id,r.specimen_id]).sort((a,b)=>a[0]-b[0]),[[1,11],[2,11]]);
  const stored=pinState(f.sql);
  const replay=await client.bundle(watchAdd(id(1),id(11)),{key:"watch-1"});
  assert.equal(replay.ok,true);assert.equal(replay.replayed,true);assert.deepEqual(pinState(f.sql),stored);assert.deepEqual(observed.take(),[writeEvent(watchAdd(id(1),id(11)),"watch-1")]);
  const foreignDrop=await other.apply(watchDrop(added.id),{key:"foreign-drop"});
  assert.equal(foreignDrop.ok,false);assert.equal(foreignDrop.code,"WIRE.MISSING_TARGET");assert.deepEqual(pinState(f.sql),stored);observed.take();
  const toggled=await api.toggle(id(11));assert.deepEqual(toggled,{selected:false,id:null});
  assert.deepEqual(observed.take(),[readEvent(watchQuery(id(11))),writeEvent(watchDrop(added.id),"watch-2")]);
  assert.deepEqual(pinState(f.sql),before);
  const second=await api.add(id(12));
  assert.deepEqual(observed.take(),[writeEvent(watchAdd(id(1),id(12)),"watch-3")]);
  assert.equal(await api.drop(id(12)),true);
  assert.deepEqual(observed.take(),[readEvent(watchQuery(id(12))),writeEvent(watchDrop(second),"watch-4")]);
  assert.deepEqual(pinState(f.sql),before);
  // Different consumer with no cached empty read; absent relation is a no-op.
  const fresh=conservationActions(await tsClient(f,"one"),id(1),sequence("absent-"));
  assert.equal(await fresh.drop(id(12)),false);assert.deepEqual(observed.take(),[readEvent(watchQuery(id(12)))]);
  const receiptSequence=()=>f.sql("SELECT last_value||'|'||is_called FROM ${S}.watch_mark_id_seq");
  const watchSeq=receiptSequence();
  const spoof=await client.bundle(watchAdd(id(2),id(12)),{key:"spoof-watch"});
  assert.equal(spoof.ok,false);assert.equal(spoof.code,"WIRE.MISSING_TARGET");observed.take();assert.deepEqual(pinState(f.sql),before);
  await assert.rejects(api.add(id(13)),{code:"WIRE.MISSING_TARGET"});assert.deepEqual(observed.take(),[writeEvent(watchAdd(id(1),id(13)),"watch-5")]);assert.deepEqual(pinState(f.sql),before);assert.equal(receiptSequence(),watchSeq);
  const noteSeq=()=>f.sql("SELECT last_value||'|'||is_called FROM ${S}.condition_note_id_seq");
  const noteBefore=noteSeq();
  for(const values of [[id(2),id(11), "Spoof"],[id(1),id(13),"Unavailable parent"]]){
   const rejected=await client.bundle(noteAdd(...values),{key:"bad-note-"+values[1]});assert.equal(rejected.ok,false);assert.equal(rejected.code,"WIRE.MISSING_TARGET");assert.deepEqual(pinState(f.sql),before);assert.equal(noteSeq(),noteBefore);observed.take();
  }
  const note=await api.annotate(id(11),"Edge abrasion");
  assert.deepEqual(observed.take(),[writeEvent(noteAdd(id(1),id(11),"Edge abrasion"),"watch-6")]);
  const recorded=pinState(f.sql);
  assert.deepEqual(recorded.notes.find(r=>r.id===Number(note)),{id:Number(note),writer_id:1,specimen_id:11,detail:"Edge abrasion"});
  const denied=await other.apply(noteEdit(note,"Other changed"),{key:"wrong-note"});
  assert.equal(denied.ok,false);assert.equal(denied.code,"WIRE.FORBIDDEN");assert.deepEqual(pinState(f.sql),recorded);observed.take();
  const deniedDelete=await other.apply(noteDiscard(note),{key:"wrong-remove"});
  assert.equal(deniedDelete.ok,false);assert.equal(deniedDelete.code,"WIRE.FORBIDDEN");assert.deepEqual(pinState(f.sql),recorded);observed.take();
  await api.revise(note,"Edge stabilized");
  assert.deepEqual(observed.take(),[writeEvent(noteEdit(note,"Edge stabilized"),"watch-7")]);
  const changed=pinState(f.sql);
  assert.deepEqual(changed.notes.find(r=>r.id===Number(note)),{id:Number(note),writer_id:1,specimen_id:11,detail:"Edge stabilized"});
  const py=pythonRun(f,`
q={"read":"ConditionNote","select":["id","writer","specimen","detail"]}
rows=binding.read_condition_note(client,q)
kind=int if binding.ID_WIRE=="safe-number-v13" else str
assert all(type(r["id"]) is kind and type(r["writer"]) is kind and type(r["specimen"]) is kind for r in rows)
print(json.dumps(rows))
`,{token:"two"});
  assert.deepEqual(py.map(r=>[String(r.id),String(r.writer),String(r.specimen),r.detail]).sort((a,b)=>Number(a[0])-Number(b[0])),[[String(note),"1","11","Edge stabilized"],["80","2","11","Other curator observation"]].sort((a,b)=>Number(a[0])-Number(b[0])));
  await api.discard(note);
  assert.deepEqual(observed.take(),[writeEvent(noteDiscard(note),"watch-8")]);
  assert.deepEqual(pinState(f.sql),before);
  console.log(JSON.stringify({wire,toggle:true,explicitAddRemove:true,missingNoWrite:true,ownerNote:true,noFallback:true}));
 }finally{observed.restore();await f.stop()}
});
for(const wire of ["decimal","safe"])test("ordinary workshop fresh selected-instrument atomic settings "+wire,{timeout:120000},async()=>{
 const f=await startFixture({definition:workshop,seed:workshopSeed,wire,actors:{one:1,two:2},sdkImport:sdkEntry});
 const observed=observeHttp(f);
 try{
  const id=n=>wire==="safe"?Number(n):String(n);
  const initial=workshopState(f.sql),client=await tsClient(f,"one");
  assert.deepEqual((await client.read(selectionsQuery)).rows.map(r=>r.instrument),[id(10)]);
  observed.take();
  // External legitimate client updates the same owner while the displayed
  // selection is stale; the save consumer must read fresh and remove it too.
  const otherClient=await tsClient(f,"one");
  const external={atomic:[{create:"SelectedInstrument",values:{operator:id(1),instrument:id(13)}}]};
  const extra=createId(await otherClient.bundle(external,{key:"external-selection"}),"SelectedInstrument");
  observed.take();
  const wanted=[id(11),id(12)];
  const atomic=await saveSettings(f,"one",id(1),"Precision bench",wanted,"fresh-bundle");
  const expected=[{apply:"Operator.configure",target:{ids:[id(1)]},values:{consoleName:"Precision bench"}},
   {apply:"SelectedInstrument.drop",target:{ids:[id(100)]}},{apply:"SelectedInstrument.drop",target:{ids:[extra]}},
   ...wanted.map(instrument=>({create:"SelectedInstrument",values:{operator:id(1),instrument}}))];
  // Generated sequence may be below a seeded explicit ID; selection read is
  // ordered by actual ID, so both deletions follow that exact sorted order.
  expected.splice(1,2,...expected.slice(1,3).sort((a,b)=>Number(a.target.ids[0])-Number(b.target.ids[0])));
  assert.deepEqual(atomic,expected);
  assert.deepEqual(observed.take(),[readEvent(operatorQuery),readEvent(selectionsQuery),writeEvent({atomic:expected},"fresh-bundle")]);
  const applied=workshopState(f.sql);
  assert.deepEqual(applied.operators,[{id:1,console_name:"Precision bench"},{id:2,console_name:"South bench"}]);
  assert.deepEqual(applied.choices.map(r=>[r.operator_id,r.instrument_id]).sort((a,b)=>a[0]-b[0]||a[1]-b[1]),[[1,11],[1,12],[2,13]]);
  assert.deepEqual(applied.instruments,initial.instruments);
  const own11=applied.choices.find(r=>r.operator_id===1&&r.instrument_id===11);
  const refused=[{apply:"Operator.configure",target:{ids:[id(1)]},values:{consoleName:"Should roll back"}},
   {apply:"SelectedInstrument.drop",target:{ids:[id(own11.id)]}},
   {create:"SelectedInstrument",values:{operator:id(1),instrument:id(14)}}];
  await assert.rejects(saveSettings(f,"one",id(1),"Should roll back",[id(12),id(14)],"invalid-choice"),{code:"WIRE.FORBIDDEN"});
  assert.deepEqual(observed.take(),[readEvent(operatorQuery),readEvent(selectionsQuery),writeEvent({atomic:refused},"invalid-choice")]);assert.deepEqual(workshopState(f.sql),applied);
  const countBeforeBad=observed.count();await assert.rejects(saveSettings(f,"invalid-synthetic-token",id(1),"No",[],"bad-credential"),{code:"WIRE.UNAUTHENTICATED"});
  assert.ok(observed.count()>countBeforeBad);assert.ok(observed.take().every(r=>r.path==="/read"));assert.deepEqual(workshopState(f.sql),applied);
  await assert.rejects(saveSettings(f,"two",id(1),"No",[],"scope-changed"),{code:"UI.SCOPE_CHANGED"});
  assert.deepEqual(observed.take(),[readEvent(operatorQuery)]);assert.deepEqual(workshopState(f.sql),applied);
  const countBeforeAbsent=observed.count();await assert.rejects(saveSettings(f,"",id(1),"No",[],"absent-credential"),{code:"UI.NO_CREDENTIAL"});
  assert.equal(observed.count(),countBeforeAbsent);assert.deepEqual(observed.take(),[]);assert.deepEqual(workshopState(f.sql),applied);
  const reader=await tsClient(f,"one");
  assert.deepEqual((await reader.read(selectionsQuery)).rows.map(r=>r.instrument).sort((a,b)=>Number(a)-Number(b)),wanted);observed.take();
  console.log(JSON.stringify({wire,freshReconcile:true,atomicRollback:true,failedReadNoWrite:true,scopeGuard:true,unmodifiedOther:true}));
 }finally{observed.restore();await f.stop()}
});
