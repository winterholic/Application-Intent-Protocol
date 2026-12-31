// Existing locked-count invariant and commit-time row check on a neutral
// equipment staging board, same business definition managed/adopted PG.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {createHash,randomUUID} from "node:crypto";
import {readFileSync,writeFileSync} from "node:fs";
import {join} from "node:path";
import {spawn} from "node:child_process";
import {once} from "node:events";
import {cleanupTemp,startFixture,psql,run,binary,root} from "../test-support/service-fixture.mjs";
import {requireTestDatabase} from "../test-support/postgres-guard.mjs";
import {pythonRun,tsClient,sdkEntry} from "./final-support.mjs";
const definition=`
resource Operator { fields { id: Id } }
actor Operator
resource Bench { fields { id: Id; label: Text } rows read when true }
limit maxActive on Tray = atMost 2 where occupied = true
resource Tray {
 fields { id: Id; bench: Bench; occupied: Bool; label: Text(1..20)? }
 rows read when true
 invariant maxActive per bench
 check occupiedNeedsLabel when occupied = false or label != null
 transition reserve { from occupied = false; allow true; to occupied = true }
 transition release { from occupied = true; allow true; to occupied = false }
 transition annotate { from occupied = false; allow true; patch label }
 expose apply reserve { target id; bulk maxRows 3 }
 expose apply release { target id; bulk maxRows 3 }
 expose apply annotate { target id; bulk maxRows 1 }
 expose read { select id,bench,occupied,label; sort id; budget { rows 12; depth 1; deadline 2s; cost 1000 } }
}
`;
const seed="INSERT INTO ${S}.operator(id) VALUES(1); INSERT INTO ${S}.bench(id,label) VALUES(1,'north'),(2,'south'); INSERT INTO ${S}.tray(id,bench_id,occupied,label) VALUES (1,1,true,'A'),(2,1,false,'B'),(3,1,false,'C'),(4,1,false,NULL),(5,2,true,'D'),(6,2,false,'E');";
const db=requireTestDatabase().raw;
const infraName=s=>"aip_infra_"+createHash("sha256").update(s).digest("hex").slice(0,52);
after(cleanupTemp);
async function launch(app,config,fingerprint){
 const child=spawn(binary,["service","serve",app,"--config",config],{cwd:root,env:{...process.env,AIP_TEST_DATABASE:db},stdio:["ignore","pipe","pipe"]});
 let out="",err="";
 child.stdout.setEncoding("utf8");child.stderr.setEncoding("utf8");
 child.stderr.on("data",c=>err+=c);
 const stop=async()=>{if(child.exitCode===null&&child.signalCode===null){const ended=once(child,"exit");child.kill("SIGTERM");await ended;}};
 try{
  const event=await new Promise((resolve,reject)=>{
   const t=setTimeout(()=>reject(Error("service start timeout "+err)),20000);
   child.stdout.on("data",c=>{out+=c;const n=out.indexOf("\n");if(n>=0){clearTimeout(t);try{resolve(JSON.parse(out.slice(0,n)));}catch(e){reject(e);}}});
   child.once("error",e=>{clearTimeout(t);reject(e);});
   child.once("exit",code=>{clearTimeout(t);reject(Error("service exit "+code+" "+err));});
  });
  assert.equal(event.ok,true,JSON.stringify(event));assert.equal(event.event,"listening");assert.equal(event.fingerprint,fingerprint);
  return {base:"http://"+event.address,stop};
 }catch(e){await stop();throw e;}
}
async function adopt(f){
 const suffix=randomUUID().replaceAll("-","").slice(0,20);
 const src="aip_src_"+suffix,schema="aip_deploy_"+suffix,infra=infraName(schema);
 const config=join(f.dir,"adopt.json"),mapping=join(f.dir,"mapping.json");
 const settings={...JSON.parse(readFileSync(f.configPath,"utf8")),schema};
 assert.equal(psql("SELECT count(*) FROM pg_namespace WHERE nspname IN ('"+src+"','"+schema+"','"+infra+"')"),"0");
 let created=false,attempted=false,primary,peer;
 const cleanup=async()=>{await peer?.stop();await primary?.stop();if(attempted)psql("DROP SCHEMA IF EXISTS "+schema+" CASCADE; DROP SCHEMA IF EXISTS "+infra+" CASCADE");if(created)psql("DROP SCHEMA "+src+" CASCADE");};
 const structure=()=>JSON.parse(psql("SELECT json_build_object('columns',(SELECT json_agg(json_build_array(table_name,column_name,data_type,is_nullable,column_default) ORDER BY table_name,column_name) FROM information_schema.columns WHERE table_schema='"+src+"'),'constraints',(SELECT json_agg(pg_get_constraintdef(c.oid) ORDER BY r.relname,c.conname) FROM pg_constraint c JOIN pg_class r ON r.oid=c.conrelid JOIN pg_namespace n ON n.oid=r.relnamespace WHERE n.nspname='"+src+"'))"));
 try{
  psql("BEGIN; CREATE SCHEMA "+src+"; CREATE TABLE "+src+".operator(id bigint PRIMARY KEY); CREATE TABLE "+src+".bench(id bigint PRIMARY KEY,label text NOT NULL); CREATE TABLE "+src+".tray(id bigint PRIMARY KEY,bench_id bigint NOT NULL REFERENCES "+src+".bench(id),occupied boolean NOT NULL,label text CHECK(label IS NULL OR char_length(label) BETWEEN 1 AND 20)); "+seed.replaceAll("${S}",src)+" COMMIT;");
  created=true;
  const baseline=structure();
  writeFileSync(config,JSON.stringify(settings));
  const aip=(...args)=>JSON.parse(run(binary,["service",...args],{cwd:f.dir}));
  assert.equal(aip("introspect","--config",config,"--source-schema",src,"--out",join(f.dir,"adopt-draft.aip"),"--mapping-out",mapping).ok,true);
  writeFileSync(config,JSON.stringify({...settings,external_mapping:mapping}));
  const plan=aip("adopt-external",f.appPath,"--config",config);
  assert.deepEqual(plan.businessDDL,[]);attempted=true;
  assert.equal(aip("adopt-external",f.appPath,"--config",config,"--apply",plan.digest).ok,true);
  assert.equal(aip("provision","--config",config).ok,true);
  assert.equal(aip("principal","--config",config,"bind","--subject","operator","--actor","1").ok,true);
  assert.deepEqual(structure(),baseline);
  primary=await launch(f.appPath,config,f.fingerprint);peer=await launch(f.appPath,config,f.fingerprint);
  return {src,schema,infra,base:primary.base,peer:peer.base,dir:f.dir,tokens:f.tokens,structureUnchanged:()=>assert.deepEqual(structure(),baseline),
   restart:async()=>{await peer.stop();await primary.stop();primary=await launch(f.appPath,config,f.fingerprint);return primary.base;},cleanup};
 }catch(e){await cleanup();throw e;}
}
for(const wire of ["decimal","safe"])for(const profile of ["managed","adopted"])test("ordinary locked count capacity "+profile+" ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{operator:1},sdkImport:sdkEntry,serve:profile==="managed"});
 let env,restart,cleanup=async()=>{};
 try{
  if(profile==="adopted"){
   env=await adopt(f);restart=env.restart;cleanup=env.cleanup;
  }else{
   const peer=await f.addInstance();
   env={src:f.schema,schema:f.schema,infra:infraName(f.schema),base:f.base,peer:peer.base,dir:f.dir,tokens:f.tokens,structureUnchanged:()=>{}};
   cleanup=peer.stop;restart=async()=>{await peer.stop();await f.restart();return f.base;};
  }
  const id=n=>wire==="safe"?n:String(n),ids=ns=>ns.map(id);
  const {src,schema,infra}=env;
  const sql=()=>JSON.parse(psql("SELECT json_build_object('rows',(SELECT json_agg(json_build_array(id,bench_id,occupied,label) ORDER BY id) FROM "+src+".tray),'journal',(SELECT COALESCE(json_agg(key ORDER BY key),'[]'::json) FROM "+schema+".aip_idem),'audits',(SELECT count(*) FROM "+infra+".aip_audit))"));
  const initial=sql(),client=await tsClient(env,"operator");
  const binding=await import(join(f.dir,"binding.ts"));
  const {connect}=await import(sdkEntry);
  const peer=connect(env.peer,f.tokens.operator,binding.contract);
  const step=(action,ns,values)=>({apply:"Tray."+action,target:{ids:ids(ns)},...(values?{values}:{})});
  const apply=(action,ns,key,c=client)=>c.apply(step(action,ns),{key});
  const refuse=async(p,key,code,before)=>{
   const r=await p;assert.equal(r.ok,false,JSON.stringify(r));assert.equal(r.code,code,JSON.stringify(r));assert.deepEqual(sql(),before);
   assert.equal(psql("SELECT count(*) FROM "+schema+".aip_idem WHERE key='"+key+"'"),"0");
  };
  await refuse(apply("reserve",[2,3],"over-capacity"),"over-capacity","WIRE.INVARIANT_VIOLATED",initial);
  await refuse(apply("reserve",[4],"annotated-reservation"),"annotated-reservation","WIRE.CHECK_FAILED",initial);
  const valid=await client.bundle({atomic:[step("annotate",[4],{label:"R4"}),step("reserve",[4])]},{key:"annotated-reservation"});
  assert.equal(valid.ok,true,JSON.stringify(valid));assert.deepEqual(valid.applied.map(r=>r.changed),[[id(4)],[id(4)]]);
  assert.equal((await apply("release",[4],"release-annotated")).ok,true);
  const beforeRace=sql();
  const competing=[["reserve-b",2,client],["reserve-c",3,peer]];
  const outcomes=await Promise.all(competing.map(([key,n,c])=>apply("reserve",[n],key,c)));
  assert.equal(outcomes.filter(x=>x.ok).length,1,JSON.stringify(outcomes));
  const winner=outcomes.findIndex(r=>r.ok),loser=1-winner;
  const [winnerKey,winnerId]=competing[winner],[loserKey,loserId,loserClient]=competing[loser];
  if(outcomes[loser].code==="WIRE.CONFLICT")outcomes[loser]=await apply("reserve",[loserId],loserKey,loserClient);
  assert.equal(outcomes[loser].code,"WIRE.INVARIANT_VIOLATED",JSON.stringify(outcomes));
  const afterRace=sql();assert.deepEqual(afterRace.rows,beforeRace.rows.map(r=>r[0]===winnerId?[r[0],r[1],true,r[3]]:r));
  assert.deepEqual(afterRace.journal,[...beforeRace.journal,winnerKey].sort());
  assert.equal((await apply("release",[winnerId],"reopen-capacity")).ok,true);
  const retry=await apply("reserve",[loserId],loserKey,loserClient);assert.equal(retry.ok,true,JSON.stringify(retry));
  const final=sql();
  assert.deepEqual(final.rows,initial.rows.map(r=>r[0]===loserId?[r[0],r[1],true,r[3]]:r[0]===4?[4,1,false,"R4"]:r));
  assert.deepEqual(final.journal,["annotated-reservation","release-annotated","reopen-capacity","reserve-b","reserve-c"]);
  assert.equal(final.audits,6);
  assert.deepEqual(JSON.parse(psql("SELECT json_agg(json_build_array(bench_id,n) ORDER BY bench_id) FROM (SELECT bench_id,count(*) n FROM "+src+".tray WHERE occupied GROUP BY bench_id)x")),[[1,2],[2,1]]);
  env.structureUnchanged();
  env.base=await restart();
  const replay=pythonRun(env,`
i=int(os.environ["LOSER"]) if binding.ID_WIRE=="safe-number-v13" else os.environ["LOSER"]
r=binding.apply_tray_reserve(client,{"ids":[i]},key=os.environ["KEY"])
rows=binding.read_tray(client,{"read":"Tray","select":["id","bench","occupied","label"],"sort":[{"field":"id"}]})
print(json.dumps({"result":r,"rows":rows}))
`,{token:"operator",env:{LOSER:String(loserId),KEY:loserKey}});
  assert.equal(replay.result.ok,true,JSON.stringify(replay));assert.equal(replay.result.replayed,true);assert.deepEqual(replay.result.changed,retry.changed);
  assert.deepEqual(replay.rows.map(r=>[Number(r.id),Number(r.bench),r.occupied,r.label]),final.rows);assert.deepEqual(sql(),final);
  env.structureUnchanged();
  console.log(JSON.stringify({wire,profile,fingerprint:f.fingerprint,final,competition:[winnerId,outcomes[loser].code],replay:replay.result.replayed}));
 }finally{try{await cleanup();}finally{await f.stop();}}
});
