// Explicit independent local two-binary upgrade/rollback proof. Both binaries
// are required and must have different bytes; do not substitute this for the
// full prior-release Worker upgrade drill or its existing RC gate.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {spawn,spawnSync} from "node:child_process";
import {once} from "node:events";
import {createHash} from "node:crypto";
import {readFileSync,realpathSync,writeFileSync} from "node:fs";
import {isAbsolute,join} from "node:path";
import {connect} from "../../sdk/index.ts";

const oldBin=process.env.AIP_OLD_BIN,newBin=process.env.AIP_BIN;
assert.ok(oldBin&&newBin&&isAbsolute(oldBin)&&isAbsolute(newBin),"explicit absolute AIP_OLD_BIN and AIP_BIN required");
assert.notEqual(realpathSync(oldBin),realpathSync(newBin),"must be two separate executables");
const hash=p=>createHash("sha256").update(readFileSync(p)).digest("hex");
const oldHash=hash(oldBin),newHash=hash(newBin);
assert.notEqual(oldHash,newHash,"distinct binary contents required");
process.env.AIP_BIN=oldBin; // fixture's existing exact binary selection.
const {binary,root,run,psql,startFixture,cleanupTemp}=await import("../../test-support/service-fixture.mjs");
assert.equal(binary,oldBin);
assert.equal(run(oldBin,["--version"]), "aip 1.0.0");
assert.equal(run(newBin,["--version"]), "aip 1.0.0");
const sdk=join(root,"product/sdk/index.ts");
const original=`
resource Technician { fields { id: Id } }
actor Technician
resource Calibration {
 fields { id: Id; technician: Technician; measured: Int(0..100); confirmed: Bool }
 rows read when technician = actor
 expose read { select id,measured,confirmed; sort id; budget { rows 20; depth 1; deadline 1s; cost 100 } }
 transition confirm { from confirmed = false; to confirmed = true; allow technician = actor; repeat unchanged }
 expose apply confirm { target id; bulk maxRows 1 }
}
`;
const revised=original.replace("confirmed: Bool }","confirmed: Bool; annotation: Text(1..50)? }")
 .replace("select id,measured,confirmed;","select id,measured,confirmed,annotation;")
 .replace(" expose apply confirm { target id; bulk maxRows 1 }"," expose apply confirm { target id; bulk maxRows 1 }\n transition annotate { from true; patch annotation; allow technician = actor }\n expose apply annotate { target id; bulk maxRows 1 }");
const seed="INSERT INTO ${S}.technician(id) VALUES(1); INSERT INTO ${S}.calibration(id,technician_id,measured,confirmed) VALUES(11,1,24,false),(12,1,63,false);";
const query={read:"Calibration",select:["id","measured","confirmed"],sort:[{field:"id"}]};
const infra=s=>"aip_infra_"+createHash("sha256").update(s).digest("hex").slice(0,52);
const state=(f,annotation=false)=>JSON.parse(psql(`SELECT json_build_object('rows',(SELECT json_agg(json_build_array(id,measured,confirmed${annotation?",annotation":""}) ORDER BY id) FROM ${f.schema}.calibration),'journal',(SELECT COALESCE(json_agg(key ORDER BY key),'[]'::json) FROM ${f.schema}.aip_idem),'audits',(SELECT count(*) FROM ${infra(f.schema)}.aip_audit))`));
const column=f=>psql(`SELECT count(*) FROM information_schema.columns WHERE table_schema='${f.schema}' AND table_name='calibration' AND column_name='annotation'`);
after(cleanupTemp);

