// Existing ordinary sameScope/selfRow equipment duty handoff. Native regression;
// all rows, principals and schemas are fixture-owned, no external accounts.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {createHash} from "node:crypto";
import {cleanupTemp,startFixture} from "../test-support/service-fixture.mjs";
import {pythonRun,tsClient,sdkEntry} from "./final-support.mjs";
const a="10000000-0000-4000-8000-000000000001",b="10000000-0000-4000-8000-000000000002",c="10000000-0000-4000-8000-000000000003";
const definition=kind=>`
resource Technician { fields { id: ${kind==="uuid"?"Uuid":"Id"} } rows read when true }
actor Technician
resource Bench { fields { id: Id; label: Text } rows read when true }
resource Duty {
 fields { id: Id; staff: Technician; bench: Bench; active: Bool; releasable: Bool }
 rows read when true
 unique staff,bench
 transition take { allow true; from active = false; to active = true }
 transition release { allow staff = actor and releasable = true; from active = true; to active = false }
 expose apply take { target id; bulk maxRows 3 }
 expose apply release { target id; bulk maxRows 3 }
 expose compose { bulk maxRows 3; sameScope bench; transitions take,release; selfRow staff by bench }
 expose read { select id,staff,bench,active,releasable; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
`;
after(cleanupTemp);
for(const kind of ["bigint","uuid"])for(const wire of ["decimal","safe"])test("ordinary authorized duty selfRow "+kind+" "+wire,{timeout:120000},async()=>{
 const first=kind==="uuid"?a:1,second=kind==="uuid"?b:2,third=kind==="uuid"?c:3;
 const key=x=>typeof x==="string"?"'"+x+"'":String(x);
 const seed="INSERT INTO ${S}.technician(id) VALUES("+key(first)+"),("+key(second)+"),("+key(third)+"); INSERT INTO ${S}.bench(id,label) VALUES(1,'north'),(2,'south'),(3,'east'),(4,'west'),(5,'spare-a'),(6,'spare-b'),(7,'calibrating'); INSERT INTO ${S}.duty(id,staff_id,bench_id,active,releasable) VALUES "+
 [1,2,3,5,6,7].flatMap(n=>["("+String(n*10+1)+","+key(first)+","+n+",true,"+(n!==7)+")","("+String(n*10+2)+","+key(second)+","+n+",false,true)"]).concat(["(42,"+key(second)+",4,false,true)"]).join(",")+";";
 const f=await startFixture({definition:definition(kind),seed,wire,actors:{operator:first,recipient:second,other:third},unboundSubjects:["unbound"],sdkImport:sdkEntry});
 try{
  const client=await tsClient(f,"operator");
  const id=n=>wire==="safe"?n:String(n);
  const query={read:"Duty",select:["id","staff","bench","active","releasable"],sort:[{field:"id"}]};
  const canon=rows=>rows.map(r=>[String(r.id),String(r.staff),String(r.bench),r.active,r.releasable]);
  const infra="aip_infra_"+createHash("sha256").update(f.schema).digest("hex").slice(0,52);
  const snapshot=()=>JSON.parse(f.sql("SELECT json_build_object('rows',(SELECT json_agg(json_build_array(id::text,staff_id::text,bench_id::text,active,releasable) ORDER BY id) FROM ${S}.duty),'journal',(SELECT COALESCE(json_agg(key ORDER BY key),'[]'::json) FROM ${S}.aip_idem),'audit',(SELECT count(*) FROM "+infra+".aip_audit))"));
  const session=await client.session();assert.equal(String(session.actorId),String(first));
  const initial=snapshot();assert.equal(initial.audit,0);assert.deepEqual(canon((await client.read(query)).rows),initial.rows);
  const compose=ns=>({compose:"Duty",targets:{ids:ns.map(id)},steps:[{transition:"take"},{transition:"release",on:"self"}]});
  const req=n=>compose([n*10+2]);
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
   assert.equal(result.ok,true,JSON.stringify(result));
   assert.deepEqual(result.applied,[{changed:[id(n*10+2)],unchanged:[]},{changed:[id(n*10+1)],unchanged:[]}]);
   expected.rows.find(r=>r[0]===String(n*10+1))[3]=false;
   expected.rows.find(r=>r[0]===String(n*10+2))[3]=true;
   expected.journal.push(requestKey);expected.journal.sort();expected.audit+=2;
   assert.deepEqual(snapshot(),expected,"exact ordinary handoff and idempotency/audit receipt");
   const replay=await client.compose(request,{key:requestKey});assert.equal(replay.ok,true);assert.equal(replay.replayed,true);assert.deepEqual(replay.applied,result.applied);
   assert.deepEqual(snapshot(),expected);
   observed.push({transport,applied:result.applied,replayed:true});
  }
  for(const [label,request,token,code] of [
   ["missing-own-duty",req(4),"operator","WIRE.MISSING_TARGET"],
   ["different-actor-missing-own-duty",req(4),"other","WIRE.MISSING_TARGET"],
   ["unbound",req(4),"unbound","WIRE.UNAUTHENTICATED"],
   ["mixed-scope",compose([52,62]),"operator","WIRE.NOT_SAME_SCOPE"],
   ["late-business-deny",req(7),"operator","WIRE.FORBIDDEN"],
  ]){
   const fail=await f.post("/apply",{key:label,request},{token});
   assert.equal(fail.body.ok,false,JSON.stringify(fail.body));assert.equal(fail.body.code,code,JSON.stringify(fail.body));
   assert.deepEqual(snapshot(),expected,"late failure rolls back all exact row, audit and idempotency work");
  }
  const missing=await client.compose(req(4),{key:"missing-sdk"});assert.equal(missing.ok,false);assert.equal(missing.code,"WIRE.MISSING_TARGET");
  const pyMissing=pythonRun(f,`
q=json.loads(os.environ["REQUEST"])
print(json.dumps(client.compose(q["compose"],q["targets"]["ids"],q["steps"],key="missing-python")))
`,{token:"operator",env:{REQUEST:JSON.stringify(req(4))}});
  assert.equal(pyMissing.ok,false);assert.equal(pyMissing.code,"WIRE.MISSING_TARGET");assert.deepEqual(snapshot(),expected);
  // A second legitimate actor reverses the first handoff; still only the
  // caller's own row in that bench may be released.
  const recipient=await tsClient(f,"recipient");assert.equal(String((await recipient.session()).actorId),String(second));
  const reverse=await recipient.compose(compose([11]),{key:"reverse"});assert.equal(reverse.ok,true,JSON.stringify(reverse));assert.deepEqual(reverse.applied,[{changed:[id(11)],unchanged:[]},{changed:[id(12)],unchanged:[]}]);
  expected.rows.find(r=>r[0]==="11")[3]=true;expected.rows.find(r=>r[0]==="12")[3]=false;expected.journal.push("reverse");expected.journal.sort();expected.audit+=2;
  assert.deepEqual(snapshot(),expected);
  await f.restart();
  const replay=pythonRun(f,`
q=json.loads(os.environ["REQUEST"])
print(json.dumps(client.compose(q["compose"],q["targets"]["ids"],q["steps"],key="handoff-python")))
`,{token:"operator",env:{REQUEST:JSON.stringify(req(3))}});
  assert.equal(replay.ok,true);assert.equal(replay.replayed,true);assert.deepEqual(replay.applied,observed[2].applied);assert.deepEqual(snapshot(),expected);
  const latest=await tsClient(f,"operator");assert.deepEqual(canon((await latest.read(query)).rows),expected.rows);
  console.log(JSON.stringify({kind,wire,actor:String(session.actorId),observed,missing:missing.code,sql:expected}));
 }finally{await f.stop();}
});
