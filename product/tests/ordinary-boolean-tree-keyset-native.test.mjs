// Native ordinary SQL three-valued boolean trees, nested scalar relation read,
// nullable keyset walks and generated SDK parity. Existing booleanFilter grammar.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {cleanupTemp,startFixture} from "../test-support/service-fixture.mjs";
import {pythonRun,sdkEntry,tsClient} from "./final-support.mjs";
const definition=`
resource Curator { fields { id: Id } }
actor Curator
resource Bay {
 fields { id: Id; label: Text(1..20) }
 rows read when true
 expose read { select id, label; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
resource Sample {
 fields { id: Id; bay: Bay; sector: Text; label: Text; grade: Int?; quantity: Int; active: Bool }
 rows read when true
 expose read {
   select id, bay, sector, label, grade, quantity, active
   traverse bay { select id, label }
   filter sector.eq, label.contains, grade.eq, grade.gte, grade.isNull, active.eq
   sort grade, id
   window top = rank partition sector order quantity desc
   budget { rows 8; depth 2; deadline 2s; cost 2000; cursor; nullableCursor; booleanFilter; windowRows 20 }
 }
}
`;
const seed="INSERT INTO ${S}.curator(id) VALUES(1); INSERT INTO ${S}.bay(id,label) VALUES(1,'North Bench'),(2,'South Bench'); "+
"INSERT INTO ${S}.sample(id,bay_id,sector,label,grade,quantity,active) VALUES "+
"(1,1,'north','雪 quartz',NULL,7,true),(2,1,'north','amber',2,8,true),(3,2,'south','雪 feldspar',3,2,true),"+
"(4,2,'south','river',1,4,true),(5,1,'north','雪 limestone',4,1,false),(6,2,'south','granite',NULL,6,true),"+
"(7,1,'north','basalt',3,3,true),(8,2,'south','agate',2,9,false),(9,1,'north','ice',NULL,5,false),(10,2,'south','雪 opal',4,10,true);";
const leaf=(field,op,value)=>({field,op,value});
const cases=[
 {name:"null-or-bounded-active",tree:{and:[leaf("active","eq",true),{or:[leaf("grade","gte",2),leaf("grade","isNull",true)]}]},where:"s.active AND (s.grade >= 2 OR s.grade IS NULL)"},
 {name:"not-null-is-unknown",tree:{not:leaf("grade","eq",2)},where:"NOT (s.grade = 2)"},
 {name:"not-explicit-null-branch",tree:{not:{or:[leaf("grade","eq",2),leaf("grade","isNull",true)]}},where:"NOT (s.grade = 2 OR s.grade IS NULL)"},
 {name:"unicode-substring-and-sector",tree:{and:[{or:[leaf("label","contains","雪"),leaf("sector","eq","north")]},{not:leaf("active","eq",false)}]},where:"(strpos(s.label,'雪') > 0 OR s.sector='north') AND NOT (s.active=false)"},
 {name:"explicit-nonnull",tree:{and:[leaf("grade","isNull",false),{not:leaf("sector","eq","north")} ]},where:"s.grade IS NOT NULL AND NOT (s.sector='north')"},
 {name:"nested-unknown-retained-by-or",tree:{or:[{not:{and:[leaf("grade","gte",2),leaf("sector","eq","north")]}},leaf("grade","isNull",true)]},where:"NOT (s.grade >= 2 AND s.sector='north') OR s.grade IS NULL"}
];
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary boolean filterTree nullable keyset with relation projection ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{curator:1},sdkImport:sdkEntry});
 try{
  const canon=rows=>rows.map(r=>({...r,id:String(r.id),bay:{...r.bay,id:String(r.bay.id)}}));
  const query=tree=>({read:"Sample",select:["id","sector","label","grade","quantity","active",{bay:{select:["id","label"]}}],sort:[{field:"grade",dir:"asc"},{field:"id",dir:"asc"}],filterTree:tree,limit:2});
  const oracle=where=>JSON.parse(f.sql("SELECT COALESCE(json_agg(json_build_object('id',s.id::text,'sector',s.sector,'label',s.label,'grade',s.grade,'quantity',s.quantity,'active',s.active,'bay',json_build_object('id',b.id::text,'label',b.label)) ORDER BY s.grade NULLS LAST,s.id),'[]'::json) FROM ${S}.sample s JOIN ${S}.bay b ON b.id=s.bay_id WHERE "+where));
  const client=await tsClient(f,"curator");
  const all=[];
  for(const c of cases){
   const expected=oracle(c.where);
   const actual=[];let q=query(c.tree);
   for(let page=0;page<12;page++){
    const rows=(await client.read(q)).rows;
    for(const row of rows){assert.equal(typeof row.id,wire==="safe"?"number":"string");assert.equal(typeof row.bay.id,wire==="safe"?"number":"string");}
    actual.push(...rows);
    if(rows.length<2)break;
    const last=rows.at(-1);
    q={...q,after:{id:last.id,grade:last.grade}};
   }
   assert.deepEqual(canon(actual),expected,c.name);
   all.push({name:c.name,query:query(c.tree),expected});
  }
  const py=pythonRun(f,`
cases=json.loads(os.environ["CASES"])
out=[]
for case in cases:
 q=case["query"]
 actual=[]
 for _ in range(12):
  rows=binding.read_sample(client,q)
  for r in rows:
   assert type(r["id"]) is (int if binding.ID_WIRE=="safe-number-v13" else str)
   assert type(r["bay"]["id"]) is (int if binding.ID_WIRE=="safe-number-v13" else str)
  actual.extend(rows)
  if len(rows)<2: break
  last=rows[-1]
  q={**q,"after":{"id":last["id"],"grade":last["grade"]}}
 out.append([{**r,"id":str(r["id"]),"bay":{**r["bay"],"id":str(r["bay"]["id"])}} for r in actual])
print(json.dumps(out))
`,{token:"curator",env:{CASES:JSON.stringify(all)}});
  assert.deepEqual(py,all.map(x=>x.expected));
  const mixed=(await f.post("/read",{query:{...query(cases[0].tree),filter:[leaf("active","eq",true)]}},{token:"curator"})).body;
  assert.equal(mixed.ok,false);assert.equal(mixed.code,"WIRE.BAD_REQUEST",JSON.stringify(mixed));
  // Existing window no-caller-filter contract: independent window call succeeds,
  // mixed caller filterTree is explicitly not accepted by the window request.
  const window=(await client.window("Sample",{window:["top"],select:["id","sector","quantity"],partition:{sector:"south"},limit:8})).rows;
  const expectedWindow=JSON.parse(f.sql("SELECT json_agg(json_build_object('id',id::text,'sector',sector,'quantity',quantity,'top',r) ORDER BY quantity DESC,id) FROM (SELECT id,sector,quantity,rank() OVER (PARTITION BY sector ORDER BY quantity DESC) r FROM ${S}.sample WHERE sector='south') t"));
  assert.deepEqual(window.map(r=>({...r,id:String(r.id)})),expectedWindow);
  const badWindow=(await f.post("/read",{query:{read:"Sample",window:["top"],select:["id"],filterTree:cases[0].tree}},{token:"curator"})).body;
  assert.equal(badWindow.ok,false);assert.equal(badWindow.code,"WIRE.UNKNOWN_KEY",JSON.stringify(badWindow));
  console.log(JSON.stringify({wire,fingerprint:f.fingerprint,cases:all.map(x=>[x.name,x.expected.map(r=>r.id)]),window:expectedWindow}));
 }finally{await f.stop();}
});

