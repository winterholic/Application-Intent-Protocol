// Exact bounded PostgreSQL numeric adoption: no inferred precision/scale,
// no source DDL, existing nullable/default handling, and exact SDK strings.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {createHash,randomUUID} from "node:crypto";
import {readFileSync,writeFileSync} from "node:fs";
import {join} from "node:path";
import {spawn} from "node:child_process";
import {once} from "node:events";
import {cleanupTemp,startFixture,psql,run,binary,root} from "../test-support/service-fixture.mjs";
import {requireTestDatabase} from "../test-support/postgres-guard.mjs";
import {pythonRun,tsClient,sdkEntry} from "./final-support.mjs";
const definition=`
resource Operator { fields { id: Id } }
actor Operator
resource Gauge {
 fields { id: Id; value: Decimal(6,2); memo: Decimal(6,2)? default database; threshold: Decimal(6,2) default database; whole: Decimal(38,0); fraction: Decimal(38,38) }
 rows read when true
 expose create { allow true; fields value,memo,threshold,whole,fraction }
 expose read { select id,value,memo,threshold,whole,fraction; sort id; budget { rows 12; depth 1; deadline 2s; cost 1000 } }
}
`;
const db=requireTestDatabase().raw;
const unique=()=>randomUUID().replaceAll("-","").slice(0,20);
const allDigits="9".repeat(38),fraction="0."+"9".repeat(38);
after(cleanupTemp);
function failedJson(r){assert.notEqual(r.status,0);return JSON.parse(r.stderr.trim()||r.stdout.trim());}
async function launch(app,config,fp){
 const child=spawn(binary,["service","serve",app,"--config",config],{cwd:root,env:{...process.env,AIP_TEST_DATABASE:db},stdio:["ignore","pipe","pipe"]});
 let out="",err="";
 child.stdout.setEncoding("utf8");child.stderr.setEncoding("utf8");
 child.stderr.on("data",c=>err+=c);
 const stop=async()=>{if(child.exitCode===null&&child.signalCode===null){const ended=once(child,"exit");child.kill("SIGTERM");await ended;}};
 try{
  const event=await new Promise((resolve,reject)=>{
   const t=setTimeout(()=>reject(Error("service start timeout "+err)),20000);
   child.stdout.on("data",c=>{out+=c;const n=out.indexOf("\n");if(n>=0){clearTimeout(t);try{resolve(JSON.parse(out.slice(0,n)));}catch(e){reject(e);}}});
   child.once("error",e=>{clearTimeout(t);reject(e);});
   child.once("exit",code=>{clearTimeout(t);reject(Error("service exit "+code+" "+err));});
  });
  assert.equal(event.ok,true);assert.equal(event.event,"listening");assert.equal(event.fingerprint,fp);
  return {base:"http://"+event.address,stop};
 }catch(e){await stop();throw e;}
}
for(const wire of ["decimal","safe"])test("exact adopted numeric typmods, null and valid database defaults ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition:"resource Operator { fields { id: Id } }\nactor Operator",seed:"INSERT INTO ${S}.operator(id) VALUES(1)",wire,actors:{operator:1},serve:false,sdkImport:sdkEntry});
 const suffix=unique(),src="aip_src_"+suffix,schema="aip_deploy_"+suffix,infra="aip_infra_"+createHash("sha256").update(schema).digest("hex").slice(0,52);
 const app=join(f.dir,"gauge.aip"),config=join(f.dir,"adopt.json"),mapping=join(f.dir,"mapping.json"),draft=join(f.dir,"draft.aip");
 const settings={...JSON.parse(readFileSync(f.configPath,"utf8")),schema};
 const api=(...args)=>JSON.parse(run(binary,["service",...args],{cwd:f.dir}));
 const fail=(...args)=>failedJson(run(binary,["service",...args],{cwd:f.dir,allowFail:true}));
 const namespaceCount=()=>psql("SELECT count(*) FROM pg_namespace WHERE nspname IN ('"+schema+"','"+infra+"')");
 let sourceOwned=false,attempted=false,server;
 try{
  assert.equal(psql("SELECT count(*) FROM pg_namespace WHERE nspname IN ('"+src+"','"+schema+"','"+infra+"')"),"0");
  psql("BEGIN; CREATE SCHEMA "+src+"; CREATE TABLE "+src+".operator(id bigint PRIMARY KEY); CREATE TABLE "+src+".gauge(id bigserial PRIMARY KEY,value numeric(6,2) NOT NULL,memo numeric(6,2) DEFAULT 0.75,threshold numeric(6,2) NOT NULL DEFAULT 1.25,whole numeric(38,0) NOT NULL,fraction numeric(38,38) NOT NULL); INSERT INTO "+src+".operator VALUES(1); INSERT INTO "+src+".gauge(value,whole,fraction) VALUES(-9999.99,"+allDigits+","+fraction+"); COMMIT;");
  sourceOwned=true;
  const structure=()=>JSON.parse(psql("SELECT json_agg(json_build_array(column_name,data_type,numeric_precision,numeric_scale,is_nullable,column_default) ORDER BY ordinal_position) FROM information_schema.columns WHERE table_schema='"+src+"' AND table_name='gauge'"));
  const initialStructure=structure();
  writeFileSync(app,definition);writeFileSync(config,JSON.stringify(settings));
  const discovered=api("introspect","--config",config,"--source-schema",src,"--out",draft,"--mapping-out",mapping);
  assert.equal(discovered.ok,true);
  const text=readFileSync(draft,"utf8");
  for(const expected of ["value: Decimal(6,2);","memo: Decimal(6,2)? default database;","threshold: Decimal(6,2) default database;","whole: Decimal(38,0);","fraction: Decimal(38,38);"])assert.ok(text.includes(expected),text);
  assert.equal(api("check",draft).ok,true);
  writeFileSync(config,JSON.stringify({...settings,external_mapping:mapping}));
  // Negative declarations are valid AIP types but do not match the existing
  // physical domain. A plan is read-only and creates no deployment schema.
  for(const [replacement,message] of [
   ["value: Decimal(7,2)","타입·nullable 불일치"],
   ["value: Decimal(5,2)","타입·nullable 불일치"],
   ["value: Decimal(6,3)","타입·nullable 불일치"],
   ["value: Decimal(6,1)","타입·nullable 불일치"],
   ["value: Decimal(6,2)?","타입·nullable 불일치"],
   ["value: Decimal(6,2) default database","default database 선언에 실제 DB default가 없음"]
  ]){
   const path=join(f.dir,"mismatch.aip");writeFileSync(path,definition.replace("value: Decimal(6,2)",replacement));
   assert.equal(api("check",path).ok,true);
   const rejected=fail("adopt-external",path,"--config",config);
   assert.equal(rejected.code,"EXTERNAL_SCHEMA",JSON.stringify(rejected));assert.ok(JSON.stringify(rejected).includes(message),JSON.stringify(rejected));assert.equal(namespaceCount(),"0");
  }
  // These PG typmods cannot describe an existing canonical bounded Decimal.
  // They are real empty tables, not synthetic corrupted business rows.
  for(const physical of ["numeric","numeric(6,-2)","numeric(2,3)","numeric(39,2)"]){
   const bad="aip_src_"+unique();assert.equal(psql("SELECT count(*) FROM pg_namespace WHERE nspname='"+bad+"'"),"0");
   psql("BEGIN; CREATE SCHEMA "+bad+"; CREATE TABLE "+bad+".measurement(id bigint PRIMARY KEY,value "+physical+"); COMMIT;");
   try{
    const rejected=fail("introspect","--config",config,"--source-schema",bad,"--out",join(f.dir,"unsupported.aip"),"--mapping-out",join(f.dir,"unsupported.json"));
    assert.equal(rejected.code,"EXTERNAL_SCHEMA",JSON.stringify(rejected));assert.ok(JSON.stringify(rejected).includes(physical),JSON.stringify(rejected));assert.equal(namespaceCount(),"0");
   }finally{psql("DROP SCHEMA "+bad+" CASCADE");}
  }
  const plan=api("adopt-external",app,"--config",config);assert.deepEqual(plan.businessDDL,[]);assert.equal(namespaceCount(),"0");
  attempted=true;assert.equal(api("adopt-external",app,"--config",config,"--apply",plan.digest).ok,true);
  assert.equal(api("provision","--config",config).ok,true);
  assert.equal(api("principal","--config",config,"bind","--subject","operator","--actor","1").ok,true);
  assert.deepEqual(structure(),initialStructure);
  const fp=api("gen",app,"--wire",wire,"--out",join(f.dir,"binding.ts"),"--sdk-import",sdkEntry).fingerprint;
  assert.equal(api("gen",app,"--wire",wire,"--lang","python","--out",join(f.dir,"binding.py")).fingerprint,fp);
  server=await launch(app,config,fp);
  const env={dir:f.dir,tokens:f.tokens,base:server.base},client=await tsClient(env,"operator");
  const initial=JSON.parse(psql("SELECT json_agg(json_build_array(id,value::text,memo::text,threshold::text,whole::text,fraction::text) ORDER BY id) FROM "+src+".gauge"));
  assert.deepEqual(initial,[[1,"-9999.99","0.75","1.25",allDigits,fraction]]);
  const values={value:"0.00",whole:allDigits,fraction};
  const created=await client.bundle({atomic:[{create:"Gauge",values}]},{key:"default-decimal"});
  assert.equal(created.ok,true,JSON.stringify(created));
  const py=pythonRun(env,`
values=json.loads(os.environ["VALUES"])
r=binding.create_gauge(client,{**values,"value":"1.23","memo":None,"threshold":"0.00"},key="explicit-decimal")
rows=binding.read_gauge(client,{"read":"Gauge","select":["id","value","memo","threshold","whole","fraction"],"sort":[{"field":"id"}]})
print(json.dumps({"result":r,"rows":rows}))
`,{token:"operator",env:{VALUES:JSON.stringify(values)}});
  assert.equal(py.result.ok,true,JSON.stringify(py));
  const state=JSON.parse(psql("SELECT json_agg(json_build_array(id,value::text,memo::text,threshold::text,whole::text,fraction::text) ORDER BY id) FROM "+src+".gauge"));
  assert.deepEqual(state,[...initial,[2,"0.00","0.75","1.25",allDigits,fraction],[3,"1.23",null,"0.00",allDigits,fraction]]);
  const canonical=rows=>rows.map(r=>[Number(r.id),r.value,r.memo,r.threshold,r.whole,r.fraction]);
  assert.deepEqual(canonical(py.rows),state);
  const query={read:"Gauge",select:["id","value","memo","threshold","whole","fraction"],sort:[{field:"id"}]};
  assert.deepEqual(canonical((await client.read(query)).rows),state);
  assert.deepEqual(structure(),initialStructure);
  console.log(JSON.stringify({wire,fingerprint:fp,structureDigest:discovered.structureDigest,baselineBusinessDDL:plan.businessDDL,state,mismatchCases:6,unsupportedTypmods:4}));
 }finally{
  try{await server?.stop();if(attempted)psql("DROP SCHEMA IF EXISTS "+schema+" CASCADE; DROP SCHEMA IF EXISTS "+infra+" CASCADE");if(sourceOwned)psql("DROP SCHEMA "+src+" CASCADE");}finally{await f.stop();}
 }
});
