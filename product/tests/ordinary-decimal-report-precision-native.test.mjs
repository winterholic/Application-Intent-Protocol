// DATA-03: real precision-38 decimal aggregation across ordinary read surfaces.
import assert from "node:assert/strict";
import { after, test } from "node:test";
import { cleanupTemp, startFixture } from "../test-support/service-fixture.mjs";
import { pythonRun, sdkEntry, tsClient } from "./final-support.mjs";

after(cleanupTemp);
const maximum="9".repeat(36)+".99";
const beyond="1"+"0".repeat(36)+".00";
const definition=`
actor Analyst
resource Analyst { fields { id: Id } rows read when id = actor }
access batchTotals = totalOfVisible(VolumeBatch)
access allVolumes(a: Analyst) = true
resource VolumeBatch {
 fields { id: Id; label: Text(1..30) }
 rows read when true
 aggregate volume: Decimal(38,2) { source VolumeReading; sourceAccess batchTotals; groupKey batch; callerFilter none; rowOutput none; release sum(amount) }
 aggregate allVolume: Decimal(38,2) { source VolumeReading; sourceAccess allVolumes(actor); callerFilter none; rowOutput none; release sum(amount) }
 expose aggregate allVolume
 expose read { select id,label,volume; sort id; budget { rows 20; depth 1; cost 1000; deadline 2s } }
}
resource VolumeReading {
 fields { id: Id; analyst: Analyst; batch: VolumeBatch; category: Text(1..30); amount: Decimal(38,2)? }
 rows read when analyst = actor
 expose read { select id,category,amount; sort id; report category.value; reportSum amount; budget { rows 20; depth 1; cost 1000; deadline 2s } }
}
`;
const seed="INSERT INTO ${S}.analyst(id) VALUES(1),(2),(3),(4),(5); INSERT INTO ${S}.volume_batch(id,label) VALUES(10,'Measured'),(20,'Empty'); INSERT INTO ${S}.volume_reading(id,analyst_id,batch_id,category,amount) VALUES"+
 ` (1,1,10,'Measured',${maximum}),(2,1,10,'Measured',0.00),(3,1,20,'Null',NULL),`+
 ` (4,2,10,'Measured',${maximum}),(5,2,10,'Measured',0.01),(6,3,10,'Measured',-${maximum}),(7,3,10,'Measured',-0.01),(8,5,10,'Measured',-${maximum}),(9,5,10,'Measured',0.00)`;
for(const wire of ["decimal","safe"])test(`ordinary decimal report and aggregate precision limit (${wire})`,{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{normal:1,positive:2,negative:3,empty:4,normalNegative:5},sdkImport:sdkEntry});
 try{
  const parentQ={read:"VolumeBatch",select:["label","volume"]},reportQ={read:"VolumeReading",report:true},scalarQ={aggregate:"VolumeBatch.allVolume"};
  const sqlTotal=n=>f.sql(`SELECT COALESCE(sum(amount),0)::text FROM ${"${S}"}.volume_reading WHERE analyst_id=${n}`);
  assert.deepEqual([1,2,3,4,5].map(sqlTotal),[maximum,beyond,`-${beyond}`,"0",`-${maximum}`]);
  const reportOracle=n=>JSON.parse(f.sql(`SELECT COALESCE(json_agg(json_build_object('group0',category,'count',n,'sum',total::numeric(38,2)::text) ORDER BY category),'[]') FROM (SELECT category,count(*) n,COALESCE(sum(amount),0) total FROM ${"${S}"}.volume_reading WHERE analyst_id=${n} GROUP BY category) q`));
  const parentOracle=n=>JSON.parse(f.sql(`SELECT json_agg(json_build_object('label',b.label,'volume',COALESCE((SELECT sum(r.amount) FROM ${"${S}"}.volume_reading r WHERE r.batch_id=b.id AND r.analyst_id=${n}),0)::numeric(38,2)::text) ORDER BY b.id) FROM ${"${S}"}.volume_batch b`));
  const observed=[];
  for(const [actor,n] of [["normal",1],["positive",2],["negative",3],["empty",4],["normalNegative",5]]){
   const client=await tsClient(f,actor);
   const raw=async query=>{const reply=await f.post("/read",{query},{token:actor});if(!reply.body.ok)assert.equal(reply.body.rows,undefined,"overflow must expose no partial result");return reply.body.ok?{ok:true,rows:reply.body.rows}:{ok:false,code:reply.body.code};};
   const ts=async fn=>{try{return {ok:true,rows:await fn()}}catch(e){return {ok:false,code:e.code}}};
   const rawResults={parent:await raw(parentQ),report:await raw(reportQ),scalar:await raw(scalarQ)};
   const tsResults={parent:await ts(async()=>(await client.read(parentQ)).rows),report:await ts(async()=>(await client.report("VolumeReading",{})).rows),scalar:await ts(async()=>[await client.aggregateDecimal(scalarQ)])};
   const pyResults=pythonRun(f,`
from aip_sdk import AipError
out={}
queries=json.loads(os.environ['QUERIES'])
for key,call in [('parent',lambda:binding.read_volume_batch(client,queries['parent'])),('report',lambda:binding.report_volume_reading(client)),('scalar',lambda:[client.aggregate_decimal('VolumeBatch.allVolume')])]:
 try: out[key]={'ok':True,'rows':call()}
 except AipError as e: out[key]={'ok':False,'code':e.code}
print(json.dumps(out))
`,{token:actor,env:{QUERIES:JSON.stringify({parent:parentQ})}});
   let expected;
   if(n===2||n===3){const error={ok:false,code:"WIRE.OUTPUT_INVALID"};expected={parent:error,report:error,scalar:error};}
   else {expected={parent:{ok:true,rows:parentOracle(n)},report:{ok:true,rows:reportOracle(n)},scalar:{ok:true,rows:[n===1?maximum:n===5?`-${maximum}`:"0.00"]}};}
   assert.deepEqual(rawResults,expected,`${actor} actual raw HTTP`);assert.deepEqual(tsResults,expected,`${actor} generated TS`);assert.deepEqual(pyResults,expected,`${actor} generated Python/official scalar`);
   observed.push({actor,sqlTotal:sqlTotal(n),results:expected});
  }
  console.log(JSON.stringify({wire,observed}));
 }finally{await f.stop()}
});
