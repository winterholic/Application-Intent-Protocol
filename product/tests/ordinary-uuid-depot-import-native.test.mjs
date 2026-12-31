import assert from "node:assert/strict";
import {spawn,spawnSync} from "node:child_process";
import {once} from "node:events";
import {readFileSync} from "node:fs";
import {join} from "node:path";
import {setTimeout as pause} from "node:timers/promises";
import {after,test} from "node:test";
import {connect} from "../sdk/index.ts";
import {cleanupTemp,root,startFixture} from "../test-support/service-fixture.mjs";
import {approveTargetedImport,planTargetedImport,targetedFixtureSql} from "./fixtures/ordinary-receipt-ledger/targeted-manifest.mjs";
const definition=readFileSync(join(root,"product/tests/fixtures/ordinary-uuid-depot-import/app.aip"),"utf8");
const a="e184a849-2f98-461e-8f66-e8cf31a05aca",b="a4ff9719-20b4-4127-8a31-01453c42d136",d="989df5c3-8bef-4d8d-9098-32cdb73b42f5";
const row=(reading,ordinal)=>({reading,ordinal});
const manifest={revision:"restored-depot-archive-v4",sourceLabel:"Recovered archive 'west' Ω",sourceHighWater:"120",receipts:[row(a,"41"),row(b,"62")]};
const seed=[
 "INSERT INTO ${S}.clerk(id) VALUES(1),(2)",
 "INSERT INTO ${S}.depot(id,name) VALUES(1,'Recovered paper inventory')",
 "INSERT INTO ${S}.specimen(id,depot_id,tag,custodian_id,measured_at,visible,retired,legacy,admitted) VALUES"+
 [[a,"Box 4 roll",1,"2025-06-01",true,false,true,true],[b,"Box 5 fold",2,"2025-05-02",false,true,true,true],[d,"New envelope",1,"2026-05-03",true,false,false,false]].map(([id,label,who,at,visible,retired,legacy,admitted])=>"('"+id+"',1,'"+label+"',"+who+",'"+at+"T10:00:00Z',"+visible+","+retired+","+legacy+","+admitted+")").join(",")
].join(";")+";";
const snapshot=f=>({target:JSON.parse(f.sql("SELECT json_build_object('database',current_database(),'schema','${S}','definitionDigest',facts_digest,'structureDigest',structure_digest) FROM ${S}.aip_migrate_meta WHERE singleton=true")),revision:manifest.revision,sourceLabel:manifest.sourceLabel,expectedReadings:[a,b],
 existingReceipts:JSON.parse(f.sql("SELECT coalesce(json_agg(json_build_object('reading',specimen_id::text,'ordinal',id::text) ORDER BY id),'[]'::json) FROM ${S}.certificate")),
 allocatedHighWater:f.sql("SELECT CASE WHEN is_called THEN last_value ELSE last_value-1 END FROM ${S}.certificate_id_seq"),
 allocator:JSON.parse(f.sql("SELECT json_build_object('increment',seqincrement::text,'cache',seqcache::text,'cycle',seqcycle,'max',seqmax::text) FROM pg_sequence WHERE seqrelid=to_regclass('${S}.certificate_id_seq')")),
 links:JSON.parse(f.sql("SELECT json_agg(json_build_object('reading',id::text,'ordinal',certificate_id::text,'legacy',legacy,'admitted',admitted,'visible',visible,'retired',retired) ORDER BY id) FROM ${S}.specimen"))});
