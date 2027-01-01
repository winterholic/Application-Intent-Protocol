// Owned native adoption profile for the same declarative patch fixture.
// Explicit disposable database guard, exact unused namespace check and cleanup.
import assert from "node:assert/strict";
import {randomUUID} from "node:crypto";
import {readFileSync,writeFileSync} from "node:fs";
import {join} from "node:path";
import {spawn} from "node:child_process";
import {once} from "node:events";
import {startFixture,psql,run,binary,root} from "../../test-support/service-fixture.mjs";
import {requireTestDatabase} from "../../test-support/postgres-guard.mjs";
const db=requireTestDatabase().raw;

async function launch(app,config,fingerprint){
 const child=spawn(binary,["service","serve",app,"--config",config],{cwd:root,env:{...process.env,AIP_TEST_DATABASE:db},stdio:["ignore","pipe","pipe"]});
 let out="",err="";
 child.stdout.setEncoding("utf8");child.stderr.setEncoding("utf8");
 child.stderr.on("data",c=>err+=c);
 const stop=async()=>{if(child.exitCode===null&&child.signalCode===null){const ended=once(child,"exit");child.kill("SIGTERM");await ended;}};
 try{
  const event=await new Promise((resolve,reject)=>{
   const timer=setTimeout(()=>reject(Error("service start timeout "+err)),20000);
   child.stdout.on("data",c=>{out+=c;const end=out.indexOf("\n");if(end>=0){clearTimeout(timer);try{resolve(JSON.parse(out.slice(0,end)));}catch(e){reject(e);}}});
   child.once("error",e=>{clearTimeout(timer);reject(e);});child.once("exit",code=>{clearTimeout(timer);reject(Error("service exit "+code+" "+err));});
  });
  assert.equal(event.ok,true,JSON.stringify(event));assert.equal(event.event,"listening");assert.equal(event.fingerprint,fingerprint);
  return {base:"http://"+event.address,stop};
 }catch(e){await stop();throw e;}
}
export async function adoptedComposeFixture({definition,wire,sdkImport,seed,infrastructure,managedDefinition=definition,actorTable="compose_clerk",sourceDDL}){
 assert.ok(/^[a-z_]+$/.test(actorTable));
 const f=await startFixture({definition:managedDefinition,seed:"INSERT INTO ${S}."+actorTable+"(id) VALUES(1);",wire,actors:{clerk:1},sdkImport,serve:false});
 const suffix=randomUUID().replaceAll("-","").slice(0,20),src="aip_src_"+suffix,schema="aip_deploy_"+suffix,infra=infrastructure(schema);
 const config=join(f.dir,"compose-adopt.json"),mapping=join(f.dir,"compose-map.json"),draft=join(f.dir,"compose-draft.aip");
 const settings={...JSON.parse(readFileSync(f.configPath,"utf8")),schema};
 const aip=(...args)=>JSON.parse(run(binary,["service",...args],{cwd:f.dir}));
 const physical=statement=>psql(statement.replaceAll("${S}",src));
 let owned=false,primary;
 const cleanup=async()=>{try{await primary?.stop();}finally{try{if(owned)psql("DROP SCHEMA IF EXISTS "+schema+" CASCADE; DROP SCHEMA IF EXISTS "+infra+" CASCADE; DROP SCHEMA IF EXISTS "+src+" CASCADE");}finally{await f.stop();}}};
 try{
  assert.equal(psql("SELECT count(*) FROM pg_namespace WHERE nspname IN ('"+src+"','"+schema+"','"+infra+"')"),"0");owned=true;
  physical("BEGIN; CREATE SCHEMA ${S}; "+(sourceDDL??"CREATE TABLE ${S}.compose_clerk(id bigint PRIMARY KEY); CREATE TABLE ${S}.workbench(id bigint PRIMARY KEY,name text NOT NULL); CREATE TABLE ${S}.piece(id bigint PRIMARY KEY,bench_id bigint NOT NULL REFERENCES ${S}.workbench(id),label text NOT NULL,memo text,closed boolean NOT NULL); CREATE TABLE ${S}.inspection_record(id bigserial PRIMARY KEY,piece_id bigint NOT NULL REFERENCES ${S}.piece(id),label text NOT NULL,memo text);")+" "+seed+" COMMIT;");
  // When the adopted definition declares physical defaults, initialize the
  // fixture's isolated metadata/token using its ordinary managed counterpart.
  // Bindings and inspected fingerprint must then come from the exact adopted definition.
  if(managedDefinition!==definition){
   writeFileSync(f.appPath,definition);
   f.fingerprint=aip("gen",f.appPath,"--wire",wire,"--out",join(f.dir,"binding.ts"),"--sdk-import",sdkImport).fingerprint;
   assert.equal(aip("gen",f.appPath,"--wire",wire,"--lang","python","--out",join(f.dir,"binding.py")).fingerprint,f.fingerprint);
  }
  writeFileSync(config,JSON.stringify(settings));
  assert.equal(aip("introspect","--config",config,"--source-schema",src,"--out",draft,"--mapping-out",mapping).ok,true);
  writeFileSync(config,JSON.stringify({...settings,external_mapping:mapping}));
  const plan=aip("adopt-external",f.appPath,"--config",config);assert.equal(plan.ok,true);assert.deepEqual(plan.businessDDL,[]);
  const adopted=aip("adopt-external",f.appPath,"--config",config,"--apply",plan.digest);assert.equal(adopted.ok,true);assert.deepEqual(adopted.businessDDL,[]);
  assert.equal(aip("provision","--config",config).ok,true);
  assert.equal(aip("principal","--config",config,"bind","--subject","clerk","--actor","1").ok,true);
  primary=await launch(f.appPath,config,f.fingerprint);
  const structure=()=>psql("SELECT json_agg(json_build_array(table_name,column_name,data_type,is_nullable,column_default) ORDER BY table_name,column_name) FROM information_schema.columns WHERE table_schema='"+src+"'");
  const original=structure();
  let result={...f,schema,source:src,base:primary.base,physical,
    sql:statement=>psql(statement.replaceAll("${S}",schema)),
    verifySource(){assert.equal(structure(),original);},
    restart:async()=>{await primary.stop();primary=await launch(f.appPath,config,f.fingerprint);result.base=primary.base;},
    stop:cleanup};
  return result;
 }catch(e){await cleanup();throw e;}
}
