// Generated Python standalone Decimal helper: exact declared result, typed ordinary inputs and filters.
import assert from "node:assert/strict";
import { after, test } from "node:test";
import { cleanupTemp, startFixture } from "../test-support/service-fixture.mjs";
import { pythonRun, sdkEntry, tsClient } from "./final-support.mjs";

after(cleanupTemp);
const definition=`
actor Analyst
resource Analyst { fields { id: Id } rows read when id = actor }
access allVolumes(a: Analyst) = true
resource Valve {
 fields { id: Id }
 aggregate setTotal: Decimal(6,2) { source VolumeReading; sourceAccess allVolumes(actor); callerFilter none; rowOutput none; release sum(amount) }
 expose aggregate setTotal
}
resource ValveSet {
 fields { id: Id }
 aggregate total: Decimal(7,2) { input { category: Text(1..30) }; source VolumeReading; sourceAccess allVolumes(actor); where true and category = input.category; callerFilter read; rowOutput none; release sum(amount) }
 expose aggregate total
}
resource VolumeReading {
 fields { id: Id; amount: Decimal(6,2); category: Text(1..30); active: Bool }
 rows read when true
 expose read { select id,amount,category,active; filter category.eq,active.eq,amount.gte; sort id; budget { rows 10; depth 1; cost 100; deadline 1s } }
}
`;
const seed="INSERT INTO ${S}.analyst(id) VALUES(1); INSERT INTO ${S}.volume_reading(id,amount,category,active) VALUES(1,1.25,'Lab',true),(2,2.50,'Lab',false),(3,3.75,'Other',true),(4,0.50,'Lab',true)";
for(const wire of ["decimal","safe"])test(`generated Python standalone Decimal aggregate helper (${wire})`,{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{analyst:1},sdkImport:sdkEntry});
 try{
  const plain={aggregate:"Valve.setTotal"}, scoped={aggregate:"ValveSet.total",input:{category:"Lab"}};
  const filter=[{field:"active",op:"eq",value:true}];
  const combined=[{or:[{field:"active",op:"eq",value:true},{field:"amount",op:"gte",value:"2.50"}]}];
  const other={aggregate:"ValveSet.total",input:{category:"Missing"}};
  const total=where=>f.sql(`SELECT COALESCE(sum(amount),0)::numeric(7,2)::text FROM ${"${S}"}.volume_reading ${where}`);
  const expected=[total(""),total("WHERE category='Lab'"),total("WHERE category='Lab' AND active"),total("WHERE category='Lab' AND (active OR amount>=2.50)"),total("WHERE category='Missing'")];
  assert.deepEqual(expected,["8.00","4.25","1.75","4.25","0.00"]);
  const client=await tsClient(f,"analyst"); const queries=[plain,scoped,{...scoped,filter},{...scoped,filter:combined},other];
  for(const [i,q] of queries.entries()){
    const raw=(await f.post("/read",{query:q},{token:"analyst"})).body;assert.equal(raw.ok,true);assert.deepEqual(raw.rows,[expected[i]]);assert.equal(await client.aggregateDecimal(q),expected[i]);
  }
  const py=pythonRun(f,`
from aip_sdk import AipError
queries=json.loads(os.environ['QUERIES'])
assert binding.CONTRACT_FINGERPRINT==os.environ['FP']
results=[]
for q in queries:
 results.append(binding.aggregate_decimal(client,q['aggregate'],q.get('input'),q.get('filter')))
def refusal(call):
 try: call()
 except AipError as e: return e.code
 raise AssertionError('expected refusal')
errors=[refusal(lambda:binding.aggregate_decimal(client,'Valve.unknown')),refusal(lambda:binding.aggregate_decimal(client,'Valve.setTotal',{},[])),refusal(lambda:binding.aggregate_decimal(client,'ValveSet.total'))]
print(json.dumps({'results':results,'errors':errors}))
`,{token:"analyst",env:{QUERIES:JSON.stringify(queries),FP:f.fingerprint}});
  assert.deepEqual(py,{results:expected,errors:["WIRE.NOT_EXPOSED","WIRE.FILTER_NOT_ALLOWED","WIRE.BAD_REQUEST"]});
  console.log(JSON.stringify({wire,expected,python:py}));
 }finally{await f.stop()}
});