async function startNew(f,path,expected){
 const child=spawn(newBin,["service","serve",path,"--config",f.configPath],{cwd:root,env:{...process.env,AIP_TEST_DATABASE:process.env.AIP_TEST_DATABASE_URL},stdio:["ignore","pipe","pipe"]});
 let out="",err="";
 child.stdout.setEncoding("utf8");child.stderr.setEncoding("utf8");
 child.stderr.on("data",c=>err+=c);
 const stop=async()=>{if(child.exitCode===null&&child.signalCode===null){const ended=once(child,"exit");child.kill("SIGTERM");const [code]=await ended;assert.equal(code,0,err);}};
 try{
  const event=await new Promise((resolve,reject)=>{
   const timer=setTimeout(()=>reject(Error("new service startup timeout "+err)),20000);
   child.stdout.on("data",c=>{out+=c;const p=out.indexOf("\n");if(p>=0){clearTimeout(timer);try{resolve(JSON.parse(out.slice(0,p)))}catch(e){reject(e)}}});
   child.once("error",e=>{clearTimeout(timer);reject(e)});
   child.once("exit",code=>{clearTimeout(timer);reject(Error("new service exited "+code+" "+err))});
  });
  assert.equal(event.ok,true);assert.equal(event.event,"listening");assert.equal(event.fingerprint,expected);
  return {base:"http://"+event.address,stop};
 }catch(e){await stop();throw e;}
}
for(const wire of ["decimal","safe"]) test(`distinct binary calibration upgrade and restored old service (${wire})`,{timeout:120000},async()=>{
 let f,upgraded;
 try{
  f=await startFixture({definition:original,seed,wire,sdkImport:sdk,actors:{tech:1}});
  const id=n=>wire==="safe"?n:String(n);
  const oldBinding=await import(join(f.dir,"binding.ts"));
  assert.equal(oldBinding.contractFingerprint,f.fingerprint);
  const oldClient=connect(f.base,f.tokens.tech,oldBinding.contract);
  assert.deepEqual((await oldClient.read(query)).rows.map(r=>[Number(r.id),r.measured,r.confirmed]),[[11,24,false],[12,63,false]]);
  const confirm={apply:"Calibration.confirm",target:{ids:[id(11)]}},confirmKey="before-upgrade";
  const first=await oldClient.apply(confirm,{key:confirmKey});assert.equal(first.ok,true);assert.deepEqual(first.changed,[id(11)]);
  const pre=state(f);assert.deepEqual(pre,{rows:[[11,24,true],[12,63,false]],journal:[confirmKey],audits:1});assert.equal(column(f),"0");
  const exited=once(f.child,"exit");f.child.kill("SIGTERM");assert.equal((await exited)[0],0);
  const dump=run("pg_dump",[process.env.AIP_TEST_DATABASE_URL,"--schema",f.schema,"--schema",infra(f.schema),"--clean","--if-exists","--no-owner","--no-privileges"]);
  const next=join(f.dir,"app-v2.aip");writeFileSync(next,revised);
  const migrate=(...args)=>run(newBin,["service","migrate",next,"--config",f.configPath,...args],{allowFail:true});
  const review=migrate();assert.equal(review.status,0,review.stdout+review.stderr);
  const plan=JSON.parse(review.stdout);assert.equal(plan.blocked,false);assert.match(plan.digest,/^[a-f0-9]{64}$/u);
  const wrong=migrate("--apply","0".repeat(64));assert.notEqual(wrong.status,0);assert.equal(column(f),"0");assert.deepEqual(state(f),pre);
  const applied=migrate("--apply",plan.digest);assert.equal(applied.status,0,applied.stdout+applied.stderr);assert.equal(column(f),"1");
  const afterMigration=state(f,true);assert.deepEqual(afterMigration,{...pre,rows:[[11,24,true,null],[12,63,false,null]]});
  const bindingPath=join(f.dir,"binding-v2.ts");
  const newPin=JSON.parse(run(newBin,["service","gen",next,"--wire",wire,"--sdk-import",sdk,"--out",bindingPath])).fingerprint;
  const pyPin=JSON.parse(run(newBin,["service","gen",next,"--wire",wire,"--lang","python","--out",join(f.dir,"binding_v2.py")])).fingerprint;
  assert.equal(newPin,pyPin);assert.notEqual(newPin,f.fingerprint);
  const newBinding=await import(bindingPath);assert.equal(newBinding.contractFingerprint,newPin);
  upgraded=await startNew(f,next,newPin);
  const client=connect(upgraded.base,f.tokens.tech,newBinding.contract);
  const replay=await client.apply(confirm,{key:confirmKey});assert.equal(replay.replayed,true);assert.deepEqual(replay.changed,first.changed);assert.deepEqual(state(f,true),afterMigration);
  const annotate={apply:"Calibration.annotate",target:{ids:[id(12)]},values:{annotation:"reference verified"}};
  const changed=await client.apply(annotate,{key:"after-upgrade"});assert.equal(changed.ok,true);assert.deepEqual(changed.changed,[id(12)]);
  const live=state(f,true);assert.deepEqual(live,{rows:[[11,24,true,null],[12,63,false,"reference verified"]],journal:["after-upgrade",confirmKey],audits:2});
  const updated=await client.read({...query,select:[...query.select,"annotation"]});assert.deepEqual(updated.rows.map(r=>[Number(r.id),r.measured,r.confirmed,r.annotation]),live.rows);
  const python=run("python3",["-I","-c",`
import json,os,sys
x=json.loads(os.environ["UPGRADE_ARGS"])
sys.path.insert(0,x["sdk"]);sys.path.insert(0,x["dir"])
import binding_v2
from aip_sdk import connect
assert binding_v2.CONTRACT_FINGERPRINT==x["fingerprint"]
c=connect(x["base"],x["token"],binding_v2.CONTRACT_FINGERPRINT)
print(json.dumps(binding_v2.read_calibration(c,x["query"])))
`],{env:{UPGRADE_ARGS:JSON.stringify({sdk:join(root,"product/python"),dir:f.dir,fingerprint:newPin,base:upgraded.base,token:f.tokens.tech,query:{...query,select:[...query.select,"annotation"]}})}});
  assert.deepEqual(JSON.parse(python).map(r=>[Number(r.id),r.measured,r.confirmed,r.annotation]),live.rows);
  await upgraded.stop();upgraded=null;
  const refused=run(oldBin,["service","serve",f.appPath,"--config",f.configPath],{allowFail:true,timeout:15000});
  assert.equal(refused.signal,null);assert.notEqual(refused.status,0);assert.match(refused.stdout+refused.stderr,/SCHEMA_MISMATCH/u);assert.deepEqual(state(f,true),live);
  const restored=spawnSync("psql",[process.env.AIP_TEST_DATABASE_URL,"-X","-v","ON_ERROR_STOP=1","-q"],{input:dump,encoding:"utf8",timeout:20000});
  assert.equal(restored.status,0,restored.stderr);assert.equal(column(f),"0");assert.deepEqual(state(f),pre);
  await f.restart();
  const back=connect(f.base,f.tokens.tech,oldBinding.contract);
  assert.deepEqual((await back.read(query)).rows.map(r=>[Number(r.id),r.measured,r.confirmed]),pre.rows);
  const restoredReplay=await back.apply(confirm,{key:confirmKey});assert.equal(restoredReplay.replayed,true);assert.deepEqual(restoredReplay.changed,first.changed);assert.deepEqual(state(f),pre);
  console.log(JSON.stringify({wire,oldHash,newHash,oldFingerprint:f.fingerprint,newFingerprint:newPin,reviewed:plan.digest,pre,live,restored:state(f)}));
 }finally{try{await upgraded?.stop()}finally{await f?.stop()}}
});
