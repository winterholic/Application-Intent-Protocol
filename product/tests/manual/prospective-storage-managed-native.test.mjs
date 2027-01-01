// PRIVATE default-off candidate, not an existing required product selector.
// Requires CLI built with aip-cli/prospective-storage-scalars and disposable PG.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {createHash,randomUUID} from "node:crypto";
import {readFileSync,writeFileSync} from "node:fs";
import {join} from "node:path";
import {cleanupTemp,startFixture,run,binary} from "../../test-support/service-fixture.mjs";
import {pythonRun,tsClient,sdkEntry} from "../final-support.mjs";
const definition=`
resource Technician { fields { id: Id } }
actor Technician
resource Measurement {
 fields { id: Id; counter: Scalar.Int64; amplitude: Scalar.Float? }
 rows read when true
 expose read {
   select id,counter,amplitude
   filter counter.eq,counter.gte,counter.lt,amplitude.eq,amplitude.lt,amplitude.isNull
   sort counter,amplitude,id
   budget { rows 20; depth 1; deadline 2s; cost 1000; cursor; nullableCursor }
 }
 expose create { allow actor != null; fields counter,amplitude }
 transition revise { from true; allow actor != null; patch counter,amplitude }
 expose apply revise { target id; bulk maxRows 1 }
 transition compare { from true; allow actor != null; expect counter,amplitude; patch counter,amplitude }
 expose apply compare { target id; bulk maxRows 1 }
 transition deny { from true; allow false; patch counter }
 expose apply deny { target id; bulk maxRows 1 }
}
`;
const seed="INSERT INTO ${S}.technician(id) VALUES(1);";
const examples=[
 ["-9223372036854775808",-Number.MAX_VALUE],
 ["-9007199254740993",-0.125],
 ["-1",-Number.MIN_VALUE],
 ["0",null],
 ["1",Number.MIN_VALUE],
 ["9007199254740993",0.125],
 ["9223372036854775807",Number.MAX_VALUE],
];
const expectedBits=["ffefffffffffffff","bfc0000000000000","8000000000000001",null,"0000000000000001","3fc0000000000000","7fefffffffffffff"];
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("prospective managed stored scalars "+wire,{timeout:180000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{tech:1},sdkImport:sdkEntry});
 try{
  const client=await tsClient(f,"tech");
  const infra="aip_infra_"+createHash("sha256").update(f.schema).digest("hex").slice(0,52);
  const model=JSON.parse(run(binary,["service","catalog",f.appPath,"--canonical","--wire",wire]));
  const fields=model.model.resources.Measurement.read.fields;
  assert.equal(fields.counter.kind,"Int64");assert.equal(fields.counter.json,"string");
  assert.equal(fields.amplitude.kind,"Float");assert.equal(fields.amplitude.json,"number");
  const columns=JSON.parse(f.sql("SELECT json_agg(json_build_array(column_name,data_type,is_nullable) ORDER BY column_name) FROM information_schema.columns WHERE table_schema='${S}' AND table_name='measurement'"));
  assert.deepEqual(columns,[["amplitude","double precision","YES"],["counter","bigint","NO"],["id","bigint","NO"]]);
  const constraints=JSON.parse(f.sql("SELECT json_agg(pg_get_constraintdef(oid) ORDER BY contype,conname) FROM pg_constraint WHERE conrelid='${S}.measurement'::regclass"));
  assert.ok(constraints.some(c=>c.includes("NaN")&&c.includes("Infinity")));
  // The source-level candidate must refuse adoption before a business DB
  // connection. Explicitly target a separate unused namespace and a local
  // unserved port; this is not a real adoption workflow or adapter claim.
  const suffix=randomUUID().replaceAll("-","").slice(0,20);
  const mappingPath=join(f.dir,"candidate-adopt-mapping.json"), cfgPath=join(f.dir,"candidate-adopt.json");
  const badSource="aip_unserved_source_"+suffix,badTarget="aip_unserved_target_"+suffix;
  writeFileSync(mappingPath,JSON.stringify({schema:badSource,tables:{
   Technician:{table:"technician",columns:{id:"id"}},
   Measurement:{table:"measurement",columns:{id:"id",counter:"counter",amplitude:"amplitude"}}
  }}));
  writeFileSync(cfgPath,JSON.stringify({...JSON.parse(readFileSync(f.configPath,"utf8")),schema:badTarget,external_mapping:mappingPath}));
  const refused=run(binary,["service","adopt-external",f.appPath,"--config",cfgPath],{
   allowFail:true,cwd:f.dir,env:{AIP_TEST_DATABASE:"host=127.0.0.1 port=1 dbname=aip_test_compose user=agent"}
  });
  assert.notEqual(refused.status,0);
  const refusal=JSON.parse(refused.stdout||refused.stderr);
  assert.equal(refusal.code,"EXTERNAL_SCHEMA",JSON.stringify(refusal));
  assert.ok(JSON.stringify(refusal).includes("prospective stored scalars"),JSON.stringify(refusal));
  assert.equal(f.sql("SELECT count(*) FROM pg_namespace WHERE nspname IN ('"+badSource+"','"+badTarget+"')"),"0");
  const canon=rows=>rows.map(r=>{assert.equal(typeof r.id,wire==="safe"?"number":"string");assert.equal(typeof r.counter,"string");assert.ok(r.amplitude===null||typeof r.amplitude==="number");return {...r,id:String(r.id)};});
  const query=(sort)=>({read:"Measurement",select:["id","counter","amplitude"],sort,limit:20});
  const sqlRows=sort=>JSON.parse(f.sql("SELECT coalesce(json_agg(json_build_object('id',id::text,'counter',counter::text,'amplitude',amplitude) ORDER BY "+sort+"),'[]') FROM ${S}.measurement"));
  const state=()=>f.sql("SELECT json_build_array((SELECT json_agg(json_build_array(id::text,counter::text,encode(float8send(amplitude),'hex')) ORDER BY id) FROM ${S}.measurement),(SELECT coalesce(json_agg(key ORDER BY key),'[]') FROM ${S}.aip_idem),(SELECT count(*) FROM "+infra+".aip_audit))");
  const made=[];
  for(let i=0;i<examples.length;i++){
   const [counter,amplitude]=examples[i];
   const r=await client.bundle({atomic:[{create:"Measurement",values:{counter,amplitude}}]},{key:"create-"+i});
   assert.equal(r.ok,true,JSON.stringify(r));made.push(r.created[0].id);
  }
  const oracle=sqlRows("counter ASC,id ASC");assert.deepEqual(oracle.map(r=>[r.counter,r.amplitude]),examples);
  assert.deepEqual(JSON.parse(f.sql("SELECT json_agg(encode(float8send(amplitude),'hex') ORDER BY counter) FROM ${S}.measurement")),expectedBits);
  assert.deepEqual(canon((await client.read(query([{field:"counter"}]))).rows),oracle);
  assert.deepEqual(canon((await f.post("/read",{query:query([{field:"counter"}])},{token:"tech"})).body.rows),oracle);
  const pyRead=pythonRun(f,`
q=json.loads(os.environ["QUERY"])
rows=binding.read_measurement(client,q)
kind=int if binding.ID_WIRE=="safe-number-v13" else str
assert all(type(r["id"]) is kind and type(r["counter"]) is str for r in rows)
print(json.dumps([{**r,"id":str(r["id"])} for r in rows]))
`,{token:"tech",env:{QUERY:JSON.stringify(query([{field:"counter"}]))}});
  assert.deepEqual(pyRead,oracle);
  for(const [field,desc,sql] of [
   ["counter",false,"counter ASC,id ASC"],["counter",true,"counter DESC,id ASC"],
   ["amplitude",false,"amplitude ASC NULLS LAST,id ASC"],["amplitude",true,"amplitude DESC NULLS FIRST,id ASC"],
  ]){
   const q={...query([{field,dir:desc?"desc":"asc"}]),limit:2};
   const seen=[];let after;
   for(let pages=0;pages<10;pages++){
    const rows=(await client.read(after?{...q,after}:q)).rows;
    if(!rows.length)break;
    seen.push(...canon(rows));
    const last=rows.at(-1);after={id:last.id,[field]:last[field]};
   }
   assert.deepEqual(seen,sqlRows(sql));
  }
  const filtered={...query([{field:"counter"}]),filter:[{field:"counter",op:"gte",value:"9007199254740993"}]};
  assert.deepEqual(canon((await client.read(filtered)).rows),oracle.slice(-2));
  const nulls={...query([{field:"counter"}]),filter:[{field:"amplitude",op:"isNull",value:true}]};
  assert.deepEqual(canon((await client.read(nulls)).rows),oracle.filter(r=>r.amplitude===null));
  const before=state();
  const rawWrite=async(request,key)=>(await f.post("/apply",{request,key},{token:"tech"})).body;
  for(const [index,values] of [
   {counter:9007199254740992,amplitude:0},{counter:"9223372036854775808",amplitude:0},
   {counter:"-9223372036854775809",amplitude:0},{counter:"01",amplitude:0},
   {counter:"-0",amplitude:0},{counter:null,amplitude:0},{counter:"1",amplitude:"0.5"},
   {counter:"1",amplitude:false},{counter:"1",amplitude:[]},
  ].entries()){
   const r=await rawWrite({atomic:[{create:"Measurement",values}]},"invalid-"+index);
   assert.equal(r.ok,false,JSON.stringify(r));assert.equal(r.code,"WIRE.BAD_VALUE",JSON.stringify(r));assert.equal(state(),before);
  }
  // Physical managed candidate constraint must reject all nonfinite direct SQL
  // writes, independent of application input; test-owned DB, no production rows.
  for(const bad of ["NaN","Infinity","-Infinity"]){
   assert.throws(()=>f.sql("INSERT INTO ${S}.measurement(counter,amplitude) VALUES(1,'"+bad+"'::double precision)"));
  }
  assert.equal(state(),before);
  const update={apply:"Measurement.compare",target:{ids:[made[0]]},expect:{counter:examples[0][0],amplitude:examples[0][1]},values:{counter:"-9007199254740995",amplitude:null}};
  const settled=await client.apply(update,{key:"cas"});assert.equal(settled.ok,true,JSON.stringify(settled));
  const afterCas=state();const replay=await client.apply(update,{key:"cas"});assert.equal(replay.ok,true);assert.equal(replay.replayed,true);assert.deepEqual(replay.changed,settled.changed);assert.equal(state(),afterCas);
  const stale=await client.apply(update,{key:"stale"});assert.equal(stale.ok,false);assert.equal(state(),afterCas);
  const denied=await client.apply({apply:"Measurement.deny",target:{ids:[made[0]]},values:{counter:"1"}},{key:"deny"});
  assert.equal(denied.ok,false);assert.equal(denied.code,"WIRE.FORBIDDEN");assert.equal(state(),afterCas);
  const py=pythonRun(f,`
v=binding.create_measurement(client,{"counter":"9223372036854775806","amplitude":0.25},key="py-create")
assert v["ok"]
created=v["created"][0]["id"]
r=binding.apply_measurement_revise(client,{"ids":[created]}, {"counter":"-9223372036854775807","amplitude":None},key="py-revise")
assert r["ok"]
print(json.dumps({"id":str(created),"pending":client.pending()}))
`,{token:"tech"});
  assert.deepEqual(py.pending,[]);
  assert.equal(f.sql("SELECT counter::text FROM ${S}.measurement WHERE id="+BigInt(py.id).toString()),"-9223372036854775807");
  assert.equal(f.sql("SELECT amplitude IS NULL FROM ${S}.measurement WHERE id="+BigInt(py.id).toString()),"t");
  const beforeBundle=state();
  const late=await rawWrite({atomic:[
   {create:"Measurement",values:{counter:"123",amplitude:0.5}},
   {apply:"Measurement.deny",target:{ids:[made[1]]},values:{counter:"42"}},
  ]},"late-bundle");
  assert.equal(late.ok,false);assert.equal(late.code,"WIRE.FORBIDDEN");assert.equal(state(),beforeBundle);
  const auditStrings=f.sql("SELECT count(*) FROM "+infra+".aip_audit WHERE (after ? 'counter') AND jsonb_typeof(after->'counter') <> 'string'");
  assert.equal(auditStrings,"0");
  // Raw numeric -0.0 (not JSON.stringify(-0), which erases the sign).
  // Record actual transport/storage behavior rather than choosing a public
  // signed-zero policy. Both signs are finite numeric zero.
  const zeroResponse=await fetch(f.base+"/apply",{method:"POST",headers:{
   authorization:"Bearer "+f.tokens.tech,"content-type":"application/json","x-aip-contract":f.fingerprint
  },body:'{"request":{"atomic":[{"create":"Measurement","values":{"counter":"7","amplitude":-0.0}}]},"key":"raw-zero"}'});
  const zero=await zeroResponse.json();assert.equal(zero.ok,true,JSON.stringify(zero));
  const zeroBits=f.sql("SELECT encode(float8send(amplitude),'hex') FROM ${S}.measurement WHERE counter=7");
  assert.ok(["0000000000000000","8000000000000000"].includes(zeroBits));
  const zq={...query([{field:"counter"}]),filter:[{field:"counter",op:"eq",value:"7"}]};
  const zeroValue=(await client.read(zq)).rows[0].amplitude;
  assert.ok(zeroValue===0);
  const beforeRestart=state();
  await f.restart();
  const restarted=await tsClient(f,"tech");
  const again=await restarted.apply(update,{key:"cas"});assert.equal(again.ok,true);assert.equal(again.replayed,true);assert.deepEqual(again.changed,settled.changed);
  assert.equal(state(),beforeRestart);
  console.log(JSON.stringify({wire,columns,constraints,expectedBits,oracle,final:JSON.parse(state()),zeroBits,tsNegativeZero:Object.is(zeroValue,-0),candidateOnly:true}));
 }finally{await f.stop();}
});
