// DATA-02: parent filter/sort/offset, two visible forward relations, and flat
// bounded reverse children selected after child-row policy, both SDKs.
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import {join} from "node:path";
import {after,test} from "node:test";
import {cleanupTemp,root,startFixture} from "../test-support/service-fixture.mjs";
import {pythonRun,sdkEntry,tsClient} from "./final-support.mjs";
const definition=readFileSync(join(root,"product/tests/fixtures/ordinary-archive-cabinet-pages/app.aip"),"utf8");
const seed=[
 "INSERT INTO ${S}.curator(id) VALUES(1),(2);",
 "INSERT INTO ${S}.archive_site(id,curator_id,label) VALUES(1,1,'North Archive'),(2,2,'Restricted Annex'),(3,2,'South Archive');",
 "INSERT INTO ${S}.reading_room(id,curator_id,site_id,label) VALUES(1,1,1,'Map Room'),(2,1,2,'Shared Corridor'),(3,2,3,'Private Room'),(4,1,1,'Print Room');",
 "INSERT INTO ${S}.cabinet(id,curator_id,room_id,label,priority) VALUES(1,1,1,'A',2),(2,1,2,'B',2),(3,1,3,'C',2),(4,1,4,'D',2),(5,2,3,'E',2),(6,1,1,'F',1),(7,2,3,'G',2);",
 "INSERT INTO ${S}.archive_item(id,cabinet_id,label,visible) VALUES(1,1,'A1',true),(2,1,'A2 hidden',false),(3,1,'A3',true),(4,1,'A4',true),(5,2,'B5 hidden',false),(6,2,'B6',true),(7,2,'B7',true),(8,2,'B8',true),(9,3,'C9 hidden',false),(10,4,'D10',true),(11,5,'E11',true),(12,5,'E12 hidden',false),(13,5,'E13',true),(14,7,'G14',true);"
].join(" ");
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary multi-level cabinet pages ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{alice:1,bob:2},sdkImport:sdkEntry});
 try{
  assert.equal(f.fingerprint,f.serviceFingerprint);
  const id=n=>wire==="safe"?n:String(n);
  const request=(offset=0,limit=2,childLimit=2)=>({read:"Cabinet",select:["id","label","priority",{room:{select:["id","label",{site:{select:["id","label"]}}]}},{items:{select:["id","label"],limit:childLimit}}],filter:[{field:"priority",op:"eq",value:2}],sort:[{field:"priority",dir:"desc"},{field:"id",dir:"asc"}],offset,limit});
  const oracle=(actor,offset,limit,childLimit)=>JSON.parse(f.sql(
    "SELECT COALESCE(json_agg(json_build_object('id',id::text,'label',label,'priority',priority,'room',room,'items',items) ORDER BY priority DESC,id),'[]'::json) FROM ("+
    "SELECT c.id,c.label,c.priority,CASE WHEN r.curator_id="+actor+" THEN json_build_object('id',r.id::text,'label',r.label,'site',CASE WHEN s.curator_id="+actor+" THEN json_build_object('id',s.id::text,'label',s.label) ELSE NULL END) ELSE NULL END room,"+
    "(SELECT COALESCE(json_agg(json_build_object('id',i.id::text,'label',i.label) ORDER BY i.id),'[]'::json) FROM (SELECT id,label FROM ${S}.archive_item WHERE cabinet_id=c.id AND visible ORDER BY id LIMIT "+childLimit+") i) items "+
    "FROM ${S}.cabinet c JOIN ${S}.reading_room r ON r.id=c.room_id JOIN ${S}.archive_site s ON s.id=r.site_id WHERE c.curator_id="+actor+" AND c.priority=2 ORDER BY c.priority DESC,c.id OFFSET "+offset+" LIMIT "+limit+") page"
  ));
  const simple=x=>{assert.equal(typeof x.id,wire==="safe"?"number":"string");return {...x,id:String(x.id)}};
  const canonical=rows=>rows.map(r=>({...simple(r),room:r.room===null?null:{...simple(r.room),site:r.room.site===null?null:simple(r.room.site)},items:r.items.map(simple)}));
  const tsRead=async(c,q)=>canonical((await c.read(q)).rows);
  const pyRead=(token,q)=>pythonRun(f,`
query=json.loads(os.environ["QUERY"])
kind=int if binding.ID_WIRE=="safe-number-v13" else str
def simple(x):
    assert type(x["id"]) is kind
    return {**x,"id":str(x["id"])}
def canonical(rows):
    out=[]
    for r in rows:
        room=None if r["room"] is None else {**simple(r["room"]),"site":None if r["room"]["site"] is None else simple(r["room"]["site"])}
        out.append({**simple(r),"room":room,"items":[simple(i) for i in r["items"]]})
    return out
print(json.dumps(canonical(binding.read_cabinet(client,query))))
`,{token,env:{QUERY:JSON.stringify(q)}});
  const alice=await tsClient(f,"alice"),bob=await tsClient(f,"bob");
  const pages=[[0,2,2],[1,2,2],[2,2,2],[0,3,1],[4,2,2]];
  for(const [offset,limit,childLimit] of pages){
    const q=request(offset,limit,childLimit),expected=oracle(1,offset,limit,childLimit);
    assert.deepEqual(await tsRead(alice,q),expected);assert.deepEqual(pyRead("alice",q),expected);
  }
  const initial=oracle(1,0,2,2);
  assert.deepEqual(initial.map(r=>[r.id,r.items.map(i=>i.id)]),[["1",["1","3"]],["2",["6","7"]]]);
  assert.equal(initial[0].room.site.label,"North Archive");assert.equal(initial[1].room.site,null);
  assert.equal(oracle(1,1,2,2)[1].room,null);
  assert.deepEqual(oracle(1,1,2,2)[1].items,[]);
  const bobPage=request(0,2,2),expectedBob=oracle(2,0,2,2);
  assert.deepEqual(await tsRead(bob,bobPage),expectedBob);assert.deepEqual(pyRead("bob",bobPage),expectedBob);
  assert.deepEqual(expectedBob.map(r=>[r.id,r.items.map(i=>i.id)]),[["5",["11","13"]],["7",["14"]]]);
  const refusals=[];
  for(const q of [{...request(),select:["id",{items:{select:["id"],limit:3}}]},{...request(),select:["id",{items:{select:[{cabinet:{select:["id"]}}],limit:1}}]}]){
    const result=(await f.post("/read",{query:q},{token:"alice"})).body;
    assert.equal(result.ok,false,JSON.stringify(result));assert.match(result.code,/^WIRE\./u);refusals.push(result.code);
  }
  assert.deepEqual(refusals,["WIRE.ROWS_EXCEEDED","WIRE.NESTED_TRAVERSE_NOT_ALLOWED"]);
  const warm=request(1,2,2);
  await alice.read(warm);const before=await alice.read(warm);assert.equal(before.cached,true);
  assert.deepEqual(canonical(before.rows),oracle(1,1,2,2));
  const changed=await alice.apply({apply:"ArchiveItem.hide",target:{ids:[id(6)]}},{key:"hide-item"});
  assert.equal(changed.ok,true,JSON.stringify(changed));assert.deepEqual(changed.changed,[id(6)]);
  const refreshed=await alice.read(warm);assert.equal(refreshed.cached,false);
  const expectedAfter=oracle(1,1,2,2);
  assert.deepEqual(expectedAfter[0].items.map(r=>r.id),["7","8"]);
  assert.deepEqual(canonical(refreshed.rows),expectedAfter);assert.deepEqual(pyRead("alice",warm),expectedAfter);
  assert.deepEqual(await tsRead(bob,bobPage),expectedBob);assert.deepEqual(pyRead("bob",bobPage),expectedBob);
  console.log(JSON.stringify({wire,pages:pages.length,first:initial,after:expectedAfter,bob:expectedBob,refusals,changed}));
 }finally{await f.stop();}
});
