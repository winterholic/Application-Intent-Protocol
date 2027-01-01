// Ordinary bounded internal many effect across several parent rows.
// Test-owned neutral rows; no access-policy change or external dependency.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {createHash,randomUUID} from "node:crypto";
import {readFileSync,writeFileSync} from "node:fs";
import {spawn} from "node:child_process";
import {once} from "node:events";
import {join} from "node:path";
import {cleanupTemp,startFixture,psql,run,binary,root} from "../test-support/service-fixture.mjs";
import {requireTestDatabase} from "../test-support/postgres-guard.mjs";
import {pythonRun,sdkEntry,tsClient} from "./final-support.mjs";
const definition=`
resource Reader { fields { id: Id } }
actor Reader
resource Batch {
 fields { id: Id; review: Bool; sealed: Bool; severity: Int(1..5); note: Text(1..12) }
 rows read when true
 transition settle {
  from sealed = false
  allow true
  to sealed = true, severity = 1, review = false
  update many Measurement maxRows 4 when this.review = true where batch = this.id { score = score + this.severity; note = this.note }
 }
 expose apply settle { target id; bulk maxRows 2 }
 expose read { select id,review,sealed,severity,note; sort id; budget { rows 15; depth 1; deadline 2s; cost 1500 } }
}
resource Measurement {
 fields { id: Id; batch: Batch; score: Int(0..10); note: Text(1..12) }
 rows read when true
 expose read { select id,score,note; sort id; budget { rows 30; depth 1; deadline 2s; cost 1500 } }
}
resource Meter {
 fields { id: Id; available: Int(0..10) }
 rows read when true
 transition consume { input { amount: Int(1..10) }; from available >= input.amount; allow true; to available=available-input.amount }
 expose apply consume { target id; bulk maxRows 1 }
}
`;
const batches=[[1,true,false,2,"north"],[2,true,false,3,"south"],[3,true,false,1,"central"],[4,true,false,2,"empty"],[5,false,false,4,"skip"],[6,true,false,3,"overflow"],[7,true,false,2,"race"]];
const children=[[11,1,1,"old"],[12,1,2,"old"],[21,2,2,"old"],[22,2,3,"old"],[31,3,1,"old"],[32,3,2,"old"],[33,3,3,"old"],[51,5,1,"old"],[52,5,2,"old"],[53,5,3,"old"],[54,5,4,"old"],[55,5,5,"old"],[61,6,9,"old"],[71,7,3,"old"]];
const sqlRow=row=>"("+row.map(x=>typeof x==="string"?"'"+x+"'":String(x)).join(",")+")";
const seed="INSERT INTO ${S}.reader(id) VALUES(1); INSERT INTO ${S}.batch(id,review,sealed,severity,note) VALUES "+batches.map(sqlRow).join(",")+"; INSERT INTO ${S}.measurement(id,batch_id,score,note) VALUES "+children.map(sqlRow).join(",")+"; INSERT INTO ${S}.meter(id,available) VALUES(1,2);";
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
 const config=join(f.dir,"adopt-batch.json"),mapping=join(f.dir,"adopt-batch-mapping.json");
 const settings={...JSON.parse(readFileSync(f.configPath,"utf8")),schema};
 assert.equal(psql("SELECT count(*) FROM pg_namespace WHERE nspname IN ('"+src+"','"+schema+"','"+infra+"')"),"0");
 let created=false,attempted=false,primary;const peers=[];
 const cleanup=async()=>{for(const peer of peers)await peer.stop();await primary?.stop();if(attempted)psql("DROP SCHEMA IF EXISTS "+schema+" CASCADE; DROP SCHEMA IF EXISTS "+infra+" CASCADE");if(created)psql("DROP SCHEMA "+src+" CASCADE");};
 const structure=()=>JSON.parse(psql("SELECT json_build_object('columns',(SELECT json_agg(json_build_array(table_name,column_name,data_type,is_nullable,column_default,numeric_precision,numeric_scale) ORDER BY table_name,column_name) FROM information_schema.columns WHERE table_schema='"+src+"'),'constraints',(SELECT json_agg(pg_get_constraintdef(c.oid) ORDER BY r.relname,c.conname) FROM pg_constraint c JOIN pg_class r ON r.oid=c.conrelid JOIN pg_namespace n ON n.oid=r.relnamespace WHERE n.nspname='"+src+"'))"));
 try{
  psql("BEGIN; CREATE SCHEMA "+src+"; CREATE TABLE "+src+".reader(id bigint PRIMARY KEY); CREATE TABLE "+src+".batch(id bigint PRIMARY KEY,review boolean NOT NULL,sealed boolean NOT NULL,severity bigint NOT NULL,note varchar(12) NOT NULL); CREATE TABLE "+src+".measurement(id bigint PRIMARY KEY,batch_id bigint NOT NULL REFERENCES "+src+".batch(id),score bigint NOT NULL,note varchar(12) NOT NULL); CREATE TABLE "+src+".meter(id bigint PRIMARY KEY,available bigint NOT NULL); "+seed.replaceAll("${S}",src)+" COMMIT;");
  created=true;const baseline=structure();
  writeFileSync(config,JSON.stringify(settings));const aip=(...args)=>JSON.parse(run(binary,["service",...args],{cwd:f.dir}));
  assert.equal(aip("introspect","--config",config,"--source-schema",src,"--out",join(f.dir,"adopt-batch-draft.aip"),"--mapping-out",mapping).ok,true);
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
for(const wire of ["decimal","safe"])for(const profile of ["managed","adopted"])test("ordinary conditional bounded many effect "+profile+" "+wire,{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{reader:1},sdkImport:sdkEntry,serve:profile==="managed"});
 let env,cleanup=async()=>{},restart;
 try{
  if(profile==="adopted"){env=await adopted(f);cleanup=env.cleanup;restart=env.restart;}
  else{env={src:f.schema,schema:f.schema,infra:infraName(f.schema),base:f.base,dir:f.dir,tokens:f.tokens,addInstance:()=>f.addInstance(),structureUnchanged:()=>{}};restart=async()=>{await f.restart();return f.base;};}
  const id=n=>wire==="safe"?n:String(n),{src,schema,infra}=env;
  const state=()=>JSON.parse(psql("SELECT json_build_object('batches',(SELECT json_agg(json_build_array(id,review,sealed,severity,note) ORDER BY id) FROM "+src+".batch),'children',(SELECT json_agg(json_build_array(id,batch_id,score,note) ORDER BY id) FROM "+src+".measurement),'meter',(SELECT available FROM "+src+".meter WHERE id=1),'journal',(SELECT COALESCE(json_agg(key ORDER BY key),'[]'::json) FROM "+schema+".aip_idem),'audit',(SELECT count(*) FROM "+infra+".aip_audit))"));
  const initial=state();
  assert.deepEqual(initial,{batches,children,meter:2,journal:[],audit:0});
  const client=await tsClient(env,"reader"),binding=await import(join(env.dir,"binding.ts")),{connect}=await import(sdkEntry);
  const settle=(ns)=>({apply:"Batch.settle",target:{ids:ns.map(id)}});
  const consume=n=>({apply:"Meter.consume",target:{ids:[id(1)]},input:{amount:n}});
  const refuse=async(p,code,before)=>{const out=await p;assert.equal(out.ok,false,JSON.stringify(out));assert.equal(out.code,code,JSON.stringify(out));assert.deepEqual(state(),before);};
  // Both parent rows are valid, but total children is cap+1. No partial effect.
  await refuse(client.apply(settle([1,3]),{key:"cap-plus-one"}),"WIRE.EFFECT_TARGET_MISSING",initial);
  // One ordinary effect would exceed existing target range. Reject parent and child atomically.
  await refuse(client.apply(settle([6]),{key:"range"}),"WIRE.BAD_VALUE",initial);
  // At exact cap, all child effects would succeed; a late unrelated failure rolls them back.
  await refuse(client.bundle({atomic:[settle([1,2]),consume(3)]},{key:"batch"}),"WIRE.INVALID_STATE",initial);
  const corrected={atomic:[settle([1,2]),consume(2)]};
  const batch=await client.bundle(corrected,{key:"batch"});assert.equal(batch.ok,true,JSON.stringify(batch));
  assert.deepEqual(batch.applied.map(x=>x.changed),[[id(1),id(2)],[id(1)]]);
  assert.deepEqual(batch.tags,["Batch","Measurement","Meter"]);
  const expected=structuredClone(initial);
  function close(ns,key,audits=ns.length){
   for(const n of ns){const b=expected.batches.find(x=>x[0]===n);if(b[1])for(const c of expected.children.filter(c=>c[1]===n)){c[2]+=b[3];c[3]=b[4];}b[1]=false;b[2]=true;b[3]=1;}
   expected.journal.push(key);expected.journal.sort();expected.audit+=audits;
  }
  close([1,2],"batch",3);expected.meter=0;
  assert.deepEqual(state(),expected,"exact cap and pre-transition severity copied");
  const branch=pythonRun(env,`
ids=json.loads(os.environ["IDS"])
out=binding.apply_batch_settle(client,{"ids":ids},key="zero-and-skip")
print(json.dumps(out))
`,{token:"reader",env:{IDS:JSON.stringify([id(4),id(5)])}});
  assert.equal(branch.ok,true,JSON.stringify(branch));assert.deepEqual(branch.changed,[id(4),id(5)]);
  // Zero children is permitted; false prestate branch ignores five linked children.
  close([4,5],"zero-and-skip");assert.deepEqual(state(),expected);
  const recovered=await client.apply(settle([3]),{key:"cap-plus-one"});
  assert.equal(recovered.ok,true,JSON.stringify(recovered));assert.deepEqual(recovered.changed,[id(3)]);
  close([3],"cap-plus-one");assert.deepEqual(state(),expected);
  // A separate instance competes for one parent; exactly one effect commits.
  const extra=await env.addInstance(),peer=connect(extra.base,env.tokens.reader,binding.contract);
  const race=settle([7]);
  const [a,b]=await Promise.all([client.apply(race,{key:"race-a"}),peer.apply(race,{key:"race-b"})]);
  assert.equal([a,b].filter(x=>x.ok).length,1,JSON.stringify([a,b]));const loser=a.ok?b:a;
  assert.ok(["WIRE.INVALID_STATE","WIRE.CONFLICT"].includes(loser.code),JSON.stringify(loser));
  close([7],a.ok?"race-a":"race-b");assert.deepEqual(state(),expected);
  await extra.stop();env.structureUnchanged();env.base=await restart();
  const py=pythonRun(env,`
q=json.loads(os.environ["REQUEST"])
out=client.bundle(q["atomic"],key="batch")
rows=binding.read_measurement(client,{"read":"Measurement","select":["id","score","note"],"sort":[{"field":"id"}]})
print(json.dumps({"out":out,"rows":rows}))
`,{token:"reader",env:{REQUEST:JSON.stringify(corrected)}});
  assert.equal(py.out.ok,true,JSON.stringify(py.out));assert.equal(py.out.replayed,true);assert.deepEqual(py.out.applied,batch.applied);assert.deepEqual(py.out.tags,batch.tags);
  assert.deepEqual(py.rows.map(r=>[Number(r.id),r.score,r.note]),expected.children.map(([i,,score,note])=>[i,score,note]));
  assert.deepEqual(state(),expected);env.structureUnchanged();
  console.log(JSON.stringify({wire,profile,cap:4,capPlusOne:"WIRE.EFFECT_TARGET_MISSING",range:"WIRE.BAD_VALUE",late:"WIRE.INVALID_STATE",raceLoser:loser.code,replay:py.out.replayed,final:expected}));
 }finally{try{await cleanup();}finally{await f.stop();}}
});