const state=f=>f.sql("SELECT jsonb_build_object('specimens',(SELECT jsonb_agg(to_jsonb(s) ORDER BY id) FROM ${S}.specimen s),'certificates',(SELECT jsonb_agg(to_jsonb(c) ORDER BY id) FROM ${S}.certificate c),'sequence',(SELECT jsonb_build_array(last_value,is_called) FROM ${S}.certificate_id_seq))");
const facts=(f,afterNative=false)=>f.sql("SELECT jsonb_agg(to_jsonb(s)-'certificate_id'"+(afterNative?"-'admitted'":"")+" ORDER BY id) FROM ${S}.specimen s");
function refuseSql(f,statement,marker){
 const command=statement.replaceAll("${S}",f.schema);
 const result=spawnSync("psql",[process.env.AIP_TEST_DATABASE_URL,"-X","-v","ON_ERROR_STOP=1","-Atq","-c",command],{encoding:"utf8",timeout:15000});
 assert.equal(result.error,undefined);
 assert.notEqual(result.status,0);
 assert.match(result.stderr,marker,"actual PostgreSQL stderr, not command text");
}
async function lockedRefusal(f,sql){
 const locker=spawn("psql",[process.env.AIP_TEST_DATABASE_URL,"-X","-v","ON_ERROR_STOP=1","-c",`BEGIN; SELECT pg_advisory_xact_lock_shared(1095323725,hashtext('${f.schema}')); SELECT pg_sleep(2); COMMIT;`],{stdio:["ignore","ignore","pipe"],env:{...process.env,PGAPPNAME:"aip_fixture_shared_fence_holder"}});
 const ended=once(locker,"exit");
 let stderr="";locker.stderr.on("data",c=>stderr+=c);
 try{
  let held=false;
  for(let i=0;i<20;i++){
   if(f.sql("SELECT count(*) FROM pg_locks l JOIN pg_stat_activity a ON a.pid=l.pid WHERE a.application_name='aip_fixture_shared_fence_holder' AND locktype='advisory' AND classid=1095323725 AND objid=(hashtext('${S}')::bigint & 4294967295)::oid AND mode='ShareLock' AND granted")==="1"){held=true;break}
   await pause(40);
  }
  assert.equal(held,true,"test holder must acquire real shared deployment writer fence");
  refuseSql(f,sql,/ERROR:.*lock timeout/u);
 }finally{
  const [code]=await ended;
  assert.equal(code,0,stderr);
 }
}
after(cleanupTemp);
for(const wire of ["decimal","safe"]) test(`ordinary targeted UUID import and subsequent atomic certificate issue (${wire})`,{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,sdkImport:join(root,"product/sdk/index.ts")});
 let wrong;
 try{
  const original=state(f),originalFacts=facts(f),immutableFacts=facts(f,true),initial=snapshot(f);
  const initialPlan=planTargetedImport(manifest,initial);
  assert.equal(initialPlan.activationAuthorized,false);
  assert.equal(initialPlan.sourceLabel,manifest.sourceLabel);
  assert.deepEqual(initialPlan.core.insert,[row(a,"41"),row(b,"62")]);
  assert.deepEqual(initialPlan.updates,[row(a,"41"),row(b,"62")]);
  assert.equal(initialPlan.core.highWater,"120");
  assert.equal(state(f),original);
  assert.throws(()=>approveTargetedImport(manifest,initial,"0".repeat(64)),/PLAN_CHANGED/u);
  const reviewedSql=targetedFixtureSql(approveTargetedImport(manifest,initial,initialPlan.digest));
  assert.equal(reviewedSql.includes(manifest.sourceLabel),false);
  wrong=await startFixture({definition,seed,wire,serve:false});
  const wrongBefore=state(wrong);
  refuseSql(wrong,reviewedSql,/ERROR:\s+IMPORT_TARGET_CHANGED/u);
  assert.equal(state(wrong),wrongBefore);assert.equal(state(f),original);
  await wrong.stop();wrong=undefined;
  for(const field of ["definitionDigest","structureDigest"]){
   const wrongDefinition={...initial,target:{...initial.target,[field]:"0".repeat(64)}};
   const wrongPlan=planTargetedImport(manifest,wrongDefinition);
   refuseSql(f,targetedFixtureSql(approveTargetedImport(manifest,wrongDefinition,wrongPlan.digest)),/ERROR:\s+IMPORT_TARGET_CHANGED/u);
   assert.equal(state(f),original);
  }
  await lockedRefusal(f,reviewedSql);
  assert.equal(state(f),original);
  // The native allocator contract must still be the standard generated
  // bigint sequence when the approved import transaction starts.
  for(const [change,restore] of [["CACHE 2","CACHE 1"],["INCREMENT BY 2","INCREMENT BY 1"],["CYCLE","NO CYCLE"],["MAXVALUE 1000","NO MAXVALUE"]]){
   f.sql("ALTER SEQUENCE ${S}.certificate_id_seq "+change);
   assert.throws(()=>planTargetedImport(manifest,snapshot(f)),/IMPORT_ALLOCATOR_UNSUPPORTED/u);
   refuseSql(f,reviewedSql,/ERROR:\s+IMPORT_ALLOCATOR_UNSUPPORTED/u);
   assert.equal(state(f),original);
   f.sql("ALTER SEQUENCE ${S}.certificate_id_seq "+restore);
   assert.deepEqual(snapshot(f).allocator,initial.allocator);
  }
  // A historical retired specimen's admission flag changed while review
  // was outstanding. Reject the old native SQL even though IDs are unchanged.
  f.sql("UPDATE ${S}.specimen SET admitted=false WHERE id='"+b+"'");
  const stale=state(f);
  refuseSql(f,reviewedSql,/ERROR:\s+IMPORT_SNAPSHOT_CHANGED/u);
  assert.equal(state(f),stale);
  assert.throws(()=>approveTargetedImport(manifest,snapshot(f),initialPlan.digest),/PLAN_CHANGED/u);
  f.sql("UPDATE ${S}.specimen SET admitted=true WHERE id='"+b+"'");
  assert.equal(state(f),original);
  const approvedSql=reviewedSql;
  // Fail after the inserts, reverse link and transactional sequence restart,
  // before COMMIT. Every physical state field, including sequence, rolls back.
  const aborted=approvedSql.replace(/COMMIT;$/u,()=>"DO $$ BEGIN RAISE EXCEPTION 'FIXTURE_ROLLBACK'; END $$;COMMIT;");
  assert.notEqual(aborted,approvedSql);
  refuseSql(f,aborted,/ERROR:\s+FIXTURE_ROLLBACK/u);
  assert.equal(state(f),original,"rollback must restore mappings, links and allocator");
  f.sql(approvedSql);
  assert.equal(facts(f),originalFacts);
  const applied=state(f),complete=snapshot(f);
  assert.deepEqual(complete.existingReceipts,manifest.receipts);
  assert.deepEqual(complete.links.filter(r=>r.reading===a||r.reading===b).map(({reading,ordinal})=>({reading,ordinal})).sort((x,y)=>x.ordinal.localeCompare(y.ordinal)),manifest.receipts);
  assert.equal(complete.links.find(r=>r.reading===d).ordinal,null);
  assert.equal(f.sql("SELECT last_value||'|'||is_called FROM ${S}.certificate_id_seq"),"121|false");
  refuseSql(f,approvedSql,/ERROR:\s+IMPORT_SNAPSHOT_CHANGED/u);
  assert.equal(state(f),applied);
  const {contract}=await import(join(f.dir,"binding.ts"));
  const client=()=>connect(f.base,f.tokens.user,contract);
  const result=await client().apply({apply:"Specimen.register",target:{ids:[d]}},{key:"issue-after-import"});
  assert.equal(result.ok,true,JSON.stringify(result));
  const current=snapshot(f);
  assert.deepEqual(current.existingReceipts,[...manifest.receipts,row(d,"121")]);
  assert.equal(current.links.find(r=>r.reading===d).ordinal,"121");
  assert.equal(facts(f,true),immutableFacts);
  console.log(JSON.stringify({wire,targetBinding:true,lockRefusal:true,rollback:true,imported:complete.existingReceipts.length,allocation:current.allocatedHighWater}));
 }finally{if(wrong)await wrong.stop();await f.stop();}
});

 // A new installation receives its first certificate through the same native
 // generated sequence used by regular ongoing registrations, not an import.
