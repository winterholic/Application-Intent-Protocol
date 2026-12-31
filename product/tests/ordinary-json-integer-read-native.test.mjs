// Actual managed PostgreSQL/SDK opt-in integer refusal, preserving default opaque Json.
import assert from "node:assert/strict";
import {join} from "node:path";
import {after,test} from "node:test";
import {cleanupTemp,startFixture} from "../test-support/service-fixture.mjs";
import {pythonRun,tsClient,sdkEntry} from "./final-support.mjs";
const definition=`
resource Operator { fields { id: Id } }
actor Operator
resource Reading {
 fields { id: Id; label: Text; payload: Json }
 rows read when true
 expose create { allow true; fields label,payload }
 expose read { select id,label,payload; filter payload.eq; sort id; budget { rows 10; depth 1; deadline 2s; cost 1000 } }
}
`;
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("opaque Json explicit typed read integer guard ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition,seed:"INSERT INTO ${S}.operator(id) VALUES(1);",wire,actors:{operator:1},sdkImport:sdkEntry});
 try{
  const q={read:"Reading",select:["id","label","payload"],sort:[{field:"id"}]};
  const py=pythonRun(f,`
big={"safe":9007199254740991,"exact":9007199254740992,"unsafe":9007199254740993,"negative":-9007199254740993,"nested":[{"count":9007199254740993}],"asText":"9007199254740993","small":17}
safe={"safe":9007199254740991,"small":17,"asText":"9007199254740993"}
for label,payload in [("large",big),("safe",safe)]:
 result=binding.create_reading(client,{"label":label,"payload":payload},key="create-"+label)
 assert result["ok"],result
q=json.loads(os.environ["QUERY"])
read=binding.read_reading(client,q)
def exact(value):
 if type(value) is int: return str(value)
 if type(value) is list: return [exact(v) for v in value]
 if type(value) is dict: return {k:exact(v) for k,v in value.items()}
 return value
assert type(read[0]["payload"]["unsafe"]) is int
assert read[0]["payload"]["unsafe"]==9007199254740993
matched=[binding.read_reading(client,{**q,"filter":[{"field":"payload","op":"eq","value":p}]})[0]["label"] for p in [big,safe]]
print(json.dumps({"rows":[{"label":r["label"],"payload":exact(r["payload"])} for r in read],"matched":matched}))
`,{token:"operator",env:{QUERY:JSON.stringify(q)}});
  const stored=JSON.parse(f.sql("SELECT json_agg(json_build_object('label',label,'safe',payload->>'safe','exact',payload->>'exact','unsafe',payload->>'unsafe','negative',payload->>'negative','nested',(payload#>>'{nested,0,count}'),'asText',payload->>'asText') ORDER BY id) FROM ${S}.reading"));
  assert.deepEqual(stored,[
   {label:"large",safe:"9007199254740991",exact:"9007199254740992",unsafe:"9007199254740993",negative:"-9007199254740993",nested:"9007199254740993",asText:"9007199254740993"},
   {label:"safe",safe:"9007199254740991",exact:null,unsafe:null,negative:null,nested:null,asText:"9007199254740993"}
  ]);
  assert.equal(py.rows[0].payload.unsafe,stored[0].unsafe);assert.equal(py.rows[0].payload.negative,stored[0].negative);assert.equal(py.rows[0].payload.nested[0].count,stored[0].nested);assert.deepEqual(py.matched,["large","safe"]);
  const response=await fetch(f.base+"/read",{method:"POST",headers:{"content-type":"application/json",authorization:"Bearer "+f.tokens.operator,"x-aip-contract":f.fingerprint},body:JSON.stringify({query:q})});
  assert.equal(response.ok,true);const raw=await response.text();
  // The wire itself still carries exact numeric lexical values.
  assert.match(raw,/"unsafe"\s*:\s*9007199254740993/);assert.match(raw,/"negative"\s*:\s*-9007199254740993/);assert.match(raw,/"count"\s*:\s*9007199254740993/);
  const client=await tsClient(f,"operator"),rows=(await client.read(q)).rows;
  const large=rows.find(r=>r.label==="large").payload,safe=rows.find(r=>r.label==="safe").payload;
  assert.equal(String(large.safe),stored[0].safe);assert.equal(String(large.exact),stored[0].exact);
  assert.equal(String(large.unsafe),"9007199254740992");assert.equal(String(large.negative),"-9007199254740992");
  assert.equal(String(large.nested[0].count),"9007199254740992");assert.equal(large.asText,stored[0].asText);assert.equal(String(safe.safe),stored[1].safe);
  const match=async payload=>(await client.read({...q,filter:[{field:"payload",op:"eq",value:payload}]})).rows.map(r=>r.label);
  assert.deepEqual(await match(large),[],"legitimate returned Json cannot be used as its own equality filter");
  assert.deepEqual(await match(safe),["safe"]);
  const binding=(await import(`file://${join(f.dir,"binding.ts")}?${Math.random()}`)).contract;
  const {connect}=await import(`file://${sdkEntry}`);
  const strict=connect(f.base,f.tokens.operator,binding,undefined,{rejectUnsafeJsonIntegers:true});
  await assert.rejects(strict.read(q),{code:"CLIENT.PROTOCOL_ERROR"});
  assert.equal(strict.cache.size(),0);
  const safeQ={...q,filter:[{field:"payload",op:"eq",value:safe}]};
  assert.deepEqual((await strict.read(safeQ)).rows.map(r=>r.label),["safe"]);
  const narrow={...q,select:["id","label"]};
  assert.deepEqual((await strict.read(narrow)).rows.map(r=>r.label),["large","safe"]);
  await assert.rejects(strict.read(q),{code:"CLIENT.PROTOCOL_ERROR"});
  assert.equal(strict.cache.size(),2);
  assert.equal(f.sql("SELECT count(*) FROM ${S}.aip_idem"),"2");
  console.log(JSON.stringify({wire,stored,pythonExact:py.rows,typescript:{unsafe:String(large.unsafe),negative:String(large.negative),nested:String(large.nested[0].count),safe:String(large.safe),asText:large.asText},wireExact:true,typescriptReturnedValueEquality:[],typescriptSafeControlEquality:["safe"],pythonEquality:py.matched}));
 }finally{await f.stop();}
});
