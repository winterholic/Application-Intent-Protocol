// Opt-in ordinary create authoring helpers against actual service-init and
// adopted external storage. No changes to normal binding or server semantics.
import assert from "node:assert/strict";
import {spawn,spawnSync} from "node:child_process";
import {once} from "node:events";
import {createInterface} from "node:readline";
import {writeFileSync,readFileSync,mkdirSync,mkdtempSync,rmSync} from "node:fs";
import {randomUUID,createHash} from "node:crypto";
import {tmpdir} from "node:os";
import {join,resolve} from "node:path";
import {pathToFileURL} from "node:url";
import {after,test} from "node:test";
import {requireTestDatabase} from "../test-support/postgres-guard.mjs";
import {cleanupTemp,startFixture} from "../test-support/service-fixture.mjs";
const root=resolve(import.meta.dirname,"../..");
const bin=resolve(process.env.AIP_BIN??join(root,"target/debug/aip"));
const sdk=process.env.AIP_INSTALLED_TS_SDK || join(root,"product/sdk/index.ts");
const pySdk=process.env.AIP_INSTALLED_PY_SDK || join(root,"product/python");
const dsn=requireTestDatabase().raw;
after(cleanupTemp);
function run(program,args,cwd,extra={}){
 const r=spawnSync(program,args,{cwd,env:{...process.env,...extra},encoding:"utf8",timeout:120000,maxBuffer:8*1024*1024});
 assert.ifError(r.error);assert.equal(r.status,0,r.stdout+r.stderr);return r.stdout.trim();
}
function genSidecars(f,wire){
 for(const [lang,ext] of [["ts","ts"],["python","py"]]){
  const normalPath=join(f.dir,"binding."+ext),base=readFileSync(normalPath);
  const args=["service","gen",f.appPath,"--wire",wire,"--lang",lang,"--write-requests","--binding-import",lang==="ts"?"./binding.ts":"binding","--out",join(f.dir,"write."+ext)];
  if(lang==="ts")args.push("--sdk-import",sdk);
  const result=JSON.parse(run(bin,args,f.dir));
  assert.equal(result.writeSidecarVersion,"aip-ordinary-write-sidecar/1");assert.equal(result.fingerprint,f.fingerprint);
  assert.deepEqual(readFileSync(normalPath),base);
 }
}
async function ts(f,token="user"){
 const binding=await import(pathToFileURL(join(f.dir,"binding.ts")));
 const helper=await import(pathToFileURL(join(f.dir,"write.ts")));
 const {connect}=await import(pathToFileURL(sdk));
 return {client:connect(f.base,f.tokens[token],binding.contract),create:helper.createOrdinary};
}
function py(f,token,script){
 const preamble=`import sys,os,json\nsys.path.insert(0,${JSON.stringify(pySdk)})\nsys.path.insert(0,${JSON.stringify(f.dir)})\nimport aip_sdk,binding,write\nassert aip_sdk.__file__.startswith(${JSON.stringify(pySdk)})\nclient=aip_sdk.connect(os.environ["AIP_BASE"],os.environ["AIP_TOKEN"],binding.CONTRACT_FINGERPRINT)\n`;
 return JSON.parse(run("python3",["-I","-c",preamble+script],f.dir,{AIP_BASE:f.base,AIP_TOKEN:f.tokens[token]}).split("\n").at(-1));
}
const managed=`
resource Editor { fields { id: Id } }
actor Editor
resource Publication {
 fields { id: Id; title: Text(1..30); occurred: Time; link: Url; fallback: Url? }
 rows read when true
 expose create { allow actor != null; fields title,occurred,link,fallback }
 expose read { select id,title,occurred,link,fallback; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
`;
for(const wire of ["decimal","safe"])test("ordinary typed Time/Url write sidecar on managed service ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition:managed,seed:"INSERT INTO ${S}.editor(id)VALUES(1);",wire,actors:{user:1},sdkImport:sdk});
 try{
  genSidecars(f,wire);const {client,create}=await ts(f);
  const values={title:"first",occurred:"2026-12-31T12:00:01+09:00",link:"https://example.test/references/1",fallback:null};
  const first=await create(client,{create:"Publication",values},{key:"typed-ts-first"});assert.equal(first.ok,true,JSON.stringify(first));
  const result=py(f,"user",`
first=write.create_ordinary(client,{"create":"Publication","values":{"title":"first","occurred":"2026-12-31T12:00:01+09:00","link":"https://example.test/references/1","fallback":None}},key="typed-ts-first")
second=write.create_ordinary(client,{"create":"Publication","values":{"title":"second","occurred":"2026-12-31T03:00:02Z","link":"https://example.test/references/2"}},key="typed-py-second")
rows=binding.read_publication(client,{"read":"Publication","select":["id","title","occurred","link","fallback"],"sort":[{"field":"id"}]})
print(json.dumps({"replay":first,"second":second,"rows":rows}))
`);
  assert.equal(result.replay.replayed,true);assert.equal(result.second.ok,true);
  assert.deepEqual((await client.read({read:"Publication",select:["id","title","occurred","link","fallback"],sort:[{field:"id"}]})).rows,result.rows);
  assert.equal(typeof result.rows[0].id,wire==="safe"?"number":"string");
  const state=JSON.parse(f.sql("SELECT json_agg(json_build_array(title,to_char(occurred AT TIME ZONE 'UTC','YYYY-MM-DD HH24:MI:SS'),link,fallback) ORDER BY id) FROM ${S}.publication"));
  assert.deepEqual(state,[["first","2026-12-31 03:00:01","https://example.test/references/1",null],["second","2026-12-31 03:00:02","https://example.test/references/2",null]]);
  const invalid=await create(client,{create:"Publication",values:{...values,occurred:"not-time"}},{key:"invalid-time"});
  assert.equal(invalid.code,"WIRE.BAD_VALUE");assert.equal(f.sql("SELECT count(*) FROM ${S}.publication"),"2");
  console.log(JSON.stringify({wire,profile:"managed",fingerprint:f.fingerprint,state,replayed:result.replay.replayed,installedTS:process.env.AIP_INSTALLED_TS_SDK!==undefined,installedPython:process.env.AIP_INSTALLED_PY_SDK!==undefined}));
 }finally{await f.stop();}
});
const adopted=`
resource Registrar { fields { id: Id } }
actor Registrar
resource Ticket {
 fields { id: Id; title: Text(1..30); priority: Int(0..5) default database; memo: Text? default database }
 rows read when true
 expose create { allow actor != null; fields title,priority,memo }
 expose read { select id,title,priority,memo; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
`;
for(const wire of ["decimal","safe"])test("ordinary typed database-default omission sidecar on adopted service ("+wire+")",{timeout:120000},async()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-write-sidecar-adopted-"));
 const suffix=randomUUID().replaceAll("-","").slice(0,20);
 const source="aip_src_"+suffix,schema="aip_deploy_"+suffix,infra="aip_infra_"+createHash("sha256").update(schema).digest("hex").slice(0,52);
 const appPath=join(dir,"app.aip"),config=join(dir,"service.json"),mapping=join(dir,"mapping.json");
 const env={AIP_DEFAULT_TEST_DB:dsn};
 const sql=stmt=>run("psql",["-X","-Atq","-v","ON_ERROR_STOP=1","-d",dsn,"-c",stmt],dir);
 const aip=(...args)=>JSON.parse(run(bin,["service",...args],dir,env));
 let server;let lines;let sourceOwned=false;let deploymentOwned=false;
 try{
  writeFileSync(appPath,adopted);
  assert.equal(sql(`SELECT count(*) FROM pg_namespace WHERE nspname IN ('${source}','${schema}','${infra}')`),"0");
  sql(`BEGIN;CREATE SCHEMA ${source};CREATE TABLE ${source}.registrar(id bigint PRIMARY KEY);CREATE TABLE ${source}.ticket(id bigserial PRIMARY KEY,title text NOT NULL,priority bigint NOT NULL DEFAULT 3,memo text DEFAULT 'factory'); INSERT INTO ${source}.registrar VALUES(1);COMMIT;`);
  sourceOwned=true;
  const idp=join(dir,"idp");mkdirSync(idp,{recursive:true});
  const token=run(process.execPath,[join(root,"product/tools/dev-jwt.mjs"),"--dir",idp,"--subject","registrar"],dir);
  const settings={schema,database_url_env:"AIP_DEFAULT_TEST_DB",listen:"127.0.0.1:0",wire,auth:{issuer:"https://issuer.example",audience:"aip-api",jwks:{kind:"file",path:join(idp,"jwks.json")}}};
  writeFileSync(config,JSON.stringify(settings));
  assert.equal(aip("introspect","--config",config,"--source-schema",source,"--out",join(dir,"draft.aip"),"--mapping-out",mapping).ok,true);
  writeFileSync(config,JSON.stringify({...settings,external_mapping:mapping}));
  const plan=aip("adopt-external",appPath,"--config",config);assert.deepEqual(plan.businessDDL,[]);deploymentOwned=true;
  assert.equal(aip("adopt-external",appPath,"--config",config,"--apply",plan.digest).ok,true);
  assert.equal(aip("provision","--config",config).ok,true);
  assert.equal(aip("principal","--config",config,"bind","--subject","registrar","--actor","1").ok,true);
  const fingerprint=aip("gen",appPath,"--wire",wire,"--out",join(dir,"binding.ts"),"--sdk-import",sdk).fingerprint;
  assert.equal(aip("gen",appPath,"--wire",wire,"--lang","python","--out",join(dir,"binding.py")).fingerprint,fingerprint);
  server=spawn(bin,["service","serve",appPath,"--config",config],{cwd:dir,env:{...process.env,...env},stdio:["ignore","pipe","pipe"]});
  let stderr="";server.stderr.on("data",c=>stderr+=c);lines=createInterface({input:server.stdout});
  const event=await Promise.race([once(lines,"line").then(([l])=>JSON.parse(l)),once(server,"exit").then(()=>{throw Error(stderr)}),new Promise((_,reject)=>setTimeout(()=>reject(Error("startup "+stderr)),20000).unref())]);
  assert.equal(event.event,"listening");assert.equal(event.fingerprint,fingerprint);
  const f={dir,appPath,base:`http://${event.address}`,tokens:{user:token},fingerprint};
  genSidecars(f,wire);const {client,create}=await ts(f);
  const omitted=await create(client,{create:"Ticket",values:{title:"omitted"}},{key:"omit"});assert.equal(omitted.ok,true,JSON.stringify(omitted));
  const explicit=await create(client,{create:"Ticket",values:{title:"explicit",priority:0,memo:null}},{key:"explicit"});assert.equal(explicit.ok,true);
  const result=py(f,"user",`
replay=write.create_ordinary(client,{"create":"Ticket","values":{"title":"omitted"}},key="omit")
second=write.create_ordinary(client,{"create":"Ticket","values":{"title":"py-null","memo":None}},key="py-null")
rows=binding.read_ticket(client,{"read":"Ticket","select":["id","title","priority","memo"],"sort":[{"field":"id"}]})
print(json.dumps({"replay":replay,"second":second,"rows":rows}))
`);
  assert.equal(result.replay.replayed,true);assert.equal(result.second.ok,true);
  const stored=()=>JSON.parse(sql(`SELECT json_agg(json_build_array(title,priority,memo) ORDER BY id) FROM ${source}.ticket`));
  assert.deepEqual(stored(),[["omitted",3,"factory"],["explicit",0,null],["py-null",3,null]]);
  assert.deepEqual((await client.read({read:"Ticket",select:["id","title","priority","memo"],sort:[{field:"id"}]})).rows,result.rows);
  const wrong=await create(client,{create:"Ticket",values:{title:"invalid-null",priority:null}},{key:"invalid-null"});assert.equal(wrong.code,"WIRE.BAD_VALUE",JSON.stringify(wrong));
  assert.deepEqual(stored(),[["omitted",3,"factory"],["explicit",0,null],["py-null",3,null]]);
  console.log(JSON.stringify({wire,profile:"adopted",fingerprint,state:stored(),replayed:result.replay.replayed,installedTS:process.env.AIP_INSTALLED_TS_SDK!==undefined,installedPython:process.env.AIP_INSTALLED_PY_SDK!==undefined}));
 }finally{
  if(server&&server.exitCode===null&&server.signalCode===null){const ended=once(server,"exit");server.kill("SIGTERM");await ended;}
  lines?.close();
  try{if(deploymentOwned)sql(`DROP SCHEMA IF EXISTS ${schema} CASCADE; DROP SCHEMA IF EXISTS ${infra} CASCADE;`);}
  finally{try{if(sourceOwned)sql(`DROP SCHEMA ${source} CASCADE;`);}finally{rmSync(dir,{recursive:true,force:true});}}
 }
});

