// Ordinary read semantics: intersecting declared ranks and exact window input bound.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {cleanupTemp,startFixture} from "../../test-support/service-fixture.mjs";
import {pythonRun,tsClient,sdkEntry} from "../final-support.mjs";
const definition=`
resource Analyst { fields { id: Id } }
actor Analyst
resource Offer {
 fields { id: Id; price: Int }
 rows read when true
 expose read {
  select id,price
  sort id
  window best = rank order price desc
  window least = rank order price
  budget { rows 4; depth 1; deadline 2s; cost 1000; windowRows 3 }
 }
}
`;
const seed="INSERT INTO ${S}.analyst(id) VALUES(1); INSERT INTO ${S}.offer(id,price) VALUES(1,10),(2,20),(3,30);";
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary intersecting ranking window input bound "+wire,{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{analyst:1},sdkImport:sdkEntry});
 try {
  const client=await tsClient(f,"analyst");
  const base={window:["best","least"],select:["id","price"]};
  const queries=[base,{...base,rankAtMost:{best:1,least:1}},{...base,rankAtMost:{best:2,least:2}}];
  const oracle=(best,least)=>JSON.parse(f.sql("SELECT coalesce(json_agg(json_build_object('id',id::text,'price',price,'best',best,'least',least) ORDER BY price DESC,id),'[]') FROM (SELECT *,rank() OVER (ORDER BY price DESC) best,rank() OVER (ORDER BY price ASC) least FROM ${S}.offer) ranked WHERE best <= "+best+" AND least <= "+least));
  const canonical=rows=>rows.map(r=>{assert.equal(typeof r.id,wire==="safe"?"number":"string");return {...r,id:String(r.id)};});
  const actualTs=async()=>{const results=[];for(const q of queries){try{results.push({rows:canonical((await client.window("Offer",q)).rows)})}catch(e){results.push({code:e.code});}}return results;};
  const actualPy=()=>pythonRun(f,`
from aip_sdk import AipError
queries=json.loads(os.environ["QUERIES"])
results=[]
for q in queries:
 q=dict(q)
 if "rankAtMost" in q: q["rank_at_most"]=q.pop("rankAtMost")
 try:
  rows=binding.window_offer(client,**q)
  kind=int if binding.ID_WIRE=="safe-number-v13" else str
  assert all(type(r["id"]) is kind for r in rows)
  results.append({"rows":[{**r,"id":str(r["id"])} for r in rows]})
 except AipError as e: results.append({"code":e.code})
print(json.dumps(results))
`,{token:"analyst",env:{QUERIES:JSON.stringify(queries)}});
  const expected=[oracle(3,3),oracle(1,1),oracle(2,2)].map(rows=>({rows}));
  assert.deepEqual(expected.map(x=>x.rows.map(r=>r.id)),[["3","2","1"],[],["2"]]);
  assert.deepEqual(await actualTs(),expected);
  assert.deepEqual(actualPy(),expected);
  f.sql("INSERT INTO ${S}.offer(id,price) VALUES(4,40)");
  assert.equal(f.sql("SELECT count(*) FROM ${S}.offer"),"4");
  assert.deepEqual(oracle(1,1),[]);
  const ts=await actualTs(),py=actualPy();
  console.log(JSON.stringify({wire,fingerprint:f.fingerprint,bounded:expected,unboundedOracle:[oracle(4,4),oracle(1,1),oracle(2,2)],oneOverTs:ts,oneOverPy:py}));
  assert.deepEqual(ts,queries.map(()=>({code:"WIRE.WINDOW_INPUT_EXCEEDED"})));
  assert.deepEqual(py,queries.map(()=>({code:"WIRE.WINDOW_INPUT_EXCEEDED"})));
 }finally{await f.stop();}
});