// A relationship query should distinguish two independent EXISTS predicates
// from the same-child AND, irrespective of the projected children's limit.
const relationDefinition=`
resource Registrar { fields { id: Id } }
actor Registrar
resource Shelf {
 fields { id: Id; label: Text; priority: Int?; active: Bool }
 rows read when true
 expose read {
   select id, label, priority, active
   filter active.eq
   traverse items via Specimen.shelf { select id, label, score; limit 2 }
   relationFilter items.label.eq, items.score.eq
   sort priority, id
   budget { rows 10; depth 2; deadline 2s; cost 2000; cursor; nullableCursor }
 }
}
resource Specimen {
 fields { id: Id; shelf: Shelf; label: Text; score: Int? }
 rows read when true
 expose read { select id, label, score; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
`;
const relationSeed="INSERT INTO ${S}.registrar(id) VALUES(1); INSERT INTO ${S}.shelf(id,label,priority,active) VALUES "+
"(1,'split',1,true),(2,'joint',1,true),(3,'null-split',NULL,true),(4,'empty',NULL,true),(5,'beyond-projection',2,true),(6,'inactive',3,false); "+
"INSERT INTO ${S}.specimen(id,shelf_id,label,score) VALUES "+
"(1,1,'brass',1),(2,1,'iron',5),(3,2,'brass',5),(4,3,'brass',NULL),(5,3,'wood',5),(6,5,'first sample',1),(7,5,'brass',5),(8,6,'brass',5);";
for(const wire of ["decimal","safe"])test("ordinary reverse relation sameChild versus independent predicates and paging ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition:relationDefinition,seed:relationSeed,wire,actors:{registrar:1},sdkImport:sdkEntry});
 try{
  const independent=[leaf("items.label","eq","brass"),leaf("items.score","eq",5)];
  const cases=[
   {name:"independent",filter:independent,where:"EXISTS(SELECT 1 FROM ${S}.specimen i WHERE i.shelf_id=s.id AND i.label='brass') AND EXISTS(SELECT 1 FROM ${S}.specimen i WHERE i.shelf_id=s.id AND i.score=5)"},
   {name:"sameChild",filter:[{sameChild:independent}],where:"EXISTS(SELECT 1 FROM ${S}.specimen i WHERE i.shelf_id=s.id AND i.label='brass' AND i.score=5)"},
   {name:"active-sameChild",filter:[leaf("active","eq",true),{sameChild:independent}],where:"s.active AND EXISTS(SELECT 1 FROM ${S}.specimen i WHERE i.shelf_id=s.id AND i.label='brass' AND i.score=5)"}
  ];
  const request=filter=>({read:"Shelf",select:["id","label","priority","active",{items:{select:["id","label","score"],limit:1}}],filter,sort:[{field:"priority",dir:"asc"},{field:"id",dir:"asc"}],limit:1});
  const normalize=rows=>rows.map(r=>({...r,id:String(r.id),items:r.items.map(i=>({...i,id:String(i.id)}))}));
  const oracle=where=>JSON.parse(f.sql("SELECT COALESCE(json_agg(json_build_object('id',s.id::text,'label',s.label,'priority',s.priority,'active',s.active,'items',(SELECT COALESCE(json_agg(json_build_object('id',i.id::text,'label',i.label,'score',i.score) ORDER BY i.id),'[]'::json) FROM (SELECT id,label,score FROM ${S}.specimen WHERE shelf_id=s.id ORDER BY id LIMIT 1)i)) ORDER BY s.priority NULLS LAST,s.id),'[]'::json) FROM ${S}.shelf s WHERE "+where));
  const client=await tsClient(f,"registrar"),all=[];
  for(const c of cases){
   let q=request(c.filter),actual=[];
   for(let i=0;i<12;i++){
    const rows=(await client.read(q)).rows;
    for(const r of rows){assert.equal(typeof r.id,wire==="safe"?"number":"string");for(const item of r.items)assert.equal(typeof item.id,wire==="safe"?"number":"string");}
    actual.push(...rows);
    if(rows.length===0)break;
    const last=rows.at(-1);q={...q,after:{id:last.id,priority:last.priority}};
   }
   const expected=oracle(c.where);assert.deepEqual(normalize(actual),expected,c.name);
   all.push({name:c.name,query:request(c.filter),expected});
  }
  assert.deepEqual(all.map(c=>c.expected.map(r=>r.id)),[["1","2","5","6","3"],["2","5","6"],["2","5"]]);
  assert.equal(all[1].expected.find(r=>r.id==="5").items[0].label,"first sample");
  const py=pythonRun(f,`
cases=json.loads(os.environ["CASES"])
out=[]
for case in cases:
 q=case["query"]
 actual=[]
 for _ in range(12):
  rows=binding.read_shelf(client,q)
  for r in rows:
   assert type(r["id"]) is (int if binding.ID_WIRE=="safe-number-v13" else str)
   assert all(type(i["id"]) is (int if binding.ID_WIRE=="safe-number-v13" else str) for i in r["items"])
  actual.extend(rows)
  if not rows: break
  last=rows[-1];q={**q,"after":{"id":last["id"],"priority":last["priority"]}}
 out.append([{**r,"id":str(r["id"]),"items":[{**i,"id":str(i["id"])} for i in r["items"]]} for r in actual])
print(json.dumps(out))
`,{token:"registrar",env:{CASES:JSON.stringify(all)}});
  assert.deepEqual(py,all.map(c=>c.expected));
  console.log(JSON.stringify({wire,fingerprint:f.fingerprint,result:all.map(c=>[c.name,c.expected.map(r=>[r.id,r.items.map(i=>i.id)])])}));
 }finally{await f.stop();}
});
