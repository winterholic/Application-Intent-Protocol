// Ordinary multi-field optimistic comparison with explicit SQL null.
// Test-owned neutral rows; no access-policy change or external dependency.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {createHash,randomUUID} from "node:crypto";
import {readFileSync,writeFileSync} from "node:fs";
import {spawn} from "node:child_process";
import {once} from "node:events";
import {join} from "node:path";
import {cleanupTemp,startFixture,psql,run,binary,root} from "../../test-support/service-fixture.mjs";
import {requireTestDatabase} from "../../test-support/postgres-guard.mjs";
import {pythonRun,sdkEntry,tsClient} from "../final-support.mjs";
const definition=`
resource Reader { fields { id: Id } }
actor Reader
resource Reading {
 fields { id: Id; memo: Text(1..12)?; amount: Decimal(8,2)?; version: Int(0..20) }
 rows read when true
 transition replace { from true; allow true; expect memo,amount; patch memo,amount }
 expose apply replace { target id; bulk maxRows 2 }
 expose read { select id,memo,amount,version; sort id; budget {rows 10;depth 1;deadline 2s;cost 1000} }
}
`;
const seed="INSERT INTO ${S}.reader(id) VALUES(1); INSERT INTO ${S}.reading(id,memo,amount,version) VALUES (1,NULL,NULL,0),(2,'existing',7.50,0),(3,NULL,3.00,0);";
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
 const config=join(f.dir,"adopt-cas.json"),mapping=join(f.dir,"adopt-cas-mapping.json");
 const settings={...JSON.parse(readFileSync(f.configPath,"utf8")),schema};
 assert.equal(psql("SELECT count(*) FROM pg_namespace WHERE nspname IN ('"+src+"','"+schema+"','"+infra+"')"),"0");
 let created=false,attempted=false,primary;const peers=[];
 const cleanup=async()=>{for(const peer of peers)await peer.stop();await primary?.stop();if(attempted)psql("DROP SCHEMA IF EXISTS "+schema+" CASCADE; DROP SCHEMA IF EXISTS "+infra+" CASCADE");if(created)psql("DROP SCHEMA "+src+" CASCADE");};
 const structure=()=>JSON.parse(psql("SELECT json_build_object('columns',(SELECT json_agg(json_build_array(table_name,column_name,data_type,is_nullable,column_default,numeric_precision,numeric_scale) ORDER BY table_name,column_name) FROM information_schema.columns WHERE table_schema='"+src+"'),'constraints',(SELECT json_agg(pg_get_constraintdef(c.oid) ORDER BY r.relname,c.conname) FROM pg_constraint c JOIN pg_class r ON r.oid=c.conrelid JOIN pg_namespace n ON n.oid=r.relnamespace WHERE n.nspname='"+src+"'))"));
 try{
  psql("BEGIN; CREATE SCHEMA "+src+"; CREATE TABLE "+src+".reader(id bigint PRIMARY KEY); CREATE TABLE "+src+".reading(id bigint PRIMARY KEY,memo varchar(12),amount numeric(8,2),version bigint NOT NULL CHECK(version BETWEEN 0 AND 20)); "+seed.replaceAll("${S}",src)+" COMMIT;");
  created=true;const baseline=structure();
  writeFileSync(config,JSON.stringify(settings));const aip=(...args)=>JSON.parse(run(binary,["service",...args],{cwd:f.dir}));
  assert.equal(aip("introspect","--config",config,"--source-schema",src,"--out",join(f.dir,"adopt-cas-draft.aip"),"--mapping-out",mapping).ok,true);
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
for(const wire of ["decimal","safe"])for(const profile of ["managed","adopted"])test("ordinary nullable multi-key compare and set "+profile+" "+wire,{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{reader:1},sdkImport:sdkEntry,serve:profile==="managed"});
 let env,cleanup=async()=>{},restart;
 try{
  if(profile==="adopted"){env=await adopted(f);cleanup=env.cleanup;restart=env.restart;}
  else{env={src:f.schema,schema:f.schema,infra:infraName(f.schema),base:f.base,dir:f.dir,tokens:f.tokens,addInstance:()=>f.addInstance(),structureUnchanged:()=>{}};restart=async()=>{await f.restart();return f.base;};}
  const id=n=>wire==="safe"?n:String(n),{src,schema,infra}=env;
  const state=()=>JSON.parse(psql("SELECT json_build_object('rows',(SELECT json_agg(json_build_array(id,memo,amount::text,version) ORDER BY id) FROM "+src+".reading),'journal',(SELECT COALESCE(json_agg(key ORDER BY key),'[]'::json) FROM "+schema+".aip_idem),'audit',(SELECT count(*) FROM "+infra+".aip_audit))"));
  const initial=state();
  assert.deepEqual(initial,{rows:[[1,null,null,0],[2,"existing","7.50",0],[3,null,"3.00",0]],journal:[],audit:0});
  const client=await tsClient(env,"reader"),binding=await import(join(env.dir,"binding.ts")),{connect}=await import(sdkEntry);
  const extra=await env.addInstance(),peer=connect(extra.base,env.tokens.reader,binding.contract);
  const op=(row,expect,values)=>({apply:"Reading.replace",target:{ids:[id(row)]},expect,values});
  const none={memo:null,amount:null};
  const lhs=op(1,none,{memo:"first",amount:"1.25"}),rhs=op(1,none,{memo:"second",amount:"2.50"});
  const [a,b]=await Promise.all([client.apply(lhs,{key:"race-first"}),peer.apply(rhs,{key:"race-second"})]);
  const good=[a,b].find(x=>x.ok),bad=[a,b].find(x=>!x.ok);
  assert.ok(good,JSON.stringify([a,b]));assert.ok(bad,JSON.stringify([a,b]));assert.equal(bad.code,"WIRE.CONFLICT");
  const winning=a.ok?lhs:rhs,losing=a.ok?rhs:lhs,winnerKey=a.ok?"race-first":"race-second",loserKey=a.ok?"race-second":"race-first";
  assert.deepEqual(good.changed,[id(1)]);
  const afterRace=state(),w=winning.values;
  assert.deepEqual(afterRace,{rows:[[1,w.memo,w.amount,0],...initial.rows.slice(1)],journal:[winnerKey],audit:1});
  const corrected=pythonRun(env,`
req=json.loads(os.environ["REQUEST"])
out=binding.apply_reading_replace(client,req["target"],req["values"],req["expect"],key=os.environ["KEY"])
print(json.dumps(out))
`,{token:"reader",env:{REQUEST:JSON.stringify({...losing,expect:w}),KEY:loserKey}});
  assert.equal(corrected.ok,true,JSON.stringify(corrected));assert.deepEqual(corrected.changed,[id(1)]);
  const current=losing.values,beforeFailure=state();
  assert.deepEqual(beforeFailure.rows[0],[1,current.memo,current.amount,0]);
  const stale=op(2,{memo:"existing",amount:"7.51"},{memo:null,amount:null});
  const valid=op(1,current,none);
  const failed=await client.bundle({atomic:[valid,stale]},{key:"batch"});
  assert.equal(failed.ok,false,JSON.stringify(failed));assert.equal(failed.code,"WIRE.CONFLICT");
  assert.deepEqual(state(),beforeFailure);
  const correctedBatch={atomic:[valid,op(2,{memo:"existing",amount:"7.50"},none)]};
  const batch=await client.bundle(correctedBatch,{key:"batch"});
  assert.equal(batch.ok,true,JSON.stringify(batch));
  const afterBatch=state();
  assert.deepEqual(afterBatch.rows,[[1,null,null,0],[2,null,null,0],[3,null,"3.00",0]]);
  assert.deepEqual(afterBatch.journal,["batch","race-first","race-second"]);assert.equal(afterBatch.audit,4);
  const noop=await client.apply(op(3,{memo:null,amount:"3.00"},{memo:null}),{key:"noop"});
  assert.equal(noop.ok,true,JSON.stringify(noop));assert.deepEqual(noop.changed,[id(3)]);assert.deepEqual(noop.unchanged,[]); // Declarative patch executes even when SQL value is equal.
  const afterNoop=state();
  assert.deepEqual(afterNoop.rows,afterBatch.rows);assert.deepEqual(afterNoop.journal,["batch","noop","race-first","race-second"]);assert.equal(afterNoop.audit,5);
  const repeat=await client.apply(op(3,{memo:null,amount:"3.00"},{memo:null}),{key:"noop"});
  assert.equal(repeat.replayed,true);assert.deepEqual(repeat.changed,[id(3)]);assert.deepEqual(state(),afterNoop);
  await extra.stop();env.structureUnchanged();env.base=await restart();
  const py=pythonRun(env,`
q=json.loads(os.environ["REQUEST"])
out=client.bundle(q["atomic"],key="batch")
rows=binding.read_reading(client,{"read":"Reading","select":["id","memo","amount","version"],"sort":[{"field":"id"}]})
print(json.dumps({"out":out,"rows":rows}))
`,{token:"reader",env:{REQUEST:JSON.stringify(correctedBatch)}});
  assert.equal(py.out.ok,true,JSON.stringify(py.out));assert.equal(py.out.replayed,true);assert.deepEqual(py.out.applied,batch.applied);
  assert.deepEqual(py.rows.map(r=>[Number(r.id),r.memo,r.amount,r.version]),afterNoop.rows);
  assert.deepEqual(state(),afterNoop);env.structureUnchanged();
  console.log(JSON.stringify({wire,profile,winner:winnerKey,loser:bad.code,rollback:failed.code,sameValuePatch:noop.changed,replayed:py.out.replayed,final:afterNoop}));
 }finally{try{await cleanup();}finally{await f.stop();}}
});
