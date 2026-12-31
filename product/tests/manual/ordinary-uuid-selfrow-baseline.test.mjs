// Existing ordinary sameScope/selfRow equipment duty handoff. Baseline probe;
// all rows, principals and schemas are fixture-owned, no external accounts.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {cleanupTemp,startFixture} from "../../test-support/service-fixture.mjs";
import {pythonRun,tsClient,sdkEntry} from "../final-support.mjs";
const a="10000000-0000-4000-8000-000000000001",b="10000000-0000-4000-8000-000000000002";
const definition=kind=>`
resource Technician { fields { id: ${kind==="uuid"?"Uuid":"Id"} } rows read when true }
actor Technician
resource Bench { fields { id: Id; label: Text } rows read when true }
resource Duty {
 fields { id: Id; staff: Technician; bench: Bench; active: Bool }
 rows read when true
 unique staff,bench
 transition take { allow true; from active = false; to active = true }
 transition release { allow staff = actor; from active = true; to active = false }
 expose apply take { target id; bulk maxRows 3 }
 expose apply release { target id; bulk maxRows 3 }
 expose compose { bulk maxRows 3; sameScope bench; transitions take,release; selfRow staff by bench }
 expose read { select id,staff,bench,active; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
`;
after(cleanupTemp);
for(const kind of ["bigint","uuid"])for(const wire of ["decimal","safe"])test("ordinary authorized duty selfRow baseline "+kind+" "+wire,{timeout:120000},async()=>{
 const first=kind==="uuid"?a:1,second=kind==="uuid"?b:2;
 const key=x=>typeof x==="string"?"'"+x+"'":String(x);
 const seed="INSERT INTO ${S}.technician(id) VALUES("+key(first)+"),("+key(second)+"); INSERT INTO ${S}.bench(id,label) VALUES(1,'north'),(2,'south'),(3,'east'),(4,'west'); INSERT INTO ${S}.duty(id,staff_id,bench_id,active) VALUES "+
 [1,2,3].flatMap(n=>["("+String(n*10+1)+","+key(first)+","+n+",true)","("+String(n*10+2)+","+key(second)+","+n+",false)"]).concat(["(42,"+key(second)+",4,false)"]).join(",")+";";
 const f=await startFixture({definition:definition(kind),seed,wire,actors:{operator:first},sdkImport:sdkEntry});
 try{
  const client=await tsClient(f,"operator");
  const id=n=>wire==="safe"?n:String(n);
  const query={read:"Duty",select:["id","staff","bench","active"],sort:[{field:"id"}]};
  const canon=rows=>rows.map(r=>[String(r.id),String(r.staff),String(r.bench),r.active]);
  const snapshot=()=>JSON.parse(f.sql("SELECT json_build_object('rows',(SELECT json_agg(json_build_array(id::text,staff_id::text,bench_id::text,active) ORDER BY id) FROM ${S}.duty),'journal',(SELECT COALESCE(json_agg(key ORDER BY key),'[]'::json) FROM ${S}.aip_idem))"));
  const session=await client.session();assert.equal(String(session.actorId),String(first));
  const initial=snapshot();assert.deepEqual(canon((await client.read(query)).rows),initial.rows);
  const req=n=>({compose:"Duty",targets:{ids:[id(n*10+2)]},steps:[{transition:"take"},{transition:"release",on:"self"}]});
  const expected=structuredClone(initial),observed=[];
  for(const [n,transport] of [[1,"raw"],[2,"typescript"],[3,"python"]]){
   const request=req(n),requestKey="handoff-"+transport;
   let result;
   if(transport==="raw"){const r=await f.post("/apply",{key:requestKey,request},{token:"operator"});result=r.body;}
   else if(transport==="typescript"){try{result=await client.compose(request,{key:requestKey});}catch(e){result={ok:false,code:e.code};}}
   else result=pythonRun(f,`
from aip_sdk import AipError
q=json.loads(os.environ["REQUEST"])
try: r=client.compose(q["compose"],q["targets"]["ids"],q["steps"],key=os.environ["KEY"])
except AipError as e: r={"ok":False,"code":e.code}
print(json.dumps(r))
`,{token:"operator",env:{REQUEST:JSON.stringify(request),KEY:requestKey}});
   if(result.ok){
    expected.rows.find(r=>r[0]===String(n*10+1))[3]=false;
    expected.rows.find(r=>r[0]===String(n*10+2))[3]=true;
    expected.journal.push(requestKey);
    expected.journal.sort();
   }else assert.equal(typeof result.code,"string",JSON.stringify(result));
   assert.deepEqual(snapshot(),expected,"only settled ordinary handoffs may mutate SQL and idempotency journal");
   observed.push({transport,result:result.ok?{ok:true,applied:result.applied}:{ok:false,code:result.code}});
  }
  if(kind==="bigint")assert.ok(observed.every(x=>x.result.ok),JSON.stringify(observed));
  const missing=await f.post("/apply",{key:"missing-own-duty",request:req(4)},{token:"operator"});
  assert.equal(missing.body.ok,false);assert.deepEqual(snapshot(),expected);
  if(kind==="bigint")assert.equal(missing.body.code,"WIRE.MISSING_TARGET");
  const latest=await tsClient(f,"operator");assert.deepEqual(canon((await latest.read(query)).rows),expected.rows);
  console.log(JSON.stringify({kind,wire,actor:String(session.actorId),observed,missing:missing.body.code,sql:expected}));
 }finally{await f.stop();}
});
