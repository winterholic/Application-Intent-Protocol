import assert from "node:assert/strict";
import {spawn,spawnSync} from "node:child_process";
import {once} from "node:events";
import {setTimeout as pause} from "node:timers/promises";
import {readFileSync} from "node:fs";
import {join} from "node:path";
import {after,test} from "node:test";
import {connect} from "../sdk/index.ts";
import {cleanupTemp,root,startFixture} from "../test-support/service-fixture.mjs";
import {planReferenceDesignations,approveReferenceDesignations,designationFixtureSql} from "./fixtures/calibration-reference/reference-designations.mjs";
const definition=readFileSync(join(root,"product/tests/fixtures/calibration-reference/app.aip"),"utf8");
const uuid=n=>`7c490d37-2c97-4e26-92d8-${String(n).padStart(12,"0")}`;
const [s1,s2,extra,a,b,c,nativeA,nativeB]=[41,25,88,75,12,29,42,10].map(uuid);
const source={edition:"calibration-ledger-19",sampleHighWater:"180",census:{series:2,specimens:3},series:[{number:"600"},{number:"27"}],samples:[{number:"11",series:"600",retained:true,calibrated:true},{number:"174",series:"600",retained:false,calibrated:false},{number:"17",series:"27",retained:true,calibrated:true}]};
const identity={edition:source.edition,series:[{number:"600",entity:s1},{number:"27",entity:s2}],samples:[{number:"11",entity:a},{number:"174",entity:b},{number:"17",entity:c}]};
const designations={edition:source.edition,references:[{series:"600",specimen:"174"},{series:"27",specimen:"17"}]};
const seed=[
 "INSERT INTO ${S}.calibrator(id,name) VALUES (1,'Independent reviewer')",
 "INSERT INTO ${S}.calibration_series(id,label) VALUES ('"+s1+"','Optical run'),('"+s2+"','Acoustic run')",
 "INSERT INTO ${S}.calibration_sample(id,series_id,label,retained,calibrated) VALUES ('"+a+"','"+s1+"','Early reading',true,true),('"+b+"','"+s1+"','Archived reference',false,false),('"+c+"','"+s2+"','Steady state',true,true)",
 "INSERT INTO ${S}.measurement_receipt(id,sample_id) VALUES (11,'"+a+"'),(17,'"+c+"')",
 "ALTER SEQUENCE ${S}.measurement_receipt_id_seq RESTART WITH 181"
].join(";")+";";
function snap(f){
 const json=query=>JSON.parse(f.sql(query));
 return {series:json("SELECT COALESCE(json_agg(json_build_object('entity',id::text) ORDER BY id),'[]'::json) FROM ${S}.calibration_series"),
  samples:json("SELECT COALESCE(json_agg(json_build_object('entity',id::text,'series',series_id::text,'retained',retained,'calibrated',calibrated) ORDER BY id),'[]'::json) FROM ${S}.calibration_sample"),
  receipts:json("SELECT COALESCE(json_agg(json_build_object('entity',sample_id::text,'sequence',id::text) ORDER BY sample_id),'[]'::json) FROM ${S}.measurement_receipt"),
  references:json("SELECT COALESCE(json_agg(json_build_object('series',id::text,'specimen',reference_id::text) ORDER BY id),'[]'::json) FROM ${S}.calibration_series WHERE reference_id IS NOT NULL"),
  allocator:json("SELECT json_build_object('last',last_value::text,'consumed',is_called) FROM ${S}.measurement_receipt_id_seq")};
}
const target=f=>JSON.parse(f.sql("SELECT json_build_object('installation','archive-lab-west','database',current_database(),'schema','${S}','definition',facts_digest,'structure',structure_digest) FROM ${S}.aip_migrate_meta WHERE singleton=true"));
const state=f=>f.sql("SELECT jsonb_build_object('series',(SELECT jsonb_agg(to_jsonb(x) ORDER BY id) FROM ${S}.calibration_series x),'samples',(SELECT jsonb_agg(to_jsonb(x) ORDER BY id) FROM ${S}.calibration_sample x),'receipts',(SELECT jsonb_agg(to_jsonb(x) ORDER BY id) FROM ${S}.measurement_receipt x),'allocator',(SELECT jsonb_build_array(last_value,is_called) FROM ${S}.measurement_receipt_id_seq))");
function refuses(f,statement,marker){
 const r=spawnSync("psql",[process.env.AIP_TEST_DATABASE_URL,"-X","-v","ON_ERROR_STOP=1","-Atq","-c",statement.replaceAll("${S}",f.schema)],{encoding:"utf8",timeout:15000});
 assert.equal(r.error,undefined);assert.notEqual(r.status,0);assert.match(r.stderr,marker,"actual server diagnostic");
}
async function verifyLiveLock(f,statement){
 const holder=spawn("psql",[process.env.AIP_TEST_DATABASE_URL,"-X","-v","ON_ERROR_STOP=1","-c",`BEGIN; SELECT pg_advisory_xact_lock_shared(1095323725,hashtext('${f.schema}')); SELECT pg_sleep(2); COMMIT;`],{stdio:["ignore","ignore","pipe"],env:{...process.env,PGAPPNAME:"aip_reference_writer_fixture"}});
 const closed=once(holder,"exit");let stderr="";holder.stderr.on("data",data=>stderr+=data);
 try{
  let active=false;
  for(let i=0;i<30;i++){
   if(f.sql("SELECT count(*) FROM pg_locks l JOIN pg_stat_activity a ON a.pid=l.pid WHERE a.application_name='aip_reference_writer_fixture' AND l.locktype='advisory' AND l.mode='ShareLock' AND l.granted")==="1"){active=true;break}
   await pause(35);
  }
  assert(active,"actual transaction holds shared deployment writer lock");
  refuses(f,statement,/ERROR:.*lock timeout/u);
 }finally{const [code]=await closed;assert.equal(code,0,stderr)}
}
after(cleanupTemp);
for(const wire of ["decimal","safe"])test(`ordinary calibration designated-reference reconciliation (${wire})`,{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,sdkImport:join(root,"product/sdk/index.ts")});
 try{
  const original=state(f),current=snap(f),installation=target(f);
  const build=(snapshot,t=installation)=>planReferenceDesignations(source,identity,designations,snapshot,t);
  const sql=(snapshot,t=installation)=>designationFixtureSql(approveReferenceDesignations(source,identity,designations,snapshot,t,build(snapshot,t).digest));
  const p=build(current),statement=sql(current);
  assert.deepEqual(p.missing,[{series:s2,specimen:c},{series:s1,specimen:b}]);
  assert.equal(state(f),original);assert.equal(p.activationAuthorized,false);
  refuses(f,sql(current,{...installation,definition:"0".repeat(64)}),/ERROR:\s+REFERENCE_TARGET_CHANGED/u);
  assert.equal(state(f),original);
  refuses(f,sql(current,{...installation,schema:"aip_sem_000000000000000000000000"}),/ERROR:\s+REFERENCE_TARGET_CHANGED/u);
  assert.equal(state(f),original);
  await verifyLiveLock(f,statement);assert.equal(state(f),original);
  // Same effective next number with distinct raw allocator state invalidates approval.
  f.sql("ALTER SEQUENCE ${S}.measurement_receipt_id_seq RESTART WITH 180; SELECT nextval('${S}.measurement_receipt_id_seq')");
  const sequenceChanged=state(f),equivalent=snap(f);
  assert.equal(build(equivalent).allocatorNext,p.allocatorNext);
  refuses(f,statement,/ERROR:\s+REFERENCE_SNAPSHOT_CHANGED/u);assert.equal(state(f),sequenceChanged);
  f.sql("ALTER SEQUENCE ${S}.measurement_receipt_id_seq RESTART WITH 181");
  assert.equal(state(f),original);
  f.sql("UPDATE ${S}.calibration_sample SET retained=true WHERE id='"+b+"'");
  const changed=state(f);
  refuses(f,statement,/ERROR:\s+REFERENCE_SNAPSHOT_CHANGED/u);
  assert.equal(state(f),changed);
  assert.throws(()=>build(snap(f)),/TRANSLATED_MEMBERSHIP/u);
  f.sql("UPDATE ${S}.calibration_sample SET retained=false WHERE id='"+b+"'");
  assert.equal(state(f),original);
  f.sql("UPDATE ${S}.calibration_sample SET calibrated=true WHERE id='"+b+"'");
  const calibrationChanged=state(f);
  refuses(f,statement,/ERROR:\s+REFERENCE_SNAPSHOT_CHANGED/u);assert.equal(state(f),calibrationChanged);
  assert.throws(()=>build(snap(f)),/TRANSLATED_MEMBERSHIP/u);
  f.sql("UPDATE ${S}.calibration_sample SET calibrated=false WHERE id='"+b+"'");
  assert.equal(state(f),original);
  const {contract}=await import(join(f.dir,"binding.ts"));
  const client=()=>connect(f.base,f.tokens.user,contract);
  // Independent native receipt allocation occurs through ordinary product API.
  f.sql("INSERT INTO ${S}.calibration_series(id,label) VALUES ('"+extra+"','New series'); INSERT INTO ${S}.calibration_sample(id,series_id,label,retained,calibrated) VALUES ('"+nativeA+"','"+s1+"','Later reading',true,true),('"+nativeB+"','"+extra+"','New designated reference',true,true); UPDATE ${S}.calibration_series SET reference_id='"+nativeB+"' WHERE id='"+extra+"'");
  for(const [sample,key] of [[nativeA,"normal-reading-one"],[nativeB,"normal-reading-two"]]){
   const r=await client().bundle({atomic:[{create:"MeasurementReceipt",values:{sample}}]},{key});assert.equal(r.ok,true,JSON.stringify(r));
  }
  const refreshed=snap(f),before=state(f);
  assert.deepEqual(refreshed.allocator,{last:"182",consumed:true});assert.equal(build(refreshed).allocatorNext,"183");
  assert.deepEqual(refreshed.receipts.filter(r=>[nativeA,nativeB].includes(r.entity)).map(r=>r.sequence).sort(),["181","182"]);
  refuses(f,statement,/ERROR:\s+REFERENCE_SNAPSHOT_CHANGED/u);
  assert.equal(state(f),before);
  const updated=sql(refreshed);
  const rollback=updated.replace(/COMMIT;$/u,()=>"DO $$ BEGIN RAISE EXCEPTION 'REFERENCE_FIXTURE_ROLLBACK'; END $$;COMMIT;");
  refuses(f,rollback,/ERROR:\s+REFERENCE_FIXTURE_ROLLBACK/u);assert.equal(state(f),before);
  f.sql(updated);
  const installed=snap(f);
  assert.deepEqual(installed.references,[{series:s2,specimen:c},{series:s1,specimen:b},{series:extra,specimen:nativeB}]);
  assert.deepEqual({...installed,references:refreshed.references},refreshed);
  assert.deepEqual(build(installed).missing,[]);
  const complete=state(f);f.sql(sql(installed));assert.equal(state(f),complete);
  await f.restart();
  const read=await client().read({read:"CalibrationSeries",select:["id","reference"],sort:[{field:"id",dir:"asc"}]});
  assert.deepEqual(read.rows.map(r=>({series:r.id,specimen:r.reference})),installed.references);
  const samplesRead=await client().read({read:"CalibrationSample",select:["id","series","retained","calibrated"],sort:[{field:"id",dir:"asc"}]});
  assert.deepEqual(samplesRead.rows.map(r=>({entity:r.id,series:r.series,retained:r.retained,calibrated:r.calibrated})),installed.samples);
  const receiptRead=await client().read({read:"MeasurementReceipt",select:["id","sample"],sort:[{field:"id",dir:"asc"}]});
  assert.deepEqual(receiptRead.rows.map(r=>({entity:r.sample,sequence:String(r.id)})).sort((a,b)=>a.entity.localeCompare(b.entity)),installed.receipts);
  console.log(JSON.stringify({wire,designations:installed.references.length,allocatorNext:build(installed).allocatorNext,rollback:true,oracle:true,restart:true}));
 }finally{await f.stop()}
});
