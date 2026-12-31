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
 fields { id: Id; title: Text(1..3); memo: Text(1..3)? }
 rows read when true
 expose create { allow actor != null; fields title, memo }
 expose read { select id, title, memo; sort id; budget { rows 30; depth 1; deadline 2s; cost 1000 } }
}
resource Draft {
 fields { id: Id; title: Text; memo: Text?; short: Text(1..3)?; label: Label; done: Bool }
 rows read when true
 transition copyTitle { allow actor != null; from true; to short = title }
 transition copyMemo { allow actor != null; from true; to short = memo }
 transition copyCas { allow actor != null; from done = false; expect done; to short = title }
 transition copyOnce { allow actor != null; from done = false; to short = title, done = true; repeat unchanged }
 transition copyDeny { allow false; from true; to short = title }
 transition publish { allow actor != null; from done = false; to done = true; create Label { title = title; memo = memo } }
 transition revise { allow actor != null; from done = false; to done = true; update Label where id = this.label { title = this.title; memo = this.memo } }
 expose apply copyTitle { target id; bulk maxRows 2 }
 expose apply copyMemo { target id; bulk maxRows 2 }
 expose apply copyCas { target id; bulk maxRows 1 }
 expose apply copyOnce { target id; bulk maxRows 1 }
 expose apply copyDeny { target id; bulk maxRows 1 }
 expose apply publish { target id; bulk maxRows 2 }
 expose apply revise { target id; bulk maxRows 2 }
}
`;
for(const wire of ["decimal","safe"])for(const profile of ["text","varchar"])test("ordinary bounded Text assignment "+profile+" ("+wire+")",{timeout:120000},async()=>{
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
 CREATE TABLE ${source}.label(id bigserial PRIMARY KEY,title ${physical} NOT NULL,memo ${physical});
 CREATE TABLE ${source}.draft(id bigint PRIMARY KEY,title text NOT NULL,memo text,short ${physical},label_id bigint NOT NULL REFERENCES ${source}.label(id),done boolean NOT NULL);
 INSERT INTO ${source}.maker VALUES(1);
 INSERT INTO ${source}.label(id,title,memo) VALUES(100,'old',NULL),(101,'old','ok'),(102,'old',NULL),(103,'old',NULL),(104,'old',NULL),(105,'old',NULL),(106,'old',NULL),(107,'old',NULL),(108,'old',NULL),(109,'old',NULL),(110,'old',NULL),(111,'old',NULL);
 INSERT INTO ${source}.draft VALUES
 (1,'雪🧊a',NULL,NULL,100,false),(2,'snow',NULL,NULL,101,false),
 (3,'ok','é雪🧊',NULL,102,false),(4,'ok','four',NULL,103,false),
 (5,'',NULL,NULL,104,false),(6,'ok','',NULL,105,false),
 (7,'雪',NULL,NULL,106,false),(8,'é','🧊',NULL,107,false),
 (9,'abc ',NULL,NULL,108,false),(10,'xyz ',NULL,NULL,109,false),(11,'qrs ',NULL,NULL,110,false),(12,'x ',NULL,NULL,111,false),(13,'ok',NULL,NULL,111,false),(14,'abc ',NULL,NULL,111,false);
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
 const req=(name,ns)=>({apply:"Draft."+name,target:{ids:ids(ns)}});
 const state=()=>JSON.parse(sql(`SELECT json_build_array((SELECT json_agg(json_build_array(id,short,done) ORDER BY id) FROM ${source}.draft),(SELECT json_agg(json_build_array(id,title,memo) ORDER BY id) FROM ${source}.label))`));
 const action=async(name,ns,key)=>client.apply(req(name,ns),{key});
 const good=await action("copyTitle",[1],"title-valid");assert.equal(good.ok,true,JSON.stringify(good));assert.equal(state()[0][0][1],"雪🧊a");
 const nullMemo=await action("copyMemo",[1],"memo-null");assert.equal(nullMemo.ok,true,JSON.stringify(nullMemo));assert.equal(state()[0][0][1],null);
 const validMemo=await action("copyMemo",[3],"memo-valid");assert.equal(validMemo.ok,true,JSON.stringify(validMemo));assert.equal(state()[0][2][1],"é雪🧊");
 const initial=state();const failures=[];const auditsBefore=sql(`SELECT count(*) FROM ${infra}.aip_audit`);
 assert.equal(sql(`SELECT count(*) FROM information_schema.columns WHERE table_schema='${source}' AND ((table_name='draft' AND column_name='short') OR (table_name='label' AND column_name IN ('title','memo'))) AND character_maximum_length ${profile==="varchar"?"=3":"IS NULL"}`),"3");
 // All fields are ordinary visible business data. Each refused transaction
 // must preserve the whole independent physical state and leave no journal.
 for(const [name,ns,key] of [
   ["copyTitle",[1,2],"title-upper"],["copyTitle",[5],"title-lower"],
   ["copyMemo",[3,4],"memo-upper"],["copyMemo",[6],"memo-lower"],
   ["publish",[1,2],"create-title"],["publish",[3,4],"create-memo"],
   ["revise",[1,2],"update-title"],["revise",[3,4],"update-memo"],
 ]){
   const r=await capture(action(name,ns,key));
   assert.equal(r.ok,false,JSON.stringify(r));
   assert.deepEqual(state(),initial);
   assert.equal(sql(`SELECT count(*) FROM ${schema}.aip_idem WHERE key='${key}'`),"0");
   assert.equal(sql(`SELECT count(*) FROM ${infra}.aip_audit`),auditsBefore);
   const raw=await post("/apply",{request:req(name,ns),key:key+"-raw"});
   assert.equal(raw.code,"WIRE.BAD_VALUE",JSON.stringify(raw));assert.equal(raw.ok,false);
   const sdkCode="WIRE.BAD_VALUE";assert.equal(r.code,sdkCode);
   const py=pythonRun(f,`
