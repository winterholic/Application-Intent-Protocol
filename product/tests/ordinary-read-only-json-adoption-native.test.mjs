// Ordinary read-only opaque Json on the same managed and adopted PostgreSQL
// schema. Not typed Record/List storage and no Json write authority.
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
resource Observation {
 fields { id: Id; label: Text; metadata: Json; annotation: Json? }
 rows read when true
 transition relabel { from true; allow true; patch label }
 expose apply relabel { target id; bulk maxRows 1 }
 expose read { select id,label,metadata,annotation; filter metadata.eq,annotation.isNull; sort id; budget { rows 12; depth 1; deadline 2s; cost 1000 } }
}
`;
const seed="INSERT INTO ${S}.operator(id) VALUES(1); INSERT INTO ${S}.observation(id,label,metadata,annotation) VALUES "+
"(1,'north','{\"quality\":true,\"values\":[1,2,null],\"tags\":[\"snow\",\"얼음\"]}',NULL),"+
"(2,'east','{\"tags\":[\"snow\",\"얼음\"],\"values\":[1,2,null],\"quality\":true}','{\"remark\":\"reviewed\"}'),"+
"(3,'south','[1,\"ice\",false]','[\"manual\"]'),(4,'west','true',NULL),(5,'station','\"clear\"',NULL);";
const db=requireTestDatabase().raw;
const infraName=s=>"aip_infra_"+createHash("sha256").update(s).digest("hex").slice(0,52);
after(cleanupTemp);
async function launch(app,config,fingerprint){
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
  assert.equal(event.ok,true,JSON.stringify(event));assert.equal(event.event,"listening");assert.equal(event.fingerprint,fingerprint);
  return {base:"http://"+event.address,stop};
 }catch(e){await stop();throw e;}
}
async function adopt(f){
 const suffix=randomUUID().replaceAll("-","").slice(0,20);
 const src="aip_src_"+suffix,schema="aip_deploy_"+suffix,infra=infraName(schema);
 const config=join(f.dir,"adopt.json"),mapping=join(f.dir,"mapping.json");
 const settings={...JSON.parse(readFileSync(f.configPath,"utf8")),schema};
 assert.equal(psql("SELECT count(*) FROM pg_namespace WHERE nspname IN ('"+src+"','"+schema+"','"+infra+"')"),"0");
 let created=false,attempted=false,primary,peer;
 const cleanup=async()=>{await peer?.stop();await primary?.stop();if(attempted)psql("DROP SCHEMA IF EXISTS "+schema+" CASCADE; DROP SCHEMA IF EXISTS "+infra+" CASCADE");if(created)psql("DROP SCHEMA "+src+" CASCADE");};
 const structure=()=>JSON.parse(psql("SELECT json_build_object('columns',(SELECT json_agg(json_build_array(table_name,column_name,data_type,is_nullable,column_default) ORDER BY table_name,column_name) FROM information_schema.columns WHERE table_schema='"+src+"'),'constraints',(SELECT json_agg(pg_get_constraintdef(c.oid) ORDER BY r.relname,c.conname) FROM pg_constraint c JOIN pg_class r ON r.oid=c.conrelid JOIN pg_namespace n ON n.oid=r.relnamespace WHERE n.nspname='"+src+"'))"));
 try{
  psql("BEGIN; CREATE SCHEMA "+src+"; CREATE TABLE "+src+".operator(id bigint PRIMARY KEY); CREATE TABLE "+src+".observation(id bigint PRIMARY KEY,label text NOT NULL,metadata jsonb NOT NULL,annotation jsonb); "+seed.replaceAll("${S}",src)+" COMMIT;");
  created=true;
  const baseline=structure();
  writeFileSync(config,JSON.stringify(settings));
  const aip=(...args)=>JSON.parse(run(binary,["service",...args],{cwd:f.dir}));
  const introspection=aip("introspect","--config",config,"--source-schema",src,"--out",join(f.dir,"adopt-draft.aip"),"--mapping-out",mapping);
  assert.equal(introspection.ok,true);const draft=readFileSync(join(f.dir,"adopt-draft.aip"),"utf8");
  assert.ok(draft.includes("metadata: Json;")&&draft.includes("annotation: Json?;"),draft);
  writeFileSync(config,JSON.stringify({...settings,external_mapping:mapping}));
  const namespaceCount=()=>psql("SELECT count(*) FROM pg_namespace WHERE nspname IN ('"+schema+"','"+infra+"')");
  const refuse=(...args)=>{
   const result=run(binary,["service",...args],{cwd:f.dir,allowFail:true});
   assert.notEqual(result.status,0);const parsed=JSON.parse(result.stderr.trim()||result.stdout.trim());
   assert.equal(parsed.code,"EXTERNAL_SCHEMA",JSON.stringify(parsed));assert.equal(namespaceCount(),"0");return parsed;
  };
  // These are valid definitions under the existing compiler; the new
  // migration match must not broaden their permitted write/default scope.
  const variants=[
   definition.replace("metadata: Json;","metadata: Text;"),
   definition.replace("metadata: Json;","metadata: Json?;"),
   definition.replace("metadata: Json;","metadata: Json default database;"),
   definition.replace(" expose read {"," transition edit { from true; allow true; patch metadata }\n expose apply edit { target id; bulk maxRows 1 }\n expose read {"),
   definition.replace(" expose read {"," expose create { allow true; fields label, metadata, annotation }\n expose read {"),
   definition.replace(" expose read {"," expose create { allow true; fields label, metadata, annotation }\n expose compose { bulk maxRows 1; create Observation from label, metadata, annotation }\n expose read {"),
   definition.replace(" expose read {"," transition snapshot { from true; allow true; to label = label; create Observation { label = label; metadata = metadata; annotation = annotation } }\n expose apply snapshot { target id; bulk maxRows 1 }\n expose read {"),
   definition.replace(" expose read {"," transition copyNote { from true; allow true; to label = label; update Observation where id = this.id { metadata = this.metadata } }\n expose apply copyNote { target id; bulk maxRows 1 }\n expose read {")
  ];
  for(const [i,variant] of variants.entries()){
   const path=join(f.dir,"mismatch-"+i+".aip");writeFileSync(path,variant);
   assert.equal(aip("check",path).ok,true);
   refuse("adopt-external",path,"--config",config);
  }
  // Actual physical mismatches and default-backed JSONB are separate empty
  // source schemas. Neither introspection nor a manual plan is allowed to
  // create deployment resources or change the existing business column.
  const originalMapping=JSON.parse(readFileSync(mapping,"utf8"));
  for(const [physical,introspectionRefuses] of [
   ["json",true],["text",false],["jsonb[]",true],["jsonb DEFAULT '{}'::jsonb",true]
  ]){
   const bad="aip_src_"+randomUUID().replaceAll("-","").slice(0,20);
   assert.equal(psql("SELECT count(*) FROM pg_namespace WHERE nspname='"+bad+"'"),"0");
   psql("BEGIN; CREATE SCHEMA "+bad+"; CREATE TABLE "+bad+".operator(id bigint PRIMARY KEY); CREATE TABLE "+bad+".observation(id bigint PRIMARY KEY,label text NOT NULL,metadata "+physical+" NOT NULL,annotation jsonb); COMMIT;");
   try{
    const before=psql("SELECT pg_catalog.format_type(a.atttypid,a.atttypmod)||':'||COALESCE(pg_catalog.pg_get_expr(d.adbin,d.adrelid),'') FROM pg_attribute a LEFT JOIN pg_attrdef d ON d.adrelid=a.attrelid AND d.adnum=a.attnum WHERE a.attrelid='"+bad+".observation'::regclass AND a.attname='metadata'");
    const badConfig=join(f.dir,"bad-config.json"),badMapping=join(f.dir,"bad-mapping.json");
    writeFileSync(badConfig,JSON.stringify(settings));
    const inspect=["introspect","--config",badConfig,"--source-schema",bad,"--out",join(f.dir,bad+"-draft.aip"),"--mapping-out",join(f.dir,bad+"-discovered.json")];
    if(introspectionRefuses)refuse(...inspect);else assert.equal(aip(...inspect).ok,true);
    writeFileSync(badMapping,JSON.stringify({...originalMapping,schema:bad}));
    writeFileSync(badConfig,JSON.stringify({...settings,external_mapping:badMapping}));
    refuse("adopt-external",f.appPath,"--config",badConfig);
    assert.equal(psql("SELECT pg_catalog.format_type(a.atttypid,a.atttypmod)||':'||COALESCE(pg_catalog.pg_get_expr(d.adbin,d.adrelid),'') FROM pg_attribute a LEFT JOIN pg_attrdef d ON d.adrelid=a.attrelid AND d.adnum=a.attnum WHERE a.attrelid='"+bad+".observation'::regclass AND a.attname='metadata'"),before);
   }finally{psql("DROP SCHEMA "+bad+" CASCADE");}
  }
  // A nullable Json omitted from create fields would still receive implicit
  // SQL NULL. Permit the read-only plan but refuse creating the same resource,
  // including compose, without assigning Json explicitly.
  const nullableSrc="aip_src_"+randomUUID().replaceAll("-","").slice(0,20);
  assert.equal(psql("SELECT count(*) FROM pg_namespace WHERE nspname='"+nullableSrc+"'"),"0");
  psql("BEGIN; CREATE SCHEMA "+nullableSrc+"; CREATE TABLE "+nullableSrc+".operator(id bigint PRIMARY KEY); CREATE TABLE "+nullableSrc+".observation(id bigserial PRIMARY KEY,label text NOT NULL,metadata jsonb,annotation jsonb); COMMIT;");
  try{
   const nullableMapping=join(f.dir,"nullable-mapping.json"),nullableConfig=join(f.dir,"nullable-config.json"),nullableApp=join(f.dir,"nullable-read.aip");
   writeFileSync(nullableMapping,JSON.stringify({...originalMapping,schema:nullableSrc}));
   writeFileSync(nullableConfig,JSON.stringify({...settings,external_mapping:nullableMapping}));
   const readOnly=definition.replace("metadata: Json;","metadata: Json?;");
   writeFileSync(nullableApp,readOnly);assert.equal(aip("check",nullableApp).ok,true);
   assert.deepEqual(aip("adopt-external",nullableApp,"--config",nullableConfig).businessDDL,[]);assert.equal(namespaceCount(),"0");
   for(const [i,variant] of [
    readOnly.replace(" expose read {"," expose create { allow true; fields label }\n expose read {"),
    readOnly.replace(" expose read {"," expose create { allow true; fields label }\n expose compose { bulk maxRows 1; create Observation from label }\n expose read {")
   ].entries()){
    const path=join(f.dir,"nullable-create-"+i+".aip");writeFileSync(path,variant);
    assert.equal(aip("check",path).ok,true);
    refuse("adopt-external",path,"--config",nullableConfig);
   }
  }finally{psql("DROP SCHEMA "+nullableSrc+" CASCADE");}
  const plan=aip("adopt-external",f.appPath,"--config",config);
  assert.deepEqual(plan.businessDDL,[]);attempted=true;
  assert.equal(aip("adopt-external",f.appPath,"--config",config,"--apply",plan.digest).ok,true);
  assert.equal(aip("provision","--config",config).ok,true);
  assert.equal(aip("principal","--config",config,"bind","--subject","operator","--actor","1").ok,true);
  assert.deepEqual(structure(),baseline);
  primary=await launch(f.appPath,config,f.fingerprint);
  return {src,schema,infra,base:primary.base,dir:f.dir,tokens:f.tokens,structureUnchanged:()=>assert.deepEqual(structure(),baseline),
   restart:async()=>{await primary.stop();primary=await launch(f.appPath,config,f.fingerprint);return primary.base;},cleanup};
 }catch(e){await cleanup();throw e;}
}
for(const wire of ["decimal","safe"])for(const profile of ["managed","adopted"])test("ordinary read-only opaque Json "+profile+" ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{operator:1},sdkImport:sdkEntry,serve:profile==="managed"});
 let env,cleanup=async()=>{};
 try{
  if(profile==="adopted"){env=await adopt(f);cleanup=env.cleanup;}
  else env={src:f.schema,schema:f.schema,infra:infraName(f.schema),base:f.base,dir:f.dir,tokens:f.tokens,structureUnchanged:()=>{}};
  const snapshot=()=>JSON.parse(psql("SELECT json_agg(json_build_object('id',id::text,'label',label,'metadata',metadata,'annotation',annotation) ORDER BY id) FROM "+env.src+".observation"));
  const before=snapshot(),client=await tsClient(env,"operator");
  const object={values:[1,2,null],quality:true,tags:["snow","얼음"]};
  const base={read:"Observation",select:["id","label","metadata","annotation"],sort:[{field:"id"}]};
  const queries=[base,{...base,filter:[{field:"metadata",op:"eq",value:object}]},{...base,filter:[{field:"metadata",op:"eq",value:[1,"ice",false]}]},{...base,filter:[{field:"metadata",op:"eq",value:true}]},{...base,filter:[{field:"annotation",op:"isNull",value:true}]}];
  const oracle=filter=>JSON.parse(psql("SELECT COALESCE(json_agg(json_build_object('id',id::text,'label',label,'metadata',metadata,'annotation',annotation) ORDER BY id),'[]'::json) FROM "+env.src+".observation"+filter));
  // Literal source oracle is independent of the SDK request builder.
  const expected=[before,oracle(` WHERE metadata = '{"quality":true,"values":[1,2,null],"tags":["snow","얼음"]}'::jsonb`),oracle(` WHERE metadata='[1,"ice",false]'::jsonb`),oracle(" WHERE metadata='true'::jsonb"),oracle(" WHERE annotation IS NULL")];
  const canonical=rows=>rows.map(r=>{assert.equal(typeof r.id,wire==="safe"?"number":"string");return {...r,id:String(r.id)};});
  for(let i=0;i<queries.length;i++)assert.deepEqual(canonical((await client.read(queries[i])).rows),expected[i]);
  const py=pythonRun(env,`
