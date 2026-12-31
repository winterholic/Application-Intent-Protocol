// Ordinary native per-parent aggregate releases composed with projected child
// limits, nullable operands and exact Decimal domains. Existing DATA-03 syntax.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {cleanupTemp,startFixture} from "../test-support/service-fixture.mjs";
import {pythonRun,sdkEntry,tsClient} from "./final-support.mjs";
const definition=`
resource Analyst { fields { id: Id } }
actor Analyst
access everyone(a: Analyst) = true
resource Batch {
 fields { id: Id; label: Text }
 rows read when true
 aggregate mean: Decimal(4,2)? { source Entry; sourceAccess everyone(actor); groupKey batch; callerFilter none; rowOutput none; release avg(amount) }
 aggregate low: Decimal(4,2)? { source Entry; sourceAccess everyone(actor); groupKey batch; callerFilter none; rowOutput none; release min(amount) }
 aggregate high: Decimal(4,2)? { source Entry; sourceAccess everyone(actor); groupKey batch; callerFilter none; rowOutput none; release max(amount) }
 aggregate uniq: Int { source Entry; sourceAccess everyone(actor); groupKey batch; callerFilter none; rowOutput none; release countDistinct(nonce) }
 aggregate revenue: Decimal(8,4) { source Entry; sourceAccess everyone(actor); groupKey batch; callerFilter none; rowOutput none; release sumProduct(amount, unit) }
 expose read {
  select id,label,mean,low,high,uniq,revenue
  filter id.in
  traverse entries via Entry.batch { select id,amount,unit,nonce; limit 2 }
  sort id
  budget { rows 10; depth 2; deadline 2s; cost 2000; cursor }
 }
}
resource Shipment {
 fields { id: Id; batch: Batch }
 rows read when true
 expose read { select id,batch; traverse batch { select id,mean,low,high,uniq,revenue }; filter id.in; sort id; budget { rows 10; depth 2; deadline 2s; cost 2000 } }
}
resource Entry {
 fields { id: Id; batch: Batch; amount: Decimal(4,2)?; unit: Decimal(4,2)?; nonce: Int? }
 rows read when true
 expose read { select id,amount,unit,nonce; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
`;
const seed="INSERT INTO ${S}.analyst(id) VALUES(1); INSERT INTO ${S}.batch(id,label) VALUES(1,'negative-half'),(2,'positive-half'),(3,'empty'),(4,'all-null'),(5,'overflow'); "+
"INSERT INTO ${S}.shipment(id,batch_id) VALUES(1,1),(2,2),(3,3),(4,4),(5,5); INSERT INTO ${S}.entry(id,batch_id,amount,unit,nonce) VALUES "+
"(1,1,-1.00,1.50,7),(2,1,-1.01,2.00,7),(3,1,NULL,4.00,NULL),"+
"(4,2,1.00,2.00,1),(5,2,1.01,NULL,2),(6,2,NULL,3.00,2),"+
"(7,4,NULL,2.00,1),(8,4,NULL,NULL,NULL),(9,5,99.99,99.99,1),(10,5,99.99,99.99,2);";
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary derived Decimal and distinct releases with actual SDK pages ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{analyst:1},sdkImport:sdkEntry});
 try{
  const id=n=>wire==="safe"?n:String(n);
  const query={read:"Batch",select:["id","label","mean","low","high","uniq","revenue",{entries:{select:["id","amount","unit","nonce"],limit:1}}],filter:[{field:"id",op:"in",value:[1,2,3,4].map(id)}],sort:[{field:"id",dir:"asc"}],limit:2};
  const expected=JSON.parse(f.sql("SELECT json_agg(json_build_object('id',b.id::text,'label',b.label,'mean',a.mean,'low',a.low,'high',a.high,'uniq',a.uniq,'revenue',a.revenue,'entries',e.items) ORDER BY b.id) FROM ${S}.batch b CROSS JOIN LATERAL (SELECT avg(amount)::numeric(4,2)::text mean,min(amount)::text low,max(amount)::text high,count(DISTINCT nonce) uniq,COALESCE(sum(amount*unit),0)::numeric(8,4)::text revenue FROM ${S}.entry WHERE batch_id=b.id)a CROSS JOIN LATERAL (SELECT COALESCE(json_agg(json_build_object('id',x.id::text,'amount',x.amount::text,'unit',x.unit::text,'nonce',x.nonce) ORDER BY x.id),'[]'::json) items FROM (SELECT id,amount,unit,nonce FROM ${S}.entry WHERE batch_id=b.id ORDER BY id LIMIT 1)x)e WHERE b.id<=4"));
  assert.deepEqual(expected.map(r=>[r.mean,r.low,r.high,r.uniq,r.revenue]),[["-1.01","-1.01","-1.00",1,"-3.5200"],["1.01","1.00","1.01",2,"2.0000"],[null,null,null,0,"0.0000"],[null,null,null,1,"0.0000"]]);
  const canonical=rows=>rows.map(r=>({...r,id:String(r.id),entries:r.entries.map(e=>({...e,id:String(e.id)}))}));
  const client=await tsClient(f,"analyst");
  const actual=[];let q=query;
  for(let i=0;i<4;i++){
   const rows=(await client.read(q)).rows;
   for(const r of rows){assert.equal(typeof r.id,wire==="safe"?"number":"string");for(const e of r.entries)assert.equal(typeof e.id,wire==="safe"?"number":"string");}
   actual.push(...rows);if(rows.length<2)break;q={...q,after:{id:rows.at(-1).id}};
  }
  assert.deepEqual(canonical(actual),expected);
  const py=pythonRun(f,`
q=json.loads(os.environ["QUERY"])
rows=[]
for _ in range(4):
 page=binding.read_batch(client,q)
 for r in page:
  assert type(r["id"]) is (int if binding.ID_WIRE=="safe-number-v13" else str)
  assert all(type(e["id"]) is (int if binding.ID_WIRE=="safe-number-v13" else str) for e in r["entries"])
 rows.extend(page)
 if len(page)<2: break
 q={**q,"after":{"id":page[-1]["id"]}}
print(json.dumps([{**r,"id":str(r["id"]),"entries":[{**e,"id":str(e["id"])} for e in r["entries"]]} for r in rows]))
`,{token:"analyst",env:{QUERY:JSON.stringify(query)}});
  assert.deepEqual(py,expected);
  const nestedQuery={read:"Shipment",select:["id",{batch:{select:["id","mean","low","high","uniq","revenue"]}}],filter:[{field:"id",op:"in",value:[1,2,3,4].map(id)}],sort:[{field:"id"}]};
  const nestedExpected=expected.map(r=>({id:r.id,batch:{id:r.id,mean:r.mean,low:r.low,high:r.high,uniq:r.uniq,revenue:r.revenue}}));
  const nested=(await client.read(nestedQuery)).rows;
  assert.deepEqual(nested.map(r=>({...r,id:String(r.id),batch:{...r.batch,id:String(r.batch.id)}})),nestedExpected);
  const nestedPython=pythonRun(f,`
rows=binding.read_shipment(client,json.loads(os.environ["QUERY"]))
print(json.dumps([{**r,"id":str(r["id"]),"batch":{**r["batch"],"id":str(r["batch"]["id"])}} for r in rows]))
`,{token:"analyst",env:{QUERY:JSON.stringify(nestedQuery)}});
  assert.deepEqual(nestedPython,nestedExpected);

  const overflow={read:"Batch",select:["id","revenue"],filter:[{field:"id",op:"in",value:[id(5)]}]};
  const raw=(await f.post("/read",{query:overflow},{token:"analyst"})).body;
  assert.equal(raw.ok,false,JSON.stringify(raw));assert.equal(raw.code,"WIRE.OUTPUT_INVALID",JSON.stringify(raw));
  await assert.rejects(client.read(overflow),{code:"WIRE.OUTPUT_INVALID"});
  const pyOverflow=pythonRun(f,`
try:
 binding.read_batch(client,json.loads(os.environ["QUERY"]))
 print(json.dumps({"unexpected":True}))
except Exception as e:
 print(json.dumps({"code":getattr(e,"code",None)}))
`,{token:"analyst",env:{QUERY:JSON.stringify(overflow)}});
  assert.deepEqual(pyOverflow,{code:"WIRE.OUTPUT_INVALID"});
  const nestedOverflow={...nestedQuery,filter:[{field:"id",op:"in",value:[id(5)]}]};
  const nestedError=(await f.post("/read",{query:nestedOverflow},{token:"analyst"})).body;
  assert.equal(nestedError.code,"WIRE.OUTPUT_INVALID",JSON.stringify(nestedError));
  const without={...overflow,select:["id","mean","uniq"]};
  assert.deepEqual((await client.read(without)).rows,[{id:id(5),mean:"99.99",uniq:2}]);
  console.log(JSON.stringify({wire,fingerprint:f.fingerprint,expected,overflow:raw.code,unselectedOverflowIgnored:true,nestedOverflow:nestedError.code}));
 }finally{await f.stop();}
});

