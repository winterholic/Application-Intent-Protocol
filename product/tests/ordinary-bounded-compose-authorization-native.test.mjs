// External default-dependent create allow is adjudicated on the stored row.
// Preserve that existing denial precedence while detecting raw Text coercion.
import assert from "node:assert/strict";
import {spawn,spawnSync} from "node:child_process";
import {once} from "node:events";
import {createInterface} from "node:readline";
import {writeFileSync,readFileSync,mkdirSync,mkdtempSync,rmSync} from "node:fs";
import {randomUUID,createHash} from "node:crypto";
import {tmpdir} from "node:os";
import {test} from "node:test";
import {requireTestDatabase} from "../test-support/postgres-guard.mjs";
import {join,resolve} from "node:path";
import {pythonRun,tsClient} from "./final-support.mjs";
const root=resolve(import.meta.dirname,"../..");
const bin=resolve(process.env.AIP_BIN??join(root,"target/debug/aip"));
const dsn=requireTestDatabase().raw;
const definition=`
resource Maker { fields { id: Id } }
actor Maker
resource Label {
 fields { id: Id; title: Text(1..3); priority: Int default database }
 rows read when true
 expose create { allow actor != null and title != "abc" and priority = 1; fields title }
 expose read { select id,title,priority; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
resource Draft {
 fields { id: Id; title: Text; done: Bool }
 rows read when true
 expose read { select id,title,done; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
 transition mark { allow actor != null; from done = false; to done = true }
 expose apply mark { target id; bulk maxRows 1 }
 expose compose { bulk maxRows 1; transitions mark; create Label from title }
}
`;
for(const wire of ["decimal","safe"])for(const dbDefault of [0,1])test("ordinary adopted copied Text post-create allow default "+dbDefault+" ("+wire+")",{timeout:120000},async()=>{
 const here=mkdtempSync(join(tmpdir(),"aip-copy-auth-")),suffix=randomUUID().replaceAll("-","").slice(0,20);
 const env={AIP_DEFAULT_TEST_DB:dsn},source="aip_src_"+suffix,schema="aip_deploy_"+suffix;
 const infra="aip_infra_"+createHash("sha256").update(schema).digest("hex").slice(0,52);
 const config=join(here,"service.json"),app=join(here,"policy.aip"),mapping=join(here,"mapping.json");
 function run(cmd,args,extra={}){const r=spawnSync(cmd,args,{cwd:here,env:{...process.env,...extra},encoding:"utf8",timeout:60000});assert.equal(r.status,0,r.stdout+"\n"+r.stderr);return r.stdout.trim();}
 const sql=stmt=>run("psql",["-X","-Atq","-v","ON_ERROR_STOP=1","-d",dsn,"-c",stmt]);
 const aip=(...args)=>JSON.parse(run(bin,["service",...args],env));
 let server,lines,createdSource=false,deploymentAttempted=false;
 try{
  writeFileSync(app,definition);
  assert.equal(sql(`SELECT count(*) FROM pg_namespace WHERE nspname IN ('${source}','${schema}','${infra}')`),"0");
  sql(`BEGIN; CREATE SCHEMA ${source};
    CREATE TABLE ${source}.maker(id bigint PRIMARY KEY);
    CREATE TABLE ${source}.label(id bigserial PRIMARY KEY,title varchar(3) NOT NULL,priority bigint NOT NULL DEFAULT ${dbDefault});
    CREATE TABLE ${source}.draft(id bigint PRIMARY KEY,title text NOT NULL,done boolean NOT NULL);
    INSERT INTO ${source}.maker VALUES(1);
    INSERT INTO ${source}.draft VALUES (1,'abc ',false),(2,'xyz ',false),(3,'ok',false),(4,'snow',false),(5,'abc',false);
    COMMIT;`);
  createdSource=true;
  const sourceStructure=()=>JSON.parse(sql(`SELECT json_agg(json_build_array(table_name,column_name,data_type,character_maximum_length,column_default,is_nullable) ORDER BY table_name,column_name) FROM information_schema.columns WHERE table_schema='${source}'`));
  const structure=sourceStructure();
  const idp=join(here,"idp");mkdirSync(idp,{recursive:true});
  const token=run(process.execPath,[join(root,"product/tools/dev-jwt.mjs"),"--dir",idp,"--subject","maker"]);
  const settings={schema,database_url_env:"AIP_DEFAULT_TEST_DB",listen:"127.0.0.1:0",wire,auth:{issuer:"https://issuer.example",audience:"aip-api",jwks:{kind:"file",path:join(idp,"jwks.json")}}};
  writeFileSync(config,JSON.stringify(settings));
  assert.equal(aip("introspect","--config",config,"--source-schema",source,"--out",join(here,"draft.aip"),"--mapping-out",mapping).ok,true);
  assert.match(readFileSync(join(here,"draft.aip"),"utf8"),/title: Text/u);
  writeFileSync(config,JSON.stringify({...settings,external_mapping:mapping}));
  const plan=aip("adopt-external",app,"--config",config);assert.deepEqual(plan.businessDDL,[]);
  deploymentAttempted=true;
  assert.equal(aip("adopt-external",app,"--config",config,"--apply",plan.digest).ok,true);
  assert.equal(aip("provision","--config",config).ok,true);
  assert.equal(aip("principal","--config",config,"bind","--subject","maker","--actor","1").ok,true);
  const fingerprint=aip("gen",app,"--wire",wire,"--out",join(here,"binding.ts"),"--sdk-import",join(root,"product/sdk/index.ts")).fingerprint;
  server=spawn(bin,["service","serve",app,"--config",config],{cwd:here,env:{...process.env,...env},stdio:["ignore","pipe","pipe"]});
  let stderr="";server.stderr.on("data",c=>stderr+=c);
  lines=createInterface({input:server.stdout});
  const event=await Promise.race([once(lines,"line").then(([l])=>JSON.parse(l)),once(server,"exit").then(()=>{throw Error(stderr)}),new Promise((_,reject)=>setTimeout(()=>reject(Error("startup "+stderr)),20000).unref())]);
  assert.equal(event.event,"listening");assert.equal(event.fingerprint,fingerprint);
  const base="http://"+event.address;assert.equal(aip("gen",app,"--lang","python","--wire",wire,"--out",join(here,"binding.py")).fingerprint,fingerprint);
  const f={dir:here,base,tokens:{user:token}},client=await tsClient(f);
  const req=n=>({compose:"Draft",targets:{ids:[wire==="safe"?n:String(n)]},steps:[{transition:"mark"},{create:"Label",values:{title:{item:"title"}}}]});
  const post=async(request,key)=>(await fetch(base+"/apply",{method:"POST",headers:{"content-type":"application/json",authorization:"Bearer "+token,"x-aip-contract":fingerprint},body:JSON.stringify({request,key})})).json();
  const snapshot=()=>JSON.parse(sql(`SELECT json_build_object('draft',(SELECT json_agg(json_build_array(id,done) ORDER BY id) FROM ${source}.draft),'labels',(SELECT COALESCE(json_agg(json_build_array(title,priority) ORDER BY id),'[]'::json) FROM ${source}.label),'audit',(SELECT count(*) FROM ${infra}.aip_audit),'journal',(SELECT count(*) FROM ${schema}.aip_idem))`));
  const initial=snapshot(),observed=[];
  for(const [n,code] of [[1,"WIRE.FORBIDDEN"],[2,dbDefault===1?"WIRE.BAD_VALUE":"WIRE.FORBIDDEN"],[4,"WIRE.INTERNAL"],[5,"WIRE.FORBIDDEN"],...(dbDefault===0?[[3,"WIRE.FORBIDDEN"]]:[])]){
   // A target-dependent condition can deny after physical coercion. The
   // exact stored-row allow must decide before the raw-domain verdict.
   const key="case-"+n,request=req(n),raw=await post(request,key+"-raw");
   assert.equal(raw.ok,false,JSON.stringify(raw));assert.equal(raw.code,code,JSON.stringify(raw));
   if(code==="WIRE.INTERNAL")assert.match(raw.message??raw.msg??"",/22001/);
   const sdkCode=code==="WIRE.INTERNAL"?"CLIENT.WRITE_UNSETTLED":code;
   let ts;try{ts=await client.compose(request,{key});}catch(error){ts={ok:false,code:error.code};}
   assert.equal(ts.ok,false);assert.equal(ts.code,sdkCode);
   const py=pythonRun(f,`
from aip_sdk import AipError
q=json.loads(os.environ["REQUEST"])
try: result=client.compose(q["compose"],q["targets"]["ids"],q["steps"],key=os.environ["KEY"])
except AipError as error: result={"ok":False,"code":error.code}
print(json.dumps(result))
`,{env:{REQUEST:JSON.stringify(request),KEY:key+"-py"}});
   assert.equal(py.ok,false);assert.equal(py.code,sdkCode);
   assert.deepEqual(snapshot(),initial);assert.deepEqual(sourceStructure(),structure);
   observed.push({n,raw:raw.code,ts:ts.code,python:py.code,rolledBack:true});
  }
  if(dbDefault===1){
   const request=req(3),key="valid";
   const accepted=await post(request,key);assert.equal(accepted.ok,true,JSON.stringify(accepted));
   const replay=await client.compose(request,{key});assert.equal(replay.ok,true);assert.equal(replay.replayed,true);
   const py=pythonRun(f,`
q=json.loads(os.environ["REQUEST"])
print(json.dumps(client.compose(q["compose"],q["targets"]["ids"],q["steps"],key=os.environ["KEY"])))
`,{env:{REQUEST:JSON.stringify(request),KEY:key}});
   assert.equal(py.ok,true);assert.equal(py.replayed,true);
   assert.deepEqual(snapshot(),{draft:[[1,false],[2,false],[3,true],[4,false],[5,false]],labels:[["ok",1]],audit:2,journal:1});
  }
  assert.deepEqual(sourceStructure(),structure);
  console.log(JSON.stringify({wire,dbDefault,observed,final:snapshot(),physicalOverflowBeforePostAllowStillInternal:true}));
 }finally{
  if(server&&server.exitCode===null&&server.signalCode===null){const ended=once(server,"exit");server.kill("SIGTERM");await ended;}
  lines?.close();
  try{if(deploymentAttempted)sql(`DROP SCHEMA IF EXISTS ${schema} CASCADE; DROP SCHEMA IF EXISTS ${infra} CASCADE;`);}
  finally{try{if(createdSource)sql(`DROP SCHEMA ${source} CASCADE;`);}finally{rmSync(here,{recursive:true,force:true});}}
 }
});
