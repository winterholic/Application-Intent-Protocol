// Existing empty internal effects plus ordinary numeric input composition.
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
resource Member { fields { id: Id } }
actor Member
resource Receipt {
  fields { id: Id; units: Int(0..5) default database; memo: Text? }
  rows read when true
  expose read { select id, units, memo; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
resource BlankDraft { fields { id: Uuid; note: Text? } }
resource LabelReceipt { fields { id: Id; label: Text } }
resource WorkUnit {
  fields { id: Id; label: Text; done: Bool }
  rows read when true
  transition complete {
    allow actor != null; from done = false; to done = true; repeat unchanged
    create Receipt {}
    create BlankDraft {}
    create LabelReceipt { label = label }
  }
  transition labelOnly { allow actor != null; from done = false; to done = true; create LabelReceipt { label = label } }
  transition verify { allow actor != null; from done = false; to done = true }
  expose apply complete { target id; bulk maxRows 3 }
  expose apply labelOnly { target id; bulk maxRows 1 }
  expose apply verify { target id; bulk maxRows 1 }
  expose compose { bulk maxRows 2; transitions complete }
}
resource Sample {
  fields { id: Id; quantity: Int(1..2); level: Int(0..5) default database; memo: Text? }
}
resource Meter {
  fields { id: Id; available: Int(0..10) }
  rows read when true
  transition record {
    input { qty: Int(1..3) }
    allow actor != null; from available >= input.qty; to available = available - input.qty
    create Sample { quantity = input.qty }
  }
  expose apply record { target id; bulk maxRows 1 }
}
`;
for(const wire of ["decimal","safe"])test("ordinary internal default composition ("+wire+")",{timeout:120000},async()=>{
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
 CREATE TABLE ${source}.member(id bigint PRIMARY KEY);
 CREATE TABLE ${source}.receipt(id bigserial PRIMARY KEY,units bigint NOT NULL DEFAULT 0,memo text);
 CREATE TABLE ${source}.blank_draft(id uuid PRIMARY KEY DEFAULT gen_random_uuid(),note text);
 CREATE TABLE ${source}.label_receipt(id bigserial PRIMARY KEY,label text NOT NULL);
 CREATE TABLE ${source}.work_unit(id bigint PRIMARY KEY,label text NOT NULL,done boolean NOT NULL);
 CREATE TABLE ${source}.sample(id bigserial PRIMARY KEY,quantity bigint NOT NULL,level bigint NOT NULL DEFAULT 0,memo text);
 CREATE TABLE ${source}.meter(id bigint PRIMARY KEY,available bigint NOT NULL);
 INSERT INTO ${source}.member VALUES(1);
 INSERT INTO ${source}.work_unit SELECT n,'unit-'||n,false FROM generate_series(1,8)n;
 INSERT INTO ${source}.meter VALUES(1,4); COMMIT;`);
 createdSource=true;
 const idp=join(here,"idp");mkdirSync(idp,{recursive:true});
 const token=run(process.execPath,[join(root,"product/tools/dev-jwt.mjs"),"--dir",idp,"--subject","member"]);
 const settings={schema,database_url_env:"AIP_DEFAULT_TEST_DB",listen:"127.0.0.1:0",wire,auth:{issuer:"https://issuer.example",audience:"aip-api",jwks:{kind:"file",path:join(idp,"jwks.json")}}};
 writeFileSync(config,JSON.stringify(settings));
 assert.equal(aip("introspect","--config",config,"--source-schema",source,"--out",join(here,"draft.aip"),"--mapping-out",mapping).ok,true);
 assert.match(readFileSync(join(here,"draft.aip"),"utf8"),/units: Int default database/u);
 writeFileSync(config,JSON.stringify({...settings,external_mapping:mapping}));
 const plan=aip("adopt-external",app,"--config",config);assert.deepEqual(plan.businessDDL,[]);
 deploymentAttempted=true;
 assert.equal(aip("adopt-external",app,"--config",config,"--apply",plan.digest).ok,true);
 assert.equal(aip("provision","--config",config).ok,true);
 assert.equal(aip("principal","--config",config,"bind","--subject","member","--actor","1").ok,true);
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
 const id=n=>wire==="safe"?n:String(n), ids=ns=>ns.map(id);
 const req=(name,ns)=>({apply:"WorkUnit."+name,target:{ids:ids(ns)}});
 const state=()=>JSON.parse(sql(`SELECT json_build_array((SELECT count(*) FROM ${source}.work_unit WHERE done),(SELECT count(*) FROM ${source}.receipt WHERE units=0 AND memo IS NULL),(SELECT count(*) FROM ${source}.receipt),(SELECT count(DISTINCT id) FROM ${source}.blank_draft WHERE note IS NULL),(SELECT COALESCE(json_agg(label ORDER BY label),'[]'::json) FROM ${source}.label_receipt),(SELECT available FROM ${source}.meter),(SELECT COALESCE(json_agg(json_build_array(quantity,level,memo) ORDER BY id),'[]'::json) FROM ${source}.sample))`));
 const expected=(n,done,labels,available=4,samples=[])=>[done,n,n,n,labels.map(x=>"unit-"+x).sort(),available,samples];
 const check=(...args)=>assert.deepEqual(state(),expected(...args));
 const direct=async(name,ns,key)=>{const r=await client.apply(req(name,ns),{key});assert.equal(r.ok,true,JSON.stringify(r));return r};
 check(0,0,[]);
 await direct("labelOnly",[8],"nonempty");check(0,1,[8]);
 const first=await direct("complete",[1,2],"complete");
 assert.deepEqual(first.changed,ids([1,2]));check(2,3,[1,2,8]);
 const replay=pythonRun(f,`
ids=[1,2] if binding.ID_WIRE=="safe-number-v13" else ["1","2"]
print(json.dumps(binding.apply_work_unit_complete(client,{"ids":ids},key="complete")))
`);
 assert.equal(replay.replayed,true);assert.deepEqual(replay.changed,ids([1,2]));check(2,3,[1,2,8]);
 const repeat=await direct("complete",[1,2],"repeat");assert.deepEqual(repeat.changed,[]);assert.deepEqual(repeat.unchanged,ids([1,2]));check(2,3,[1,2,8]);
 const apply=async(key,request)=>(await post("/apply",{key,request}));
 const bundled=await apply("bundle",{atomic:[req("complete",[3,4])]});assert.equal(bundled.ok,true,JSON.stringify(bundled));check(4,5,[1,2,3,4,8]);
 const composed=await apply("compose",{compose:"WorkUnit",targets:{ids:ids([5])},steps:[{transition:"complete"}]});assert.equal(composed.ok,true,JSON.stringify(composed));check(5,6,[1,2,3,4,5,8]);
 const rolled=await apply("rollback",{atomic:[req("complete",[6]),req("verify",[1])]});assert.equal(rolled.code,"WIRE.INVALID_STATE",JSON.stringify(rolled));check(5,6,[1,2,3,4,5,8]);
 assert.equal(sql(`SELECT count(*) FROM ${schema}.aip_idem WHERE key='rollback'`),"0");
 await direct("complete",[6,7],"finish");check(7,8,[1,2,3,4,5,6,7,8]);
 const read=await post("/read",{query:{read:"Receipt",select:["units","memo"],sort:[{field:"id"}]}});assert.equal(read.ok,true,JSON.stringify(read));assert.deepEqual(read.rows,Array.from({length:7},()=>({units:0,memo:null})));
 const typedRows=pythonRun(f,`
print(json.dumps(binding.read_receipt(client,{"read":"Receipt","select":["units","memo"],"sort":[{"field":"id"}]})))
`);assert.deepEqual(typedRows,read.rows);
 assert.equal(sql(`SELECT count(DISTINCT id) FROM ${source}.receipt`),"7");
 assert.equal(sql(`SELECT count(*) FROM ${source}.blank_draft`),"7");
 const qty=n=>({apply:"Meter.record",target:{ids:ids([1])},input:{qty:n}});
 const bad=await client.apply(qty(3),{key:"sample-bad"});assert.equal(bad.code,"WIRE.BAD_VALUE",JSON.stringify(bad));check(7,8,[1,2,3,4,5,6,7,8]);
 assert.equal(sql(`SELECT count(*) FROM ${schema}.aip_idem WHERE key='sample-bad'`),"0");
 const good=pythonRun(f,`
id=1 if binding.ID_WIRE=="safe-number-v13" else "1"
print(json.dumps(binding.apply_meter_record(client,{"ids":[id]},input={"qty":2},key="sample-good")))
`);
 assert.equal(good.ok,true,JSON.stringify(good));assert.deepEqual(good.changed,ids([1]));check(7,8,[1,2,3,4,5,6,7,8],2,[[2,0,null]]);
 const after=await client.apply(qty(2),{key:"sample-good"});assert.equal(after.replayed,true);check(7,8,[1,2,3,4,5,6,7,8],2,[[2,0,null]]);
 console.log(JSON.stringify({wire,fingerprint,state:state(),replay:replay.replayed,numericReplay:after.replayed}));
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