from aip_sdk import AipError
try: r=client.apply(json.loads(os.environ["REQUEST"]),key=os.environ["KEY"])
except AipError as error: r={"ok":False,"code":error.code,"thrown":True}
print(json.dumps(r))
`,{env:{REQUEST:JSON.stringify(req(name,ns)),KEY:key+"-py"}});
   assert.equal(py.code,sdkCode);assert.equal(py.ok,false);
   assert.deepEqual(state(),initial);
   assert.equal(sql(`SELECT count(*) FROM ${schema}.aip_idem WHERE key IN ('${key}','${key}-raw','${key}-py')`),"0");
   failures.push({name,key,raw:raw.code,ts:r.code,python:py.code,message:raw.message??raw.msg??"",unchanged:true});
 }
 const pub=await action("publish",[1,3],"publish-valid");assert.equal(pub.ok,true,JSON.stringify(pub));
 const revised=await action("revise",[7,8],"revise-valid");assert.equal(revised.ok,true,JSON.stringify(revised));
 assert.deepEqual(state()[1].filter(r=>r[0]===106||r[0]===107),[[106,"雪",null],[107,"é","🧊"]]);
 const read=pythonRun(f,`
print(json.dumps(binding.read_label(client,{"read":"Label","select":["id","title","memo"],"sort":[{"field":"id"}]})))
`);
 assert.ok(read.some(r=>r.title==="雪🧊a"&&r.memo===null));
 assert.ok(read.some(r=>r.title==="ok"&&r.memo==="é雪🧊"));
 assert.ok(read.some(r=>r.title==="é"&&r.memo==="🧊"));
 const tails=[];
 for(const [name,n,original] of [["copyTitle",9,"abc "],["publish",10,"xyz "],["revise",11,"qrs "]]){
  const key="trailing-"+name,before=state();
  assert.equal(sql(`SELECT char_length(title) FROM ${source}.draft WHERE id=${n}`),"4");
  const r=await capture(action(name,[n],key));
  assert.equal(r.ok,false,JSON.stringify(r));assert.equal(r.code,"WIRE.BAD_VALUE",JSON.stringify(r));
  const raw=await post("/apply",{request:req(name,[n]),key:key+"-raw"});assert.equal(raw.ok,false);assert.equal(raw.code,"WIRE.BAD_VALUE");
  const py=pythonRun(f,`
