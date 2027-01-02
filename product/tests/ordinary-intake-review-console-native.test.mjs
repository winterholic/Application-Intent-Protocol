// Native backend proof for the independent intake-review browser. The same
// seven neutral rows and case inputs are intentionally retained; browser source
// itself remains byte-exact. This never substitutes for a real browser run.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {readFileSync} from "node:fs";
import {cleanupTemp,startFixture} from "../test-support/service-fixture.mjs";
import {pythonRun,sdkEntry,tsClient} from "./final-support.mjs";
const definition=readFileSync(new URL("./fixtures/ordinary-intake-review-console/app.aip",import.meta.url),"utf8");
const seed=[
 "INSERT INTO ${S}.inspector(id,enabled) VALUES(1,true),(2,true),(3,false)",
 "INSERT INTO ${S}.station(id,keeper_id,label,available) VALUES(11,1,'Optical bench',true),(12,2,'Private diffraction bench',true),(13,1,'Closed balance',false)",
 "INSERT INTO ${S}.intake(id,reviewer_id,station_id,summary,phase,received) VALUES(101,1,11,'Ceramic plate A','WAITING','2026-04-03T08:00:00Z'),(102,1,12,'Ceramic plate B','WAITING','2026-04-03T08:00:00Z'),(103,1,11,'Ceramic settled','RESOLVED','2026-04-05T08:00:00Z'),(104,1,11,'Ceramic plate C','WAITING','2026-04-01T08:00:00Z'),(105,1,13,'Glass sample','WAITING','2026-04-06T08:00:00Z'),(201,2,12,'Ceramic private','WAITING','2026-04-07T08:00:00Z'),(301,3,11,'Ceramic inactive','WAITING','2026-04-07T08:00:00Z')"
].join(";")+";";
const cases=[
 {name:"first page",who:"one",phase:"WAITING",term:"Ceramic",station:"",page:1,size:2},
 {name:"last page",who:"one",phase:"WAITING",term:"Ceramic",station:"",page:2,size:2},
 {name:"station filter",who:"one",phase:"WAITING",term:"Ceramic",station:"11",page:1,size:2},
 {name:"resolved",who:"one",phase:"RESOLVED",term:"Ceramic",station:"",page:1,size:2},
 {name:"empty legitimate",who:"one",phase:"WAITING",term:"Absent",station:"",page:1,size:2},
 {name:"other reviewer",who:"two",phase:"WAITING",term:"Ceramic",station:"",page:1,size:2},
 {name:"unavailable own station",who:"one",phase:"WAITING",term:"Glass",station:"",page:1,size:2}
];
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary intake native filtered-total page "+wire,{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{one:1,two:2,disabled:3},sdkImport:sdkEntry});
 try{
  const id=n=>wire==="safe"?Number(n):String(n);
  const kind=wire==="safe"?"number":"string";
  const state=()=>f.sql("SELECT jsonb_build_array((SELECT jsonb_agg(to_jsonb(i) ORDER BY id) FROM ${S}.intake i),(SELECT jsonb_agg(to_jsonb(s) ORDER BY id) FROM ${S}.station s),(SELECT jsonb_agg(to_jsonb(i) ORDER BY id) FROM ${S}.inspector i))");
  const before=state();
  const query=c=>({
   read:"Intake",select:["id","station","summary","phase","received"],
   filter:[{field:"phase",op:"eq",value:c.phase},{field:"summary",op:"contains",value:c.term},...(c.station?[{field:"station",op:"eq",value:id(c.station)}]:[])],
   sort:[{field:"received",dir:"desc"},{field:"id",dir:"asc"}],offset:(c.page-1)*c.size,limit:c.size
  });
  const oracle=c=>{
   const actor=c.who==="one"?1:2;
   const term={"Ceramic":"'Ceramic'","Absent":"'Absent'","Glass":"'Glass'"}[c.term];assert.ok(term);
   const phase={WAITING:"'WAITING'",RESOLVED:"'RESOLVED'"}[c.phase];assert.ok(phase);
   const station=c.station===""?"":(c.station==="11"?" AND i.station_id=11":assert.fail("unexpected oracle station"));
   const where="i.reviewer_id="+actor+" AND i.phase="+phase+" AND strpos(i.summary,"+term+")>0"+station;
   const total=Number(f.sql("SELECT count(*) FROM ${S}.intake i WHERE "+where));
   const offset=(c.page-1)*c.size;
   const rows=JSON.parse(f.sql("SELECT coalesce(json_agg(json_build_array(id::text,summary,phase,received,station,label) ORDER BY received DESC,id),'[]') FROM (SELECT i.id,i.summary,i.phase,i.received,i.station_id::text station,CASE WHEN s.keeper_id="+actor+" AND s.available THEN s.label ELSE 'Unavailable' END label FROM ${S}.intake i JOIN ${S}.station s ON s.id=i.station_id WHERE "+where+" ORDER BY i.received DESC,i.id ASC LIMIT "+c.size+" OFFSET "+offset+") t"));
   return {page:{total,page:c.page,size:c.size,has_next:offset+c.size<total},rows:rows.map(r=>[r[0],r[1],r[2],new Date(r[3]).toISOString(),r[4],r[5]])};
  };
  const canonical=(total,rows,stations,c)=>{
   assert.equal(typeof total,"number");assert.ok(Number.isSafeInteger(total)&&total>=0);
   for(const s of stations)assert.equal(typeof s.id,kind);
   const labels=new Map(stations.map(s=>[s.id,s.label]));
   return {page:{total,page:c.page,size:c.size,has_next:(c.page-1)*c.size+c.size<total},rows:rows.map(r=>{
    assert.equal(typeof r.id,kind);assert.equal(typeof r.station,kind);
    return [String(r.id),r.summary,r.phase,new Date(r.received).toISOString(),String(r.station),labels.get(r.station)??"Unavailable"];
   })};
  };
  const clients={one:await tsClient(f,"one"),two:await tsClient(f,"two")};
  const expected=cases.map(oracle),actual=[];
  for(const [index,c] of cases.entries()){
   const client=clients[c.who],q=query(c);
   const total=await client.aggregate({aggregate:"Intake.total",filter:q.filter});
   const rows=(await client.read(q)).rows;
   const ids=[...new Set(rows.map(r=>r.station))];
   const stations=ids.length?(await client.read({read:"Station",select:["id","label"],filter:[{field:"id",op:"in",value:ids}]})).rows:[];
   const envelope=canonical(total,rows,stations,c);
   assert.deepEqual(envelope,expected[index],c.name);
   if(c.name==="first page")assert.deepEqual(stations,[{id:id(11),label:"Optical bench"}],"raw hidden station reference is not a disclosed label");
   if(c.name==="unavailable own station")assert.deepEqual(stations,[]);
   if(c.name==="empty legitimate")assert.deepEqual([total,rows],[0,[]]);
   actual.push(envelope);
  }
  assert.deepEqual(actual[0].rows.map(r=>[r[0],r[4],r[5]]),[["101","11","Optical bench"],["102","12","Unavailable"]]);
  assert.deepEqual(actual[0].page,{total:3,page:1,size:2,has_next:true});
  assert.deepEqual(actual[1].rows.map(r=>r[0]),["104"]);
  assert.deepEqual(actual[1].page,{total:3,page:2,size:2,has_next:false});
  assert.deepEqual(actual[5].rows.map(r=>[r[0],r[5]]),[["201","Private diffraction bench"]]);
  assert.deepEqual(actual[6].rows.map(r=>[r[0],r[4],r[5]]),[["105","13","Unavailable"]]);
  // Independently exercise generated Python read helpers and the existing
  // aggregate API against the same cases, without mocking the native service.
  for(const who of ["one","two"]){
   const indexes=cases.map((c,i)=>[c,i]).filter(([c])=>c.who===who);
   const py=pythonRun(f,`
kind=int if binding.ID_WIRE=="safe-number-v13" else str
out=[]
for q in json.loads(os.environ["QUERIES"]):
    total=client.aggregate("Intake.total",filter=q["filter"])
    rows=binding.read_intake(client,q)
    assert type(total) is int and all(type(r["id"]) is kind and type(r["station"]) is kind for r in rows)
    ids=list(dict.fromkeys(r["station"] for r in rows))
    stations=binding.read_station(client,{"read":"Station","select":["id","label"],"filter":[{"field":"id","op":"in","value":ids}]}) if ids else []
    assert all(type(r["id"]) is kind for r in stations)
    out.append({"total":total,"rows":rows,"stations":stations})
print(json.dumps(out))
`,{token:who,env:{QUERIES:JSON.stringify(indexes.map(([c])=>query(c)))}});
   assert.equal(py.length,indexes.length);
   for(const [at,[c,index]] of indexes.entries())assert.deepEqual(canonical(py[at].total,py[at].rows,py[at].stations,c),expected[index],"Python "+c.name);
  }
  const q=query(cases[0]),aggregate={aggregate:"Intake.total",input:{},filter:q.filter};
  const disabled=await tsClient(f,"disabled");
  await assert.rejects(disabled.aggregate({aggregate:"Intake.total",filter:q.filter}),{code:"WIRE.ACCESS_DENIED"});
  const disabledRaw=(await f.post("/read",{query:aggregate},{token:"disabled"})).body;
  assert.equal(disabledRaw.ok,false);assert.equal(disabledRaw.code,"WIRE.ACCESS_DENIED");
  const unauthed=(await f.post("/read",{query:aggregate},{token:"invalid-synthetic-token"})).body;
  assert.equal(unauthed.ok,false);assert.equal(unauthed.code,"WIRE.UNAUTHENTICATED");
  for(const malformed of [{...q,filter:[{field:"reviewer",op:"eq",value:id(2)}]},{...aggregate,filter:[{field:"reviewer",op:"eq",value:id(2)}]}]){
   const r=(await f.post("/read",{query:malformed},{token:"one"})).body;assert.equal(r.ok,false);assert.equal(r.code,"WIRE.FILTER_NOT_ALLOWED");
  }
  assert.equal(state(),before,"all ordinary read/negative requests leave SQL exact");
  console.log(JSON.stringify({wire,positive:actual.map((r,i)=>[cases[i].name,r.page.total,r.rows.map(row=>row[0])]),blocked:[disabledRaw.code,unauthed.code],sameFilter:true,generatedPython:true,readOnly:true}));
 }finally{await f.stop()}
});
