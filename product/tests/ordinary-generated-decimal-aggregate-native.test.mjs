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