r=client.apply(json.loads(os.environ["REQUEST"]),key=os.environ["KEY"])
print(json.dumps(r))
`,{env:{REQUEST:JSON.stringify(req(name,[n])),KEY:key+"-py"}});
  assert.equal(py.ok,false);assert.equal(py.code,"WIRE.BAD_VALUE");
  assert.deepEqual(state(),before);
  assert.equal(sql(`SELECT count(*) FROM ${schema}.aip_idem WHERE key IN ('${key}','${key}-raw','${key}-py')`),"0");
  assert.equal(sql(`SELECT count(*) FROM ${infra}.aip_audit WHERE request_key IN ('${key}','${key}-raw','${key}-py')`),"0");
  tails.push({name,source:original,committed:false,code:r.code});
 }
 // Two eligible parents matching one child must be refused by the
 // existing pair-ambiguity decision before raw-domain checks. One parent
 // has an invalid Text source; neither parent nor child may be changed.
 const ambiguousBefore=state(),ambiguousReq=req("revise",[13,14]),ambiguousKey="ambiguous-before-domain";
 const ambiguous=await capture(client.apply(ambiguousReq,{key:ambiguousKey}));
 assert.equal(ambiguous.code,"WIRE.EFFECT_TARGET_MISSING");
 const ambiguousRaw=await post("/apply",{request:ambiguousReq,key:ambiguousKey+"-raw"});
 assert.equal(ambiguousRaw.code,"WIRE.EFFECT_TARGET_MISSING");
 const ambiguousPy=pythonRun(f,`
r=client.apply(json.loads(os.environ["REQUEST"]),key=os.environ["KEY"])
print(json.dumps(r))
`,{env:{REQUEST:JSON.stringify(ambiguousReq),KEY:ambiguousKey+"-py"}});
 assert.equal(ambiguousPy.code,"WIRE.EFFECT_TARGET_MISSING");
 assert.deepEqual(state(),ambiguousBefore);
 assert.equal(sql(`SELECT count(*) FROM ${schema}.aip_idem WHERE key IN ('${ambiguousKey}','${ambiguousKey}-raw','${ambiguousKey}-py')`),"0");
 assert.equal(sql(`SELECT count(*) FROM ${infra}.aip_audit WHERE request_key IN ('${ambiguousKey}','${ambiguousKey}-raw','${ambiguousKey}-py')`),"0");
 // Domain check follows the original judge: stale CAS and denied
 // transition must not report the source length, even for an invalid copy.
 const before=state();
 const stale=await capture(client.apply({...req("copyCas",[9]),expect:{done:true}},{key:"stale-before-domain"}));
 assert.equal(stale.code,"WIRE.CONFLICT");
 const denied=await capture(action("copyDeny",[9],"denied-before-domain"));assert.equal(denied.code,"WIRE.FORBIDDEN");
 assert.deepEqual(state(),before);
 const cas=await capture(client.apply({...req("copyCas",[9]),expect:{done:false}},{key:"cas-domain"}));assert.equal(cas.code,"WIRE.BAD_VALUE");
 assert.deepEqual(state(),before);
 const firstCopy=await action("copyOnce",[12],"valid-trailing-space");assert.equal(firstCopy.ok,true,JSON.stringify(firstCopy));
 assert.deepEqual(firstCopy.changed,[id(12)]);assert.equal(sql(`SELECT char_length(short) FROM ${source}.draft WHERE id=12`),"2");
 assert.equal(sql(`SELECT short = 'x ' FROM ${source}.draft WHERE id=12`),"t");
 const noop=await action("copyOnce",[12],"valid-repeat");assert.equal(noop.ok,true,JSON.stringify(noop));assert.deepEqual(noop.unchanged,[id(12)]);
 assert.equal(sql(`SELECT count(*) FROM ${infra}.aip_audit WHERE request_key='valid-repeat'`),"0");
 assert.equal(sql(`SELECT count(*) FROM ${schema}.aip_idem WHERE key IN ('stale-before-domain','denied-before-domain','cas-domain')`),"0");
 console.log(JSON.stringify({wire,profile,fingerprint,failures,tails,ambiguityBeforeDomain:true,casAndDeniedPrecedence:true,validRepeat:true}));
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
