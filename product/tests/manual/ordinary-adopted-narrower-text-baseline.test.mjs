// Ordinary direct literal Text vs a narrower existing physical varchar.
// Test-owned neutral rows; no access-policy change or external dependency.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {createHash,randomUUID} from "node:crypto";
import {readFileSync,writeFileSync} from "node:fs";
import {spawn} from "node:child_process";
import {once} from "node:events";
import {join} from "node:path";
import {cleanupTemp,startFixture,psql,run,binary,root} from "../../test-support/service-fixture.mjs";
import {requireTestDatabase} from "../../test-support/postgres-guard.mjs";
import {pythonRun,sdkEntry,tsClient} from "../final-support.mjs";
const definition=`
resource Reader { fields { id: Id } }
actor Reader
resource Note {
 fields { id: Id; label: Text(1..12) }
 rows read when true
 expose create {allow true;fields label}
 transition relabel {from true;allow true;patch label}
 expose apply relabel {target id;bulk maxRows 1}
 expose read {select id,label;sort id;budget {rows 10;depth 1;deadline 2s;cost 1000}}
}
`;
const seed="INSERT INTO ${S}.reader(id) VALUES(1); INSERT INTO ${S}.note(id,label) VALUES(1,'ok'); SELECT setval(pg_get_serial_sequence('${S}.note','id'),1);";
const db=requireTestDatabase().raw;
const infraName=s=>"aip_infra_"+createHash("sha256").update(s).digest("hex").slice(0,52);
async function launch(app,config,fingerprint){
 const child=spawn(binary,["service","serve",app,"--config",config],{cwd:root,env:{...process.env,AIP_TEST_DATABASE:db},stdio:["ignore","pipe","pipe"]});
 let out="",err="";
 child.stdout.setEncoding("utf8");child.stderr.setEncoding("utf8");child.stderr.on("data",c=>err+=c);
 const stop=async()=>{if(child.exitCode===null&&child.signalCode===null){const ended=once(child,"exit");child.kill("SIGTERM");await ended;}};
 try{
  const event=await new Promise((resolve,reject)=>{
   const t=setTimeout(()=>reject(Error("service start timeout "+err)),20000);
   child.stdout.on("data",c=>{out+=c;const n=out.indexOf("\n");if(n>=0){clearTimeout(t);try{resolve(JSON.parse(out.slice(0,n)));}catch(e){reject(e);}}});
   child.once("error",e=>{clearTimeout(t);reject(e);});child.once("exit",code=>{clearTimeout(t);reject(Error("service exit "+code+" "+err));});
  });
  assert.equal(event.ok,true,JSON.stringify(event));assert.equal(event.event,"listening");assert.equal(event.fingerprint,fingerprint);
  return {base:"http://"+event.address,stop};
 }catch(e){await stop();throw e;}
}
async function adopted(f){
 const suffix=randomUUID().replaceAll("-","").slice(0,20);
 const src="aip_src_"+suffix,schema="aip_deploy_"+suffix,infra=infraName(schema);
 const config=join(f.dir,"adopt-width.json"),mapping=join(f.dir,"adopt-width-mapping.json");
 const settings={...JSON.parse(readFileSync(f.configPath,"utf8")),schema};
 assert.equal(psql("SELECT count(*) FROM pg_namespace WHERE nspname IN ('"+src+"','"+schema+"','"+infra+"')"),"0");
 let created=false,attempted=false,primary;const peers=[];
 const cleanup=async()=>{for(const peer of peers)await peer.stop();await primary?.stop();if(attempted)psql("DROP SCHEMA IF EXISTS "+schema+" CASCADE; DROP SCHEMA IF EXISTS "+infra+" CASCADE");if(created)psql("DROP SCHEMA "+src+" CASCADE");};
 const structure=()=>JSON.parse(psql("SELECT json_build_object('columns',(SELECT json_agg(json_build_array(table_name,column_name,data_type,is_nullable,column_default,numeric_precision,numeric_scale) ORDER BY table_name,column_name) FROM information_schema.columns WHERE table_schema='"+src+"'),'constraints',(SELECT json_agg(pg_get_constraintdef(c.oid) ORDER BY r.relname,c.conname) FROM pg_constraint c JOIN pg_class r ON r.oid=c.conrelid JOIN pg_namespace n ON n.oid=r.relnamespace WHERE n.nspname='"+src+"'))"));
 try{
  psql("BEGIN; CREATE SCHEMA "+src+"; CREATE TABLE "+src+".reader(id bigint PRIMARY KEY); CREATE TABLE "+src+".note(id bigserial PRIMARY KEY,label varchar(3) NOT NULL); "+seed.replaceAll("${S}",src)+" COMMIT;");
  created=true;const baseline=structure();
  writeFileSync(config,JSON.stringify(settings));const aip=(...args)=>JSON.parse(run(binary,["service",...args],{cwd:f.dir}));
  assert.equal(aip("introspect","--config",config,"--source-schema",src,"--out",join(f.dir,"adopt-width-draft.aip"),"--mapping-out",mapping).ok,true);
  writeFileSync(config,JSON.stringify({...settings,external_mapping:mapping}));
  const plan=aip("adopt-external",f.appPath,"--config",config);assert.deepEqual(plan.businessDDL,[]);attempted=true;
  assert.equal(aip("adopt-external",f.appPath,"--config",config,"--apply",plan.digest).ok,true);
  assert.equal(aip("provision","--config",config).ok,true);assert.equal(aip("principal","--config",config,"bind","--subject","reader","--actor","1").ok,true);
  assert.deepEqual(structure(),baseline);primary=await launch(f.appPath,config,f.fingerprint);
  return {src,schema,infra,base:primary.base,dir:f.dir,tokens:f.tokens,structureUnchanged:()=>assert.deepEqual(structure(),baseline),
   addInstance:async()=>{const peer=await launch(f.appPath,config,f.fingerprint);peers.push(peer);return peer;},
   restart:async()=>{await primary.stop();primary=await launch(f.appPath,config,f.fingerprint);return primary.base;},cleanup};
 }catch(e){await cleanup();throw e;}
}
after(cleanupTemp);
for(const wire of ["decimal","safe"])for(const profile of ["managed","adopted"])test("ordinary adopted narrower physical Text "+profile+" "+wire,{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{reader:1},sdkImport:sdkEntry,serve:profile==="managed"});
 let env,cleanup=async()=>{},restart;
 try{
  if(profile==="adopted"){env=await adopted(f);cleanup=env.cleanup;restart=env.restart;}
  else{env={src:f.schema,schema:f.schema,infra:infraName(f.schema),base:f.base,dir:f.dir,tokens:f.tokens,addInstance:()=>f.addInstance(),structureUnchanged:()=>{}};restart=async()=>{await f.restart();return f.base;};}
  const id=n=>wire==="safe"?n:String(n),{src,schema,infra}=env;
  const width=psql("SELECT format_type(a.atttypid,a.atttypmod) FROM pg_attribute a JOIN pg_class c ON c.oid=a.attrelid JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='"+src+"' AND c.relname='note' AND a.attname='label'");
  const state=()=>JSON.parse(psql("SELECT json_build_object('rows',(SELECT json_agg(json_build_array(id,label,char_length(label),octet_length(label)) ORDER BY id) FROM "+src+".note),'journal',(SELECT COALESCE(json_agg(key ORDER BY key),'[]'::json) FROM "+schema+".aip_idem),'audit',(SELECT count(*) FROM "+infra+".aip_audit))"));
  const initial=state();assert.deepEqual(initial,{rows:[[1,"ok",2,2]],journal:[],audit:0});
  assert.equal(width,profile==="adopted"?"character varying(3)":"text");
  const client=await tsClient(env,"reader");
  const create={atomic:[{create:"Note",values:{label:"abc "}}]};
  const created=await client.bundle(create,{key:"trailing-create"});
  assert.equal(created.ok,true,JSON.stringify(created));
  const actualCreated=state().rows[1];assert.equal(actualCreated[0],Number(created.created[0].id));
  const patch=(label)=>({apply:"Note.relabel",target:{ids:[id(1)]},values:{label}});
  const py=pythonRun(env,`
r=json.loads(os.environ["REQUEST"])
out=binding.apply_note_relabel(client,r["target"],r["values"],key="trailing-patch")
print(json.dumps({"out":out,"pending":client.pending()}))
`,{token:"reader",env:{REQUEST:JSON.stringify(patch("a🧊b "))}});
  assert.equal(py.out.ok,true,JSON.stringify(py));assert.deepEqual(py.pending,[]);
  const afterTrailing=state();
  const expectedManaged=[[1,"a🧊b ",4,7],[Number(created.created[0].id),"abc ",4,4]];
  const expectedAdopted=[[1,"a🧊b",3,6],[Number(created.created[0].id),"abc",3,3]];
  assert.deepEqual(afterTrailing.rows,profile==="adopted"?expectedAdopted:expectedManaged);
  assert.deepEqual(afterTrailing.journal,["trailing-create","trailing-patch"]);assert.equal(afterTrailing.audit,2);
  const replay=await client.bundle(create,{key:"trailing-create"});assert.equal(replay.replayed,true);assert.deepEqual(state(),afterTrailing);
  const rawResp=await fetch(env.base+"/apply",{method:"POST",headers:{authorization:"Bearer "+env.tokens.reader,"content-type":"application/json","x-aip-contract":f.fingerprint},body:JSON.stringify({request:patch("abcd"),key:"long-raw"})});
  const raw=await rawResp.json();
  let expected=structuredClone(afterTrailing);
  if(profile==="managed"){assert.equal(raw.ok,true,JSON.stringify(raw));expected.rows[0]=[1,"abcd",4,4];expected.journal.push("long-raw");expected.journal.sort();expected.audit++;}
  else{assert.equal(raw.ok,false,JSON.stringify(raw));assert.ok(["WIRE.INTERNAL","WIRE.BAD_VALUE"].includes(raw.code),JSON.stringify(raw));}
  assert.deepEqual(state(),expected);
  const pyLong=pythonRun(env,`
from aip_sdk import WriteUnsettled
r=json.loads(os.environ["REQUEST"])
try:
 out=binding.apply_note_relabel(client,r["target"],r["values"],key="long-py")
 print(json.dumps({"result":out,"pending":client.pending()}))
except WriteUnsettled as e:
 print(json.dumps({"unsettled":True,"pending":client.pending()}))
`,{token:"reader",env:{REQUEST:JSON.stringify(patch("wxyz"))}});
  if(profile==="managed"){assert.equal(pyLong.result.ok,true,JSON.stringify(pyLong));expected.rows[0]=[1,"wxyz",4,4];expected.journal.push("long-py");expected.journal.sort();expected.audit++;}
  else{assert.ok(pyLong.unsettled===true||pyLong.result?.ok===false,JSON.stringify(pyLong));}
  assert.deepEqual(state(),expected);env.structureUnchanged();
  const read=await client.read({read:"Note",select:["id","label"],sort:[{field:"id"}]});
  assert.deepEqual(read.rows.map(r=>[Number(r.id),r.label]),expected.rows.map(r=>r.slice(0,2)));
  console.log(JSON.stringify({wire,profile,width,actualCreated,afterTrailing,raw,pyLong,final:expected}));
 }finally{try{await cleanup();}finally{await f.stop();}}
});