// Sidecar uses the same independently authored request shapes as the local
// catalog and generated type checks, preserving earlier Decimal test above.
import { source as sidecarDefinition } from "./fixtures/aggregate-authoring-source.mjs";
import { binary, run } from "../test-support/service-fixture.mjs";
import { join } from "node:path";
const firstSite="00000000-0000-4000-8000-000000000001",secondSite="00000000-0000-4000-8000-000000000002";
const sidecarSeed=`INSERT INTO \${S}.researcher(id,active) VALUES(1,true);
INSERT INTO \${S}.site(id,label) VALUES('${firstSite}','Optical'),('${secondSite}','Acoustic');
INSERT INTO \${S}.gauge(id,site_id,label,reading,note,state,amount) VALUES
 (1,'${firstSite}','Low',1,NULL,'READY',1.25),
 (2,'${firstSite}','Medium',5,'calibrated','SERVICED',2.50),
 (3,'${firstSite}','High',8,NULL,'READY',3.75),
 (4,'${secondSite}','Other',10,NULL,'SERVICED',4.50);
INSERT INTO \${S}.raw_reading(id,reading) VALUES(1,4),(2,9);`;
for(const wire of ["decimal","safe"])test(`generated standalone aggregate sidecar through native TS and Python SDKs (${wire})`,{timeout:120000},async()=>{
 const f=await startFixture({definition:sidecarDefinition,seed:sidecarSeed,wire,actors:{reviewer:1},sdkImport:sdkEntry});
 try{
  for(const [lang,ext,importName] of [["ts","ts","./binding.ts"],["python","py","binding"]]){
   const receipt=JSON.parse(run(binary,["service","gen",f.appPath,"--wire",wire,"--lang",lang,"--out",join(f.dir,`sidecar.${ext}`),"--aggregate-requests","--binding-import",importName]));
   assert.equal(receipt.aggregateSidecarVersion,"aip-aggregate-sidecar/1");assert.equal(receipt.fingerprint,f.fingerprint);
  }
  const client=await tsClient(f,"reviewer");const sidecar=await import(`file://${join(f.dir,"sidecar.ts")}`);
  const input={siteId:firstSite,gaugeId:wire==="decimal"?"2":2,minimum:2,note:null};
  const count={aggregate:"Report.countByInput",input};
  const intQueries=[count,{...count,filter:[{or:[{field:"reading",op:"gte",value:7},{field:"note",op:"isNull",value:true}]}]},{aggregate:"Report.fixedCount"},{aggregate:"Report.rawCount"}];
  const dec={aggregate:"Report.totalAmount",input:{siteId:firstSite}};
  const decQueries=[dec,{...dec,filter:[{field:"amount",op:"lte",value:"2.50"}]}];
  const intOracle=[Number(f.sql(`SELECT count(*) FROM \${S}.gauge WHERE site_id='${firstSite}' AND reading>=2`)),Number(f.sql(`SELECT count(*) FROM \${S}.gauge WHERE site_id='${firstSite}' AND reading>=2 AND (reading>=7 OR note IS NULL)`)),Number(f.sql("SELECT count(*) FROM ${S}.gauge")),Number(f.sql("SELECT count(*) FROM ${S}.raw_reading"))];
  const decOracle=[f.sql(`SELECT sum(amount)::numeric(22,2)::text FROM \${S}.gauge WHERE site_id='${firstSite}'`),f.sql(`SELECT sum(amount)::numeric(22,2)::text FROM \${S}.gauge WHERE site_id='${firstSite}' AND amount<=2.50`)];
  assert.deepEqual(intOracle,[2,1,4,2]);assert.deepEqual(decOracle,["7.50","3.75"]);
  for(const [i,q] of intQueries.entries()){
   assert.equal(await sidecar.aggregateInteger(client,q),intOracle[i]);assert.equal(await client.aggregate(q),intOracle[i]);
   const raw=(await f.post("/read",{query:q},{token:"reviewer"})).body;assert.equal(raw.ok,true);assert.deepEqual(raw.rows,[intOracle[i]]);
  }
  for(const [i,q] of decQueries.entries()){
   assert.equal(await sidecar.aggregateDecimal(client,q),decOracle[i]);assert.equal(await client.aggregateDecimal(q),decOracle[i]);
   const raw=(await f.post("/read",{query:q},{token:"reviewer"})).body;assert.equal(raw.ok,true);assert.deepEqual(raw.rows,[decOracle[i]]);
  }
  const py=pythonRun(f,`
import sidecar
integers=json.loads(os.environ['INTEGERS']); decimals=json.loads(os.environ['DECIMALS'])
assert sidecar.CONTRACT_FINGERPRINT == binding.CONTRACT_FINGERPRINT
print(json.dumps({'integers':[sidecar.aggregate_integer(client,q) for q in integers], 'decimals':[sidecar.aggregate_decimal(client,q) for q in decimals]}))
`,{token:"reviewer",env:{INTEGERS:JSON.stringify(intQueries),DECIMALS:JSON.stringify(decQueries)}});
  assert.deepEqual(py,{integers:intOracle,decimals:decOracle});
  console.log(JSON.stringify({wire,sidecar:py,sqlOracle:true,rawParity:true}));
 }finally{await f.stop()}
});