// Separate no-cursor ordinary query: aggregate sort/filter compares SQL numeric
// releases (not their decimal-string wire representation); output offset is bounded.
const sortDefinition=`
resource Observer { fields { id: Id } }
actor Observer
access everyone(a: Observer) = true
resource Station {
 fields { id: Id; label: Text }
 rows read when true
 aggregate mean: Decimal(4,2)? { source Reading; sourceAccess everyone(actor); groupKey station; callerFilter none; rowOutput none; release avg(amount) }
 expose read { select id,label,mean; filter mean.gte; sort mean,id; budget { rows 10; depth 1; deadline 2s; cost 1000; offset 10 } }
}
resource Reading { fields { id: Id; station: Station; amount: Decimal(4,2)? } rows read when true }
`;
const sortSeed="INSERT INTO ${S}.observer(id)VALUES(1); INSERT INTO ${S}.station(id,label)VALUES(1,'two'),(2,'ten'),(3,'positive-half'),(4,'empty'),(5,'negative'); "+
"INSERT INTO ${S}.reading(id,station_id,amount)VALUES(1,1,2.00),(2,2,10.00),(3,3,1.00),(4,3,1.01),(5,5,-3.00);";
for(const wire of ["decimal","safe"])test("ordinary derived numeric aggregate sorting/filter with offset ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition:sortDefinition,seed:sortSeed,wire,actors:{observer:1},sdkImport:sdkEntry});
 try{
  const client=await tsClient(f,"observer");
  const cases=[
   {dir:"asc",offset:0,limit:5,filter:false},
   {dir:"desc",offset:0,limit:5,filter:false},
   {dir:"asc",offset:1,limit:2,filter:false},
   {dir:"asc",offset:0,limit:5,filter:true},
   {dir:"desc",offset:1,limit:2,filter:true}
  ];
  const requests=[];
  for(const c of cases){
   const req={read:"Station",select:["id","label","mean"],sort:[{field:"mean",dir:c.dir},{field:"id",dir:"asc"}],offset:c.offset,limit:c.limit,...(c.filter?{filter:[{field:"mean",op:"gte",value:"1.01"}]}:{})};
   const direction=c.dir==="asc"?"ASC NULLS LAST":"DESC NULLS FIRST";
   const sql="SELECT COALESCE(json_agg(json_build_object('id',id::text,'label',label,'mean',mean::text) ORDER BY mean "+direction+",id),'[]'::json) FROM (SELECT * FROM (SELECT s.id,s.label,(SELECT avg(r.amount)::numeric(4,2) FROM ${S}.reading r WHERE r.station_id=s.id) mean FROM ${S}.station s) x "+(c.filter?"WHERE mean>=1.01":"")+" ORDER BY mean "+direction+",id OFFSET "+c.offset+" LIMIT "+c.limit+") p";
   const expected=JSON.parse(f.sql(sql));const rows=(await client.read(req)).rows;
   assert.deepEqual(rows.map(r=>({...r,id:String(r.id)})),expected);
   requests.push({req,expected});
  }
  const python=pythonRun(f,`
cases=json.loads(os.environ["CASES"])
print(json.dumps([[{**r,"id":str(r["id"])} for r in binding.read_station(client,c["req"])] for c in cases]))
`,{token:"observer",env:{CASES:JSON.stringify(requests)}});
  assert.deepEqual(python,requests.map(c=>c.expected));
  assert.deepEqual(requests[0].expected.map(r=>r.mean),["-3.00","1.01","2.00","10.00",null]);
  assert.deepEqual(requests[3].expected.map(r=>r.mean),["1.01","2.00","10.00"]);
  console.log(JSON.stringify({wire,fingerprint:f.fingerprint,cases:requests.map(c=>c.expected.map(r=>[r.id,r.mean]))}));
 }finally{await f.stop();}
});
