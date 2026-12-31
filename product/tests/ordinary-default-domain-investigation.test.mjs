// Ordinary adopted PostgreSQL default precedence: explicit null is not omission.
// Disposable uniquely named schemas only, no new database or external data.
import assert from "node:assert/strict";
import {spawn,spawnSync} from "node:child_process";
import {once} from "node:events";
import {createInterface} from "node:readline";
import {writeFileSync,readFileSync,mkdirSync,mkdtempSync,rmSync} from "node:fs";
import {randomUUID,createHash} from "node:crypto";
import {tsClient,pythonRun} from "./final-support.mjs";
import {tmpdir} from "node:os";
import {test} from "node:test";
import {requireTestDatabase} from "../test-support/postgres-guard.mjs";
import {join,resolve} from "node:path";
const root=resolve(import.meta.dirname,"../..");
const bin=resolve(process.env.AIP_BIN??join(root,"target/debug/aip"));
const dsn=requireTestDatabase().raw;
const definition=`
resource Author { fields { id: Id } }
actor Author
resource Card {
 fields { id: Id; title: Text(1..3) default database; amount: Int(0..5) default database; note: Text(1..3)? default database }
 rows read when true
 expose create { allow actor != null; fields title, amount, note }
 expose read { select id, title, amount, note; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
resource Factory {
 fields { id: Id; completed: Bool }
 rows read when true
 transition produce { allow actor != null; from completed = false; to completed = true; create Card {} }
 expose apply produce { target id; bulk maxRows 2 }
}
`;
for(const wire of ["decimal","safe"])test("ordinary database default declared domain ("+wire+")",{timeout:120000},async()=>{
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
 sql(`BEGIN; CREATE SCHEMA ${source};
 CREATE TABLE ${source}.author(id bigint PRIMARY KEY);
 CREATE TABLE ${source}.card(id bigserial PRIMARY KEY,title text DEFAULT 'four' NOT NULL,amount bigint DEFAULT 7 NOT NULL,note text DEFAULT 'long');
 CREATE TABLE ${source}.factory(id bigint PRIMARY KEY,completed boolean NOT NULL);
 INSERT INTO ${source}.author VALUES(1);
 INSERT INTO ${source}.factory VALUES(1,false),(2,false);
 COMMIT;`);
 createdSource=true;
 const idp=join(here,"idp");mkdirSync(idp,{recursive:true});
 const token=run(process.execPath,[join(root,"product/tools/dev-jwt.mjs"),"--dir",idp,"--subject","author"]);
 const settings={schema,database_url_env:"AIP_DEFAULT_TEST_DB",listen:"127.0.0.1:0",wire,auth:{issuer:"https://issuer.example",audience:"aip-api",jwks:{kind:"file",path:join(idp,"jwks.json")}}};
 writeFileSync(config,JSON.stringify(settings));
 assert.equal(aip("introspect","--config",config,"--source-schema",source,"--out",join(here,"draft.aip"),"--mapping-out",mapping).ok,true);
 assert.match(readFileSync(join(here,"draft.aip"),"utf8"),/title: Text default database/u);
 writeFileSync(config,JSON.stringify({...settings,external_mapping:mapping}));
 const plan=aip("adopt-external",app,"--config",config);assert.deepEqual(plan.businessDDL,[]);
 deploymentAttempted=true;
 assert.equal(aip("adopt-external",app,"--config",config,"--apply",plan.digest).ok,true);
 assert.equal(aip("provision","--config",config).ok,true);
 assert.equal(aip("principal","--config",config,"bind","--subject","author","--actor","1").ok,true);
 const fingerprint=aip("gen",app,"--wire",wire,"--out",join(here,"binding.ts"),"--sdk-import",join(root,"product/sdk/index.ts")).fingerprint;
 server=spawn(bin,["service","serve",app,"--config",config],{cwd:here,env:{...process.env,...env},stdio:["ignore","pipe","pipe"]});
 let stderr="";server.stderr.on("data",c=>stderr+=c);
 lines=createInterface({input:server.stdout});
 const event=await Promise.race([once(lines,"line").then(([l])=>JSON.parse(l)),once(server,"exit").then(()=>{throw Error(stderr)}),new Promise((_,reject)=>setTimeout(()=>reject(Error("startup "+stderr)),20000).unref())]);
 assert.equal(event.event,"listening");assert.equal(event.fingerprint,fingerprint);
 const base=`http://${event.address}`;
 const post=async(path,body)=>{const r=await fetch(base+path,{method:"POST",headers:{"content-type":"application/json",authorization:"Bearer "+token,"x-aip-contract":fingerprint},body:JSON.stringify(body)});return r.json();};
 const id=n=>wire==="safe"?n:String(n);
 const create=(key,values)=>post("/apply",{key,request:{atomic:[{create:"Card",values}]}});
 const state=()=>JSON.parse(sql(`SELECT json_build_array((SELECT COALESCE(json_agg(json_build_array(title,amount,note) ORDER BY id),'[]'::json) FROM ${source}.card),(SELECT json_agg(completed ORDER BY id) FROM ${source}.factory))`));
 const valid=await create("valid-override",{title:"雪🧊a",amount:2,note:null});assert.equal(valid.ok,true,JSON.stringify(valid));assert.deepEqual(state(),[[["雪🧊a",2,null]],[false,false]]);
 const control=await create("invalid-explicit",{title:"four",amount:2,note:null});assert.equal(control.code,"WIRE.BAD_VALUE",JSON.stringify(control));assert.deepEqual(state(),[[["雪🧊a",2,null]],[false,false]]);
 assert.equal(aip("gen",app,"--wire",wire,"--lang","python","--out",join(here,"binding.py")).fingerprint,fingerprint);
 const omitted=await create("omitted-all",{});
 const internal=await post("/apply",{key:"internal-default",request:{apply:"Factory.produce",target:{ids:[id(1),id(2)]}}});
 const raw=await post("/read",{query:{read:"Card",select:["title","amount","note"],sort:[{field:"id"}]}});
 const f={dir:here,base,tokens:{user:token}};
 const py=pythonRun(f,`
try:
 rows=binding.read_card(client,{"read":"Card","select":["title","amount","note"],"sort":[{"field":"id"}]})
 print(json.dumps({"ok":True,"rows":rows}))
except Exception as exc:
 print(json.dumps({"ok":False,"class":type(exc).__name__,"message":str(exc)}))
`);
 const client=await tsClient(f);
 let typed;
 try{typed=await client.read({read:"Card",select:["title","amount","note"],sort:[{field:"id"}]});}catch(e){typed={error:String(e)};}
 console.log(JSON.stringify({wire,fingerprint,omitted,internal,raw,typed,py,state:state()}));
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