import {source as aggregateResponseSource} from "./fixtures/aggregate-response-boundary-source.mjs";
const aggregateBoundarySeed="INSERT INTO ${S}.reader(id,active) VALUES(1,true),(2,false); INSERT INTO ${S}.entry(id,category,adjustment) VALUES(1,'negative',-5),(2,'negative',2),(3,'negative',-5)";
for(const wire of ["decimal","safe"])test(`native standalone count and signed sum response boundary (${wire})`,{timeout:120000},async()=>{
 const f=await startFixture({definition:aggregateResponseSource,seed:aggregateBoundarySeed,wire,actors:{reviewer:1,inactive:2},sdkImport:sdkEntry});
 try{
  for(const [lang,ext,importName] of [["ts","ts","./binding.ts"],["python","py","binding"]])run(binary,["service","gen",f.appPath,"--wire",wire,"--lang",lang,"--out",join(f.dir,`sidecar.${ext}`),"--aggregate-requests","--binding-import",importName]);
  const client=await tsClient(f,"reviewer");const sidecar=await import(`file://${join(f.dir,"sidecar.ts")}`);
  const queries=["negative","empty"].flatMap(category=>["entryCount","distinctCount","signedTotal"].map(name=>({aggregate:"Summary."+name,input:{category}})));
  const sql=JSON.parse(f.sql("SELECT json_build_array((SELECT json_build_array(count(*),count(DISTINCT adjustment),COALESCE(sum(adjustment),0)) FROM ${S}.entry WHERE category='negative'),(SELECT json_build_array(count(*),count(DISTINCT adjustment),COALESCE(sum(adjustment),0)) FROM ${S}.entry WHERE category='empty'))"));
  assert.deepEqual(sql,[[3,2,-8],[0,0,0]]);
  for(const [i,q] of queries.entries()){
   assert.equal(await sidecar.aggregateInteger(client,q),sql.flat()[i]);assert.equal(await client.aggregate(q),sql.flat()[i]);
   const raw=(await f.post("/read",{query:q},{token:"reviewer"})).body;assert.equal(raw.ok,true);assert.deepEqual(raw.rows,[sql.flat()[i]]);
   const denied=(await f.post("/read",{query:q},{token:"inactive"})).body;assert.equal(denied.ok,false);assert.equal(denied.code,"WIRE.ACCESS_DENIED");assert.equal(denied.rows,undefined);
  }
  const py=pythonRun(f,`import sidecar\nqueries=json.loads(os.environ['QUERIES'])\nprint(json.dumps([sidecar.aggregate_integer(client,q) for q in queries]))`,{token:"reviewer",env:{QUERIES:JSON.stringify(queries)}});
  assert.deepEqual(py,sql.flat());console.log(JSON.stringify({wire,sql:sql.flat(),denied:"WIRE.ACCESS_DENIED"}));
 }finally{await f.stop()}
});
