// R02: one ordered typed read includes a nested visible shelf and a declared
// fixed-scope active reservation count; normal mutation changes the next read.
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import {join} from "node:path";
import {after,test} from "node:test";
import {cleanupTemp,root,startFixture} from "../test-support/service-fixture.mjs";
import {pythonRun,sdkEntry,tsClient} from "./final-support.mjs";
const definition=readFileSync(join(root,"product/tests/fixtures/ordinary-reading-catalogue/app.aip"),"utf8");
const seed=[
  "INSERT INTO ${S}.reader(id) VALUES(1),(2);",
  "INSERT INTO ${S}.shelf(id,owner_id,name) VALUES(1,1,'East'),(2,2,'West');",
  "INSERT INTO ${S}.book(id,owner_id,shelf_id,title,published) VALUES(1,1,1,'Zephyr',true),(2,1,1,'Almanac',true),(3,1,2,'Empty',true),(4,1,1,'Unpublished',false),(5,2,2,'Fieldwork',true),(6,2,2,'Atlas',true);",
  "INSERT INTO ${S}.reservation(id,book_id,active,released) VALUES(1,1,true,true),(2,1,true,true),(3,1,true,false),(4,1,false,true),(5,2,true,true),(6,4,true,true),(7,5,true,true),(8,3,true,false),(9,5,true,true),(10,6,true,true);"
].join(" ");
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary reading catalogue fixed-scope projection ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{alice:1,bob:2},sdkImport:sdkEntry});
 try{
  const id=n=>wire==="safe"?n:String(n);
  const q={read:"Book",select:["id","title","activeReservations",{shelf:{select:["id","name"]}}],sort:[{field:"activeReservations",dir:"desc"},{field:"title",dir:"asc"},{field:"id",dir:"asc"}]};
  const oracle=actor=>JSON.parse(f.sql("SELECT COALESCE(json_agg(json_build_object('id',id::text,'title',title,'activeReservations',n,'shelf',shelf) ORDER BY n DESC,title,id),'[]'::json) FROM (SELECT b.id,b.title,(SELECT count(*) FROM ${S}.reservation r WHERE r.book_id=b.id AND r.active AND r.released) n,CASE WHEN s.owner_id="+actor+" THEN json_build_object('id',s.id::text,'name',s.name) ELSE NULL END shelf FROM ${S}.book b JOIN ${S}.shelf s ON s.id=b.shelf_id WHERE b.owner_id="+actor+" AND b.published) t"));
  const canonical=rows=>rows.map(r=>{assert.equal(typeof r.id,wire==="safe"?"number":"string");assert.ok(Number.isSafeInteger(r.activeReservations));if(r.shelf!==null)assert.equal(typeof r.shelf.id,wire==="safe"?"number":"string");return {...r,id:String(r.id),shelf:r.shelf===null?null:{...r.shelf,id:String(r.shelf.id)}};});
  const read=async c=>{const r=await c.read(q);assert.ok(Array.isArray(r.rows),JSON.stringify(r));return canonical(r.rows);};
  const pyRead=token=>pythonRun(f,`
query=json.loads(os.environ["QUERY"])
rows=binding.read_book(client,query)
kind=int if binding.ID_WIRE=="safe-number-v13" else str
assert all(type(r["id"]) is kind and type(r["activeReservations"]) is int and (r["shelf"] is None or type(r["shelf"]["id"]) is kind) for r in rows)
print(json.dumps([{**r,"id":str(r["id"]),"shelf":None if r["shelf"] is None else {**r["shelf"],"id":str(r["shelf"]["id"])}} for r in rows]))
`,{token,env:{QUERY:JSON.stringify(q)}});
  const alice=await tsClient(f,"alice"),bob=await tsClient(f,"bob");
  const initialA=oracle(1),initialB=oracle(2);
  assert.deepEqual(initialA.map(r=>[r.title,r.activeReservations]),[["Zephyr",2],["Almanac",1],["Empty",0]]);
  assert.deepEqual(initialB.map(r=>[r.title,r.activeReservations]),[["Fieldwork",2],["Atlas",1]]);
  assert.equal(initialA[2].shelf,null);
  assert.deepEqual(await read(alice),initialA);const cachedA=await alice.read(q);assert.equal(cachedA.cached,true);assert.deepEqual(canonical(cachedA.rows),initialA);
  assert.deepEqual(await read(bob),initialB);assert.deepEqual(pyRead("alice"),initialA);assert.deepEqual(pyRead("bob"),initialB);
  // Caller cannot edit the declared aggregate source scope or read otherwise
  // hidden reservations, even if it knows source field names.
  const refusals=[];
  for(const query of [{...q,filter:[{field:"released",op:"eq",value:false}]},{aggregate:"Book.activeReservations",input:{},filter:[{field:"released",op:"eq",value:false}]}]){
    const refusal=(await f.post("/read",{query},{token:"alice"})).body;
    assert.equal(refusal.ok,false,JSON.stringify(refusal));assert.match(refusal.code,/^WIRE\./u);refusals.push(refusal.code);
  }
  for(const n of [3,7]){
    const refusal=await alice.apply({apply:"Reservation.cancel",target:{ids:[id(n)]}},{key:"denied-"+n});
    assert.equal(refusal.ok,false,JSON.stringify(refusal));refusals.push(refusal.code);
    assert.deepEqual(oracle(1),initialA);assert.deepEqual(oracle(2),initialB);
  }
  assert.deepEqual(refusals,["WIRE.FILTER_NOT_ALLOWED","WIRE.NOT_EXPOSED","WIRE.MISSING_TARGET","WIRE.MISSING_TARGET"]);
  const changed=await alice.apply({apply:"Reservation.cancel",target:{ids:[id(1)]}},{key:"alice-cancel"});
  assert.equal(changed.ok,true,JSON.stringify(changed));assert.deepEqual(changed.changed,[id(1)]);
  const afterA=oracle(1);
  assert.deepEqual(afterA.map(r=>[r.title,r.activeReservations]),[["Almanac",1],["Zephyr",1],["Empty",0]]);
  const refreshed=await alice.read(q);assert.equal(refreshed.cached,false);assert.deepEqual(canonical(refreshed.rows),afterA);assert.deepEqual(pyRead("alice"),afterA);
  // Python generated read and write on the *same* client, before and after a
  // normal mutation, then independently compare fresh TypeScript projection.
  const py=pythonRun(f,`
query=json.loads(os.environ["QUERY"])
def canonical(rows):
    kind=int if binding.ID_WIRE=="safe-number-v13" else str
    assert all(type(r["id"]) is kind and type(r["activeReservations"]) is int and (r["shelf"] is None or type(r["shelf"]["id"]) is kind) for r in rows)
    return [{**r,"id":str(r["id"]),"shelf":None if r["shelf"] is None else {**r["shelf"],"id":str(r["shelf"]["id"])}} for r in rows]
before=canonical(binding.read_book(client,query))
n=7 if binding.ID_WIRE=="safe-number-v13" else "7"
changed=binding.apply_reservation_cancel(client,{"ids":[n]},key="bob-cancel")
after=canonical(binding.read_book(client,query))
print(json.dumps({"before":before,"changed":changed,"after":after}))
`,{token:"bob",env:{QUERY:JSON.stringify(q)}});
  const afterB=oracle(2);
  assert.deepEqual(py.before,initialB);assert.equal(py.changed.ok,true,JSON.stringify(py.changed));assert.deepEqual(py.changed.changed,[id(7)]);
  assert.deepEqual(afterB.map(r=>[r.title,r.activeReservations]),[["Atlas",1],["Fieldwork",1]]);
  assert.deepEqual(py.after,afterB);assert.deepEqual(await read(await tsClient(f,"bob")),afterB);
  assert.deepEqual(await read(alice),afterA);
  assert.equal(f.sql("SELECT count(*) FROM ${S}.reservation WHERE active AND NOT released"),"2");
  console.log(JSON.stringify({wire,aliceBefore:initialA,aliceAfter:afterA,bobBefore:initialB,bobAfter:afterB,changed:[changed,py.changed],refusals}));
 }finally{await f.stop();}
});
