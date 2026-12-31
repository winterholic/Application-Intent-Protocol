// Ordinary logical bounded dynamic Text under adopted TEXT and matching VARCHAR(3).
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
import {pythonRun,tsClient} from "./final-support.mjs";
const definition=`
resource Maker { fields { id: Id } }
actor Maker
resource Label {
 fields { id: Id; title: Text(1..3); amount: Int(0..5); note: Text(1..3)?; rating: Int(0..5)? }
 rows read when true
 expose create { allow actor != null; fields title, amount, note, rating }
 expose read { select id, title, amount, note, rating; sort id; budget { rows 30; depth 1; deadline 2s; cost 1000 } }
}
resource Draft {
 fields { id: Id; title: Text; amount: Int; note: Text?; rating: Int?; done: Bool }
 rows read when true
 expose read { select id, title, amount, note, rating, done; sort id; budget { rows 30; depth 1; deadline 2s; cost 1000 } }
 transition mark { allow actor != null; from done = false; to done = true }
 expose apply mark { target id; bulk maxRows 2 }
 expose compose { bulk maxRows 2; transitions mark; create Label from title, amount, note, rating }
}
`;
for(const wire of ["decimal","safe"])for(const profile of ["text","varchar"])test("ordinary bounded compose copied values "+profile+" ("+wire+")",{timeout:120000},async()=>{
const here=mkdtempSync(join(tmpdir(),"aip-adopted-default-"));
const physical=profile==="varchar"?"varchar(3)":"text";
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
 CREATE TABLE ${source}.maker(id bigint PRIMARY KEY);
 CREATE TABLE ${source}.label(id bigserial PRIMARY KEY,title ${physical} NOT NULL,amount bigint NOT NULL,note ${physical},rating bigint);
 CREATE TABLE ${source}.draft(id bigint PRIMARY KEY,title text NOT NULL,amount bigint NOT NULL,note text,rating bigint,done boolean NOT NULL);
 INSERT INTO ${source}.maker VALUES(1);
 INSERT INTO ${source}.draft VALUES
 (1,'雪🧊a',5,NULL,NULL,false),(2,'four',3,NULL,0,false),(3,'ok',7,NULL,1,false),
 (4,'ok',2,'four',2,false),(5,'ok',3,NULL,6,false),(6,'',3,NULL,NULL,false),
 (7,'ok',-1,NULL,NULL,false),(8,'ok',3,'',NULL,false),(9,'ok',3,NULL,-1,false),
 (10,'é',0,'雪',5,false),(11,'too long',99,'too long',99,false),
 (12,'abc ',2,NULL,NULL,false),(13,'ok',2,'xyz ',NULL,false),(14,'x ',2,'y ',NULL,false);
 COMMIT;`);
 createdSource=true;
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
 const base=`http://${event.address}`;
 assert.equal(aip("gen",app,"--wire",wire,"--lang","python","--out",join(here,"binding.py")).fingerprint,fingerprint);
 const f={dir:here,base,tokens:{user:token}};
 const post=async(path,body)=>{const r=await fetch(base+path,{method:"POST",headers:{"content-type":"application/json",authorization:"Bearer "+token,"x-aip-contract":fingerprint},body:JSON.stringify(body)});return r.json();};
 const client=await tsClient(f);
 const capture=async promise=>{try{return await promise;}catch(error){return {ok:false,code:error.code,thrown:true};}};
 const id=n=>wire==="safe"?n:String(n), ids=ns=>ns.map(id);
 const itemValues={title:{item:"title"},amount:{item:"amount"},note:{item:"note"},rating:{item:"rating"}};
 const request=(ns,values=itemValues)=>({compose:"Draft",targets:{ids:ids(ns)},steps:[{transition:"mark"},{create:"Label",values}]});
 const state=()=>JSON.parse(sql(`SELECT json_build_array((SELECT json_agg(json_build_array(id,done) ORDER BY id) FROM ${source}.draft),(SELECT COALESCE(json_agg(json_build_array(title,amount,note,rating) ORDER BY id),'[]'::json) FROM ${source}.label),(SELECT count(*) FROM ${infra}.aip_audit))`));
 const initial=state();
 const failures=[];
 assert.equal(sql(`SELECT count(*) FROM information_schema.columns WHERE table_schema='${source}' AND table_name='label' AND column_name IN ('title','note') AND character_maximum_length ${profile==="varchar"?"=3":"IS NULL"}`),"2");
 for(const [ns,key] of [
   [[1,2],"title-high"],[[1,3],"amount-high"],[[1,4],"note-high"],[[1,5],"rating-high"],
   [[1,6],"title-low"],[[1,7],"amount-low"],[[1,8],"note-low"],[[1,9],"rating-low"]
 ]){
   const r=await capture(client.compose(request(ns),{key}));
   assert.equal(r.ok,false,JSON.stringify(r));assert.deepEqual(state(),initial);
   assert.equal(sql(`SELECT count(*) FROM ${schema}.aip_idem WHERE key='${key}'`),"0");
   assert.equal(sql(`SELECT count(*) FROM ${infra}.aip_audit WHERE request_key='${key}'`),"0");
   const raw=await post("/apply",{request:request(ns),key:key+"-raw"});assert.equal(raw.ok,false);assert.equal(raw.code,"WIRE.BAD_VALUE",JSON.stringify(raw));
   const sdkCode="WIRE.BAD_VALUE";assert.equal(r.code,sdkCode);
   const py=pythonRun(f,`
from aip_sdk import AipError
q=json.loads(os.environ["REQUEST"])
try: r=client.compose(q["compose"],q["targets"]["ids"],q["steps"],key=os.environ["KEY"])
except AipError as error: r={"ok":False,"code":error.code,"thrown":True}
print(json.dumps(r))
`,{env:{REQUEST:JSON.stringify(request(ns)),KEY:key+"-py"}});
   assert.equal(py.code,sdkCode);assert.equal(py.ok,false);assert.deepEqual(state(),initial);
   assert.equal(sql(`SELECT count(*) FROM ${schema}.aip_idem WHERE key IN ('${key}','${key}-raw','${key}-py')`),"0");
   failures.push({key,raw:raw.code,ts:r.code,python:py.code,message:raw.message??raw.msg??"",unchanged:true});
 }
 const success=await client.compose(request([1,10]),{key:"valid-pair"});assert.equal(success.ok,true,JSON.stringify(success));
 assert.deepEqual(state()[1],[["雪🧊a",5,null,null],["é",0,"雪",5]]);
 const override=await client.compose(request([11],{title:{const:"ok"},amount:{const:2}}),{key:"valid-const-override"});assert.equal(override.ok,true,JSON.stringify(override));
 assert.deepEqual(state()[1],[["雪🧊a",5,null,null],["é",0,"雪",5],["ok",2,null,null]]);
 const replay=pythonRun(f,`
ids=[1,10] if binding.ID_WIRE=="safe-number-v13" else ["1","10"]
steps=[{"transition":"mark"},{"create":"Label","values":{"title":{"item":"title"},"amount":{"item":"amount"},"note":{"item":"note"},"rating":{"item":"rating"}}}]
r=client.compose("Draft",ids,steps,key="valid-pair")
rows=binding.read_label(client,{"read":"Label","select":["title","amount","note","rating"],"sort":[{"field":"id"}]})
print(json.dumps({"replay":r,"rows":rows}))
`);
 assert.equal(replay.replay.replayed,true);assert.deepEqual(replay.rows.map(r=>[r.title,r.amount,r.note,r.rating]),state()[1]);
 assert.deepEqual(state()[0].filter(r=>r[1]),[[1,true],[10,true],[11,true]]);
 assert.equal(state()[2],6);
 const tails=[];
 for(const [n,column,original] of [[12,"title","abc "],[13,"note","xyz "]]){
  const key="trailing-"+column,before=state();assert.equal(sql(`SELECT char_length(${column}) FROM ${source}.draft WHERE id=${n}`),"4");
  const r=await capture(client.compose(request([n]),{key}));
  assert.equal(r.ok,false,JSON.stringify(r));assert.equal(r.code,"WIRE.BAD_VALUE",JSON.stringify(r));
  const raw=await post("/apply",{request:request([n]),key:key+"-raw"});assert.equal(raw.ok,false);assert.equal(raw.code,"WIRE.BAD_VALUE");
  const py=pythonRun(f,`
q=json.loads(os.environ["REQUEST"])
r=client.compose(q["compose"],q["targets"]["ids"],q["steps"],key=os.environ["KEY"])
print(json.dumps(r))
`,{env:{REQUEST:JSON.stringify(request([n])),KEY:key+"-py"}});
  assert.equal(py.ok,false);assert.equal(py.code,"WIRE.BAD_VALUE");
  assert.deepEqual(state(),before);
  assert.equal(sql(`SELECT count(*) FROM ${schema}.aip_idem WHERE key IN ('${key}','${key}-raw','${key}-py')`),"0");
  assert.equal(sql(`SELECT count(*) FROM ${infra}.aip_audit WHERE request_key IN ('${key}','${key}-raw','${key}-py')`),"0");
  tails.push({column,source:original,committed:false,code:r.code});
 }
 const spaces=await client.compose(request([14]),{key:"valid-trailing-spaces"});assert.equal(spaces.ok,true,JSON.stringify(spaces));
 assert.equal(sql(`SELECT count(*) FROM ${source}.label WHERE title='x ' AND note='y ' AND char_length(title)=2 AND char_length(note)=2`),"1");
 console.log(JSON.stringify({wire,profile,fingerprint,failures,tails,replayed:replay.replay.replayed,validSpaces:true}));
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
