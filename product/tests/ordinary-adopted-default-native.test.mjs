// Ordinary adopted PostgreSQL default precedence: explicit null is not omission.
// Disposable uniquely named schemas only, no new database or external data.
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
const root=resolve(import.meta.dirname,"../..");
const bin=resolve(process.env.AIP_BIN??join(root,"target/debug/aip"));
const dsn=requireTestDatabase().raw;
const definition=`
actor Reader
resource Reader { fields { id: Id } rows read when true }
resource Draft {
  fields { id: Id; title: Text; memo: Text? }
  rows read when true
  expose compose { bulk maxRows 1; create Label from title, memo }
}
resource Label {
  fields { id: Id; title: Text; memo: Text? default database }
  rows read when true
  expose create { allow actor != null; fields title, memo }
  expose read { select id, title, memo; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
`;
test("adopted nullable database defaults distinguish omission, null and linked values",{timeout:120000},async()=>{
const here=mkdtempSync(join(tmpdir(),"aip-adopted-default-"));
const suffix=randomUUID().replaceAll("-","").slice(0,20);
const env={AIP_DEFAULT_TEST_DB:dsn};
const source="aip_src_"+suffix;
const schema="aip_deploy_"+suffix;
const infra="aip_infra_"+createHash("sha256").update(schema).digest("hex").slice(0,52);
const config=join(here,"service.json"), app=join(here,"labels.aip"), mapping=join(here,"mapping.json");
function run(cmd,args,extra={}) {
 const r=spawnSync(cmd,args,{cwd:here,env:{...process.env,...extra},encoding:"utf8",timeout:60000});
 assert.equal(r.status,0,`${cmd}\n${r.stdout}\n${r.stderr}`);return r.stdout.trim();
}
const sql=stmt=>run("psql",["-X","-Atq","-v","ON_ERROR_STOP=1","-d",dsn,"-c",stmt]);
const aip=(...a)=>JSON.parse(run(bin,["service",...a],env));
let server;let lines;let createdSource=false;let deploymentAttempted=false;
try {
 writeFileSync(app,definition);
 assert.equal(sql(`SELECT count(*) FROM pg_namespace WHERE nspname IN ('${source}','${schema}','${infra}')`),"0");
 sql(`BEGIN; CREATE SCHEMA ${source}; CREATE TABLE ${source}.reader(id bigint PRIMARY KEY);
 CREATE TABLE ${source}.draft(id bigserial PRIMARY KEY,title text NOT NULL,memo text NULL);
 CREATE TABLE ${source}.label(id bigserial PRIMARY KEY,title text NOT NULL,memo text DEFAULT 'factory memo');
 INSERT INTO ${source}.reader VALUES(1);
 INSERT INTO ${source}.draft(id,title,memo) VALUES (1,'compose omit','source ignored'),(2,'compose null',NULL),(3,'compose value','linked memo'); COMMIT;`);
 createdSource=true;
 const idp=join(here,"idp");mkdirSync(idp,{recursive:true});
 const token=run(process.execPath,[join(root,"product/tools/dev-jwt.mjs"),"--dir",idp,"--subject","reader"]);
 const settings={schema,database_url_env:"AIP_DEFAULT_TEST_DB",listen:"127.0.0.1:0",wire:"decimal",auth:{issuer:"https://issuer.example",audience:"aip-api",jwks:{kind:"file",path:join(idp,"jwks.json")}}};
 writeFileSync(config,JSON.stringify(settings));
 assert.equal(aip("introspect","--config",config,"--source-schema",source,"--out",join(here,"draft.aip"),"--mapping-out",mapping).ok,true);
 assert.match(readFileSync(join(here,"draft.aip"),"utf8"),/memo: Text\? default database/u);
 writeFileSync(config,JSON.stringify({...settings,external_mapping:mapping}));
 const plan=aip("adopt-external",app,"--config",config);assert.deepEqual(plan.businessDDL,[]);
 deploymentAttempted=true;
 assert.equal(aip("adopt-external",app,"--config",config,"--apply",plan.digest).ok,true);
 assert.equal(aip("provision","--config",config).ok,true);
 assert.equal(aip("principal","--config",config,"bind","--subject","reader","--actor","1").ok,true);
 const fingerprint=aip("gen",app,"--wire","decimal","--out",join(here,"binding.ts"),"--sdk-import",join(root,"product/sdk/index.ts")).fingerprint;
 server=spawn(bin,["service","serve",app,"--config",config],{cwd:here,env:{...process.env,...env},stdio:["ignore","pipe","pipe"]});
 let stderr="";server.stderr.on("data",c=>stderr+=c);
 lines=createInterface({input:server.stdout});
 const event=await Promise.race([once(lines,"line").then(([l])=>JSON.parse(l)),once(server,"exit").then(()=>{throw Error(stderr)}),new Promise((_,reject)=>setTimeout(()=>reject(Error("startup "+stderr)),20000).unref())]);
 assert.equal(event.event,"listening");assert.equal(event.fingerprint,fingerprint);
 const base=`http://${event.address}`;
 const post=async(path,body)=>{const r=await fetch(base+path,{method:"POST",headers:{"content-type":"application/json",authorization:"Bearer "+token,"x-aip-contract":fingerprint},body:JSON.stringify(body)});return r.json();};
 const create=(key,values)=>post("/apply",{key,request:{atomic:[{create:"Label",values}]}});
 const compose=(n,linked)=>post("/apply",{key:"compose-label-"+n,request:{compose:"Draft",targets:{ids:[String(n)]},steps:[{create:"Label",values:{title:{item:"title"},...(linked?{memo:{item:"memo"}}:{})}}]}});
 const expected=[];
 const stored=()=>JSON.parse(sql(`SELECT COALESCE(json_agg(json_build_array(title,memo) ORDER BY id),'[]'::json) FROM ${source}.label`));
 const read=async()=>{const r=await post("/read",{query:{read:"Label",select:["title","memo"],sort:[{field:"id",dir:"asc"}]}});assert.equal(r.ok,true,JSON.stringify(r));return r.rows.map(r=>[r.title,r.memo]);};
 for(const [label,write,memo] of [
 ["direct omit",()=>create("direct-omit",{title:"direct omit"}),"factory memo"],
 ["direct null",()=>create("direct-null",{title:"direct null",memo:null}),null],
 ["direct value",()=>create("direct-value",{title:"direct value",memo:"assigned memo"}),"assigned memo"],
 ["compose omit",()=>compose(1,false),"factory memo"],
 ["compose null",()=>compose(2,true),null],
 ["compose value",()=>compose(3,true),"linked memo"],
 ]){
  const r=await write();assert.equal(r.ok,true,JSON.stringify({label,r}));
  expected.push([label,memo]);assert.deepEqual(stored(),expected);assert.deepEqual(await read(),expected);
  console.log(JSON.stringify({label,receipt:r,persisted:stored()}));
 }
 console.log(JSON.stringify({fingerprint,expected}));
} finally {
 if(server&&server.exitCode===null&&server.signalCode===null){const ended=once(server,"exit");server.kill("SIGTERM");await ended;}
 lines?.close();
 try {
  if(deploymentAttempted)sql(`DROP SCHEMA IF EXISTS ${schema} CASCADE; DROP SCHEMA IF EXISTS ${infra} CASCADE;`);
 } finally {
  try { if(createdSource)sql(`DROP SCHEMA ${source} CASCADE;`); }
  finally {rmSync(here,{recursive:true,force:true});}
 }
}
});