for(const wire of ["decimal","safe"])test(`ordinary fresh depot initial certificate shares native allocator (${wire})`,{timeout:120000},async()=>{
 const freshSeed=[
  "BEGIN",
  "INSERT INTO ${S}.clerk(id) VALUES(1),(2)",
  "INSERT INTO ${S}.depot(id,name) VALUES(1,'New conservation depot')",
  "INSERT INTO ${S}.specimen(id,depot_id,tag,custodian_id,measured_at,visible,retired,legacy,admitted) VALUES ('"+a+"',1,'Opening certificate',1,'2026-12-01T10:00:00Z',true,false,false,true),('"+d+"',1,'First continuing registration',1,'2026-12-02T10:00:00Z',true,false,false,false)",
  "INSERT INTO ${S}.certificate(specimen_id) VALUES ('"+a+"')",
  "UPDATE ${S}.specimen s SET certificate_id=c.id FROM ${S}.certificate c WHERE s.id=c.specimen_id AND s.id='"+a+"'",
  "COMMIT"
 ].join(";")+";";
 const f=await startFixture({definition,seed:freshSeed,wire,sdkImport:join(root,"product/sdk/index.ts")});
 try{
  const exact=()=>JSON.parse(f.sql("SELECT json_agg(json_build_array(c.id::text,c.specimen_id::text,s.certificate_id::text) ORDER BY c.id) FROM ${S}.certificate c JOIN ${S}.specimen s ON s.id=c.specimen_id"));
  const opened=exact();
  assert.equal(opened.length,1);assert.equal(opened[0][0],"1");assert.equal(f.sql("SELECT last_value::text || '|' || is_called::text FROM ${S}.certificate_id_seq"),"1|true");assert.deepEqual(opened[0],[opened[0][0],a,opened[0][0]]);
  assert.equal(f.sql("SELECT count(*) FROM ${S}.specimen WHERE admitted AND certificate_id IS NULL"),"0");
  const {contract}=await import(join(f.dir,"binding.ts"));
  const client=()=>connect(f.base,f.tokens.user,contract);
  const apply=()=>client().bundle({atomic:[{apply:"Specimen.register",target:{ids:[d]}}]},{key:"fresh-depot-next-certificate"});
  const result=await apply();assert.equal(result.ok,true,JSON.stringify(result));
  const recorded=exact();assert.equal(recorded.length,2);assert.deepEqual(recorded[0],opened[0]);
  assert.equal(recorded[1][0],"2");assert.equal(f.sql("SELECT last_value::text || '|' || is_called::text FROM ${S}.certificate_id_seq"),"2|true");
  assert.deepEqual(recorded[1],[recorded[1][0],d,recorded[1][0]]);
  assert.equal(f.sql("SELECT count(*) FROM ${S}.specimen WHERE admitted AND certificate_id IS NULL"),"0");
  const completed=state(f);await f.restart();
  const replay=await apply();assert.equal(replay.ok,true);assert.equal(replay.replayed,true);assert.equal(state(f),completed);
  const read=await client().read({read:"Certificate",select:["id","specimen"],sort:[{field:"id",dir:"asc"}]});
  assert.deepEqual(read.rows.map(row=>[String(row.id),row.specimen]),recorded.map(row=>row.slice(0,2)));
  console.log(JSON.stringify({wire,freshNative:opened[0][0],liveNative:recorded[1][0],replayed:true,reverseLinks:true}));
 }finally{await f.stop()}
});