qs=json.loads(os.environ["QUERIES"])
kind=int if binding.ID_WIRE=="safe-number-v13" else str
out=[]
for q in qs:
 rows=binding.read_observation(client,q)
 assert all(type(r["id"]) is kind for r in rows)
 out.append([{**r,"id":str(r["id"])} for r in rows])
print(json.dumps(out))
`,{token:"operator",env:{QUERIES:JSON.stringify(queries)}});
  assert.deepEqual(py,expected);
  assert.deepEqual(expected.map(rows=>rows.map(r=>r.id)),[["1","2","3","4","5"],["1","2"],["3"],["4"],["1","4","5"]]);
  assert.deepEqual(snapshot(),before);assert.equal(psql("SELECT count(*) FROM "+env.schema+".aip_idem"),"0");assert.equal(psql("SELECT count(*) FROM "+env.infra+".aip_audit"),"0");env.structureUnchanged();
  // Explicit ordinary non-Json update remains usable; preceding reads wrote nothing.
  const changed=await client.apply({apply:"Observation.relabel",target:{ids:[wire==="safe"?2:"2"]},values:{label:"east-reviewed"}},{key:"relabel"});
  assert.equal(changed.ok,true,JSON.stringify(changed));
  const after=before.map(r=>r.id==="2"?{...r,label:"east-reviewed"}:r);
  assert.deepEqual(snapshot(),after);assert.deepEqual(canonical((await client.read(base)).rows),after);
  const reread=pythonRun(env,`
rows=binding.read_observation(client,json.loads(os.environ["QUERY"]))
print(json.dumps([{**r,"id":str(r["id"])} for r in rows]))
`,{token:"operator",env:{QUERY:JSON.stringify(base)}});
  assert.deepEqual(reread,after);
  assert.equal(psql("SELECT count(*) FROM "+env.schema+".aip_idem"),"1");assert.equal(psql("SELECT count(*) FROM "+env.infra+".aip_audit"),"1");env.structureUnchanged();
  console.log(JSON.stringify({wire,profile,fingerprint:f.fingerprint,matched:expected.map(rows=>rows.map(r=>r.id)),rows:before,readOnlyBusinessWriteCount:0,ordinaryRelabel:changed.changed,mappingRefusals:profile==="adopted"?14:0}));
 }finally{try{await cleanup();}finally{await f.stop();}}
});