const identityManaged=`
resource Editor { fields { id: Id } }
actor Editor
resource Folder { fields { id: Uuid } rows read when true }
resource Publication { fields { id: Uuid; title: Text; occurred: Time } rows read when true expose create { allow actor != null; fields title,occurred } }
resource FolderLink { fields { owner: Editor; folder: Folder; occurred: Time } unique owner,folder expose create { allow actor != null; fields owner,folder,occurred } }
`;
for(const wire of ["decimal","safe"])test("ordinary typed Python UUID and id-less create receipts on managed service ("+wire+")",{timeout:120000},async()=>{
 const folder="12345678-1234-1234-1234-123456789abc";
 const f=await startFixture({definition:identityManaged,seed:`INSERT INTO \${S}.editor(id)VALUES(1); INSERT INTO \${S}.folder(id)VALUES('${folder}');`,wire,actors:{user:1},sdkImport:sdk});
 try{
  genSidecars(f,wire);
  const result=py(f,"user",`
publication={"create":"Publication","values":{"title":"journal","occurred":"2026-12-31T03:00:00Z"}}
link={"create":"FolderLink","values":{"owner":${wire==="decimal"?'"1"':'1'},"folder":"${folder}","occurred":"2026-12-31T03:00:00Z"}}
first=write.create_ordinary(client,publication,key="uuid-first")
second=write.create_ordinary(client,link,key="idless-first")
replay=write.create_ordinary(client,link,key="idless-first")
print(json.dumps({"first":first,"second":second,"replay":replay,"pending":client.pending()}))
`);
  assert.equal(result.first.ok,true,JSON.stringify(result));assert.match(result.first.created[0].id,/^[0-9a-f-]{36}$/);
  assert.equal(result.second.ok,true,JSON.stringify(result));assert.deepEqual(result.second.created,[{resource:"FolderLink",id:null}]);
  assert.equal(result.replay.replayed,true);assert.deepEqual(result.replay.created,result.second.created);assert.deepEqual(result.pending,[]);
  assert.equal(f.sql("SELECT count(*) FROM ${S}.publication"),"1");assert.equal(f.sql("SELECT count(*) FROM ${S}.folder_link"),"1");
 }finally{await f.stop();}
});
