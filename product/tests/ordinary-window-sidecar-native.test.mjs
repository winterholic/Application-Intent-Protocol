// Standard native SQL oracle for the ordinary local Python window sidecar.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {join} from "node:path";
import {cleanupTemp,startFixture,run,binary} from "../test-support/service-fixture.mjs";
import {pythonRun,tsClient,sdkEntry} from "./final-support.mjs";
const definition=`
resource Analyst { fields { id: Id } }
actor Analyst
resource Sector { fields { id: Id } rows read when true }
resource Event {
 fields { id: Id; sector: Sector?; label: Text?; score: Decimal(6,2)? }
 rows read when true
 expose read {
  select id,sector,label,score
  refIds sector
  sort id
  window top = rank partition sector,label order score desc
  window running = sum score partition sector,label order score rows unbounded preceding
  budget { rows 20; depth 1; deadline 2s; cost 1000; windowRows 50 }
 }
}
`;
const seed="INSERT INTO ${S}.analyst(id) VALUES(1); INSERT INTO ${S}.sector(id) VALUES(1),(2); INSERT INTO ${S}.event(id,sector_id,label,score) VALUES (1,1,'a',10.00),(2,1,'a',20.00),(3,1,NULL,15.00),(4,NULL,'a',5.00),(5,NULL,NULL,NULL),(6,2,'b',25.00),(7,1,'a',NULL),(8,NULL,'a',7.00);";
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary window sidecar annotations and actual native outcomes ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{analyst:1},sdkImport:sdkEntry});
 try{
  const id=n=>wire==="safe"?n:String(n),client=await tsClient(f,"analyst");
  const base={window:["top","running"],select:["id","sector","label","score"]};
  const valid=[
   {...base,partition:{sector:null,label:"a"},rankAtMost:{top:2}},
   {...base,partition:{sector:id(1),label:null},rankAtMost:{top:2}},
   {...base,partition:{sector:id(1),label:"a"},rankAtMost:{top:2}}
  ];
  const invalid=[
   {...base,partition:{notDeclared:"a"}},
   {...base,partition:{sector:["bad"]}},
   {...base,partition:{label:7}},
   {...base,rankAtMost:{running:1}},
   {...base,rankAtMost:{notDeclared:1}},
   {...base,rankAtMost:{top:"2"}}
  ];
  const sqlConditions=["sector_id IS NULL AND label='a'","sector_id=1 AND label IS NULL","sector_id=1 AND label='a'"];
  const expected=sqlConditions.map(cond=>JSON.parse(f.sql("SELECT json_agg(json_build_object('id',id::text,'sector',sector_id::text,'label',label,'score',score::text,'top',ranking,'running',running) ORDER BY sector_id ASC NULLS LAST,label ASC NULLS LAST,score DESC NULLS FIRST,id) FROM (SELECT id,sector_id,label,score,rank() OVER (PARTITION BY sector_id,label ORDER BY score DESC NULLS FIRST) ranking,sum(score) OVER (PARTITION BY sector_id,label ORDER BY score ASC NULLS LAST,id ROWS UNBOUNDED PRECEDING)::numeric(38,2)::text running FROM ${S}.event WHERE "+cond+")q WHERE ranking<=2")));
  const canonical=rows=>rows.map(r=>{assert.equal(typeof r.id,wire==="safe"?"number":"string");if(r.sector!==null)assert.equal(typeof r.sector,wire==="safe"?"number":"string");return {...r,id:String(r.id),sector:r.sector===null?null:String(r.sector)};});
  for(let i=0;i<valid.length;i++)assert.deepEqual(canonical((await client.window("Event",valid[i])).rows),expected[i]);
  for(const req of invalid)await assert.rejects(client.window("Event",req),{code:"WIRE.BAD_VALUE"});
  const nativeSidecar=JSON.parse(run(binary,["service","gen",f.appPath,"--wire",wire,"--lang","python","--window-requests","--binding-import","binding","--out",join(f.dir,"typed_window.py")],{cwd:f.dir}));
 assert.equal(nativeSidecar.fingerprint,f.fingerprint);assert.equal(nativeSidecar.windowSidecarVersion,"aip-window-request-sidecar/1");
 const py=pythonRun(f,`
import typed_window
from aip_sdk import AipError
data=json.loads(os.environ["QUERY"])
def execute(q):
 q=dict(q)
 if "rankAtMost" in q: q["rank_at_most"]=q.pop("rankAtMost")
 rows=typed_window.window_event(client,**q)
 kind=int if binding.ID_WIRE=="safe-number-v13" else str
 assert all(type(r["id"]) is kind and (r["sector"] is None or type(r["sector"]) is kind) for r in rows)
 return [{**r,"id":str(r["id"]),"sector":None if r["sector"] is None else str(r["sector"])} for r in rows]
valid=[execute(q) for q in data["valid"]]
refused=[]
for q in data["invalid"]:
 try: execute(q); refused.append("unexpected success")
 except AipError as e: refused.append(e.code)
print(json.dumps({"valid":valid,"refused":refused}))
`,{token:"analyst",env:{QUERY:JSON.stringify({valid,invalid})}});
  assert.deepEqual(py.valid,expected);assert.deepEqual(py.refused,Array(6).fill("WIRE.BAD_VALUE"));
  assert.deepEqual(expected.map(rows=>rows.map(r=>r.id)),[["8","4"],["3"],["7","2"]]);
  assert.equal(f.sql("SELECT count(*) FROM ${S}.aip_idem"),"0");
  // Ties are legal: rank may skip a number, and the cap includes all tied
  // rows regardless of the count of distinct rank values.
  f.sql("INSERT INTO ${S}.event(id,sector_id,label,score) VALUES (9,1,'a',20.00)");
  const tieBase={window:["top"],select:["id"],partition:{sector:id(1),label:"a"}};
  const tieRequests=[tieBase,{...tieBase,rankAtMost:{top:1}},{...tieBase,rankAtMost:{top:2}}];
  const tieExpected=[[["7",1],["2",2],["9",2],["1",4]],[["7",1]],[["7",1],["2",2],["9",2]]];
  for(let i=0;i<tieRequests.length;i++)assert.deepEqual((await client.window("Event",tieRequests[i])).rows.map(r=>[String(r.id),r.top]),tieExpected[i]);
  const tiePy=pythonRun(f,`
import typed_window
queries=json.loads(os.environ["QUERY"])
result=[]
for q in queries:
 if "rankAtMost" in q: q["rank_at_most"]=q.pop("rankAtMost")
 result.append([[str(r["id"]),r["top"]] for r in typed_window.window_event(client,**q)])
print(json.dumps(result))
`,{token:"analyst",env:{QUERY:JSON.stringify(tieRequests)}});
  assert.deepEqual(tiePy,tieExpected);


  console.log(JSON.stringify({wire,fingerprint:f.fingerprint,validRows:expected,invalidNative:py.refused,sidecarVersion:nativeSidecar.windowSidecarVersion}));
 }finally{await f.stop();}
});
