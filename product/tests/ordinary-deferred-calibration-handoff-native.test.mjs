// Ordinary equipment reference handoff: exactly one active calibration after
// the transaction, even when one candidate briefly replaces another.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {createHash,randomUUID} from "node:crypto";
import {readFileSync,writeFileSync} from "node:fs";
import {join} from "node:path";
import {cleanupTemp,startFixture,psql,run,binary} from "../test-support/service-fixture.mjs";
import {pythonRun,tsClient,sdkEntry} from "./final-support.mjs";
const definition=`
resource Technician { fields { id: Id } }
actor Technician
resource Station { fields { id: Id; label: Text } rows read when true }
predicate hasReference(s: Station) = exists Calibration where station = s and current = true
limit oneReference on Calibration = atMost 1 where current = true
resource Calibration {
 fields { id: Id; station: Station; current: Bool; certified: Bool; serial: Text; supersedes: Calibration? }
 rows read when true
 invariant oneReference per station deferred
 check stationHasReference when hasReference(station)
 check currentIsCertified when current = false or certified = true
 transition activate { from current = false and certified = true; allow true; to current = true }
 transition retire { from current = true; allow true; to current = false }
 transition certify { from certified = false; allow true; to certified = true }
 transition handoff { from current = false and certified = true; allow true; to current = true; update Calibration where id = this.supersedes { current = false } }
 expose apply activate { target id; bulk maxRows 1 }
 expose apply retire { target id; bulk maxRows 1 }
 expose apply certify { target id; bulk maxRows 1 }
 expose apply handoff { target id; bulk maxRows 1 }
 expose read { select id,station,current,certified,serial; sort id; budget { rows 12; depth 1; deadline 2s; cost 2000 } }
}
`;
const seed="INSERT INTO ${S}.technician(id) VALUES(1); INSERT INTO ${S}.station(id,label) VALUES(1,'north'),(2,'south'); INSERT INTO ${S}.calibration(id,station_id,current,certified,serial,supersedes_id) VALUES (1,1,true,true,'A',NULL),(2,1,false,true,'B',1),(3,1,false,false,'C',1),(4,2,true,true,'D',NULL),(5,2,false,true,'E',4),(6,2,false,true,'F',5),(7,2,false,true,'G',5);";
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary deferred capacity and commit check atomic calibration handoff ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{tech:1},sdkImport:sdkEntry});
 try{
  const id=n=>wire==="safe"?n:String(n);
  const infra="aip_infra_"+createHash("sha256").update(f.schema).digest("hex").slice(0,52);
  const constraint=JSON.parse(f.sql("SELECT json_agg(json_build_array(contype,condeferrable,condeferred,pg_get_constraintdef(oid))) FROM pg_constraint WHERE conrelid='${S}.calibration'::regclass AND contype='x'"));
  assert.equal(constraint.length,1);assert.deepEqual(constraint[0].slice(0,3),["x",true,true]);
  assert.match(constraint[0][3],/EXCLUDE USING btree.*station_id WITH =.*WHERE.*current.*DEFERRABLE INITIALLY DEFERRED/);
  const sql=()=>JSON.parse(f.sql("SELECT json_build_object('rows',(SELECT json_agg(json_build_array(id,station_id,current,certified) ORDER BY id) FROM ${S}.calibration),'journal',(SELECT COALESCE(json_agg(key ORDER BY key),'[]'::json) FROM ${S}.aip_idem),'audits',(SELECT count(*) FROM "+infra+".aip_audit))"));
  const initial=sql();
  const client=await tsClient(f,"tech");
  const step=(action,n)=>({apply:"Calibration."+action,target:{ids:[id(n)]}});
  const apply=(action,n,key)=>client.apply(step(action,n),{key});
  const bundle=(actions,key)=>client.bundle({atomic:actions.map(([a,n])=>step(a,n))},{key});
  const refused=async(p,key,code,before)=>{
   const r=await p;assert.equal(r.ok,false,JSON.stringify(r));assert.equal(r.code,code,JSON.stringify(r));assert.deepEqual(sql(),before,"business rows, journal and audit must rollback");
   assert.equal(f.sql("SELECT count(*) FROM ${S}.aip_idem WHERE key='"+key+"'"),"0");
  };
  await refused(apply("activate",2,"standalone-two"),"standalone-two","WIRE.INVARIANT_VIOLATED",initial);
  await refused(apply("retire",1,"standalone-zero"),"standalone-zero","WIRE.CHECK_FAILED",initial);
  await refused(bundle([["activate",2],["retire",4]],"mismatched-stations"),"mismatched-stations","WIRE.CHECK_FAILED",initial);
  let result=await bundle([["activate",2],["retire",1]],"standalone-two");
  assert.equal(result.ok,true,JSON.stringify(result));assert.deepEqual(result.applied.map(x=>x.changed),[[id(2)],[id(1)]]);
  assert.deepEqual(sql().rows,[[1,1,false,true],[2,1,true,true],[3,1,false,false],[4,2,true,true],[5,2,false,true],[6,2,false,true],[7,2,false,true]]);
  result=await bundle([["retire",2],["activate",1]],"standalone-zero");
  assert.equal(result.ok,true,JSON.stringify(result));assert.deepEqual(sql().rows,initial.rows);
  const before=sql();
  await refused(apply("handoff",3,"certified-handoff"),"certified-handoff","WIRE.INVALID_STATE",before);
  result=await bundle([["certify",3],["handoff",3]],"certified-handoff");
  assert.equal(result.ok,true,JSON.stringify(result));
  assert.deepEqual(sql().rows,[[1,1,false,true],[2,1,false,true],[3,1,true,true],[4,2,true,true],[5,2,false,true],[6,2,false,true],[7,2,false,true]]);
  const secondary=await apply("handoff",5,"secondary-handoff");assert.equal(secondary.ok,true,JSON.stringify(secondary));
  const beforeRace=sql();
  assert.deepEqual(beforeRace.rows,[[1,1,false,true],[2,1,false,true],[3,1,true,true],[4,2,false,true],[5,2,true,true],[6,2,false,true],[7,2,false,true]]);
  assert.deepEqual(beforeRace.journal,["certified-handoff","secondary-handoff","standalone-two","standalone-zero"]);
  assert.equal(beforeRace.audits,7);
  const extra=await f.addInstance();
  const binding=await import(join(f.dir,"binding.ts"));
  const {connect}=await import(sdkEntry);
  const peer=connect(extra.base,f.tokens.tech,binding.contract);
  const competing=[["candidate-f",6,client],["candidate-g",7,peer]];
  const outcomes=await Promise.all(competing.map(([key,n,c])=>c.apply(step("handoff",n),{key})));
  assert.equal(outcomes.filter(r=>r.ok).length,1,JSON.stringify(outcomes));
  const winner=outcomes.findIndex(r=>r.ok),loser=1-winner;
  if(outcomes[loser].code==="WIRE.CONFLICT"){
   outcomes[loser]=await competing[loser][2].apply(step("handoff",competing[loser][1]),{key:competing[loser][0]});
  }
  assert.equal(outcomes[loser].code,"WIRE.INVARIANT_VIOLATED",JSON.stringify(outcomes));
  const final=sql(),winningId=competing[winner][1];
  assert.deepEqual(final.rows,beforeRace.rows.map(r=>r[0]===5?[...r.slice(0,2),false,true]:r[0]===winningId?[...r.slice(0,2),true,true]:r));
  assert.deepEqual(final.journal,[...beforeRace.journal,competing[winner][0]].sort());
  assert.equal(final.audits,8);
  await extra.stop();
  assert.deepEqual(JSON.parse(f.sql("SELECT json_agg(json_build_array(station_id,n) ORDER BY station_id) FROM (SELECT station_id,count(*) n FROM ${S}.calibration WHERE current GROUP BY station_id)q").replaceAll("\n","")),[[1,1],[2,1]]);
  // Current external adoption explicitly refuses partial unique/invariant
  // mappings, even if a DBA has already installed the exact constraint.
  // Demonstrate the real boundary without any schema change on the source.
  const suffix=randomUUID().replaceAll("-","").slice(0,20);
  const external="aip_src_"+suffix,deploy="aip_deploy_"+suffix;
  const deployInfra="aip_infra_"+createHash("sha256").update(deploy).digest("hex").slice(0,52);
  assert.equal(psql("SELECT count(*) FROM pg_namespace WHERE nspname IN ('"+external+"','"+deploy+"','"+deployInfra+"')"),"0");
  psql("BEGIN; CREATE SCHEMA "+external+"; CREATE TABLE "+external+".technician(id bigint PRIMARY KEY); CREATE TABLE "+external+".station(id bigint PRIMARY KEY,label text NOT NULL); CREATE TABLE "+external+".calibration(id bigint PRIMARY KEY,station_id bigint NOT NULL REFERENCES "+external+".station(id),current boolean NOT NULL,certified boolean NOT NULL,serial text NOT NULL,supersedes_id bigint REFERENCES "+external+".calibration(id),EXCLUDE USING btree (station_id WITH =) WHERE (current=true) DEFERRABLE INITIALLY DEFERRED); COMMIT;");
  try{
   const extConfig=join(f.dir,"adopt.json"),mapping=join(f.dir,"mapping.json"),draft=join(f.dir,"adopt-draft.aip");
   const config={...JSON.parse(readFileSync(f.configPath,"utf8")),schema:deploy};
   writeFileSync(extConfig,JSON.stringify(config));
   const args=["service","introspect","--config",extConfig,"--source-schema",external,"--out",draft,"--mapping-out",mapping];
   const observed=JSON.parse(run(binary,args,{cwd:f.dir}));
   assert.equal(observed.ok,true,JSON.stringify(observed));
   writeFileSync(extConfig,JSON.stringify({...config,external_mapping:mapping}));
   const rejection=run(binary,["service","adopt-external",f.appPath,"--config",extConfig],{cwd:f.dir,allowFail:true});
   assert.notEqual(rejection.status,0);
   const rejectionBody=JSON.parse(rejection.stderr.trim()||rejection.stdout.trim());
   assert.equal(rejectionBody.code,"EXTERNAL_SCHEMA",JSON.stringify(rejectionBody));
   assert.match(JSON.stringify(rejectionBody),/부분 unique index/);
   assert.equal(psql("SELECT count(*) FROM pg_namespace WHERE nspname IN ('"+deploy+"','"+deployInfra+"')"),"0");
   assert.equal(psql("SELECT count(*) FROM pg_constraint WHERE conrelid='"+external+".calibration'::regclass AND contype='x' AND condeferrable AND condeferred"),"1");
  }finally{psql("DROP SCHEMA "+external+" CASCADE");}
  await f.restart();
  const replay=pythonRun(f,`
i=3 if binding.ID_WIRE=="safe-number-v13" else "3"
result=client.bundle([{"apply":"Calibration.certify","target":{"ids":[i]}},{"apply":"Calibration.handoff","target":{"ids":[i]}}],key="certified-handoff")
rows=binding.read_calibration(client,{"read":"Calibration","select":["id","station","current","certified"],"sort":[{"field":"id"}]})
print(json.dumps({"result":result,"rows":rows}))
`,{token:"tech"});
  assert.equal(replay.result.ok,true);assert.equal(replay.result.replayed,true);assert.deepEqual(replay.result.applied,result.applied);
  assert.deepEqual(replay.rows.map(r=>[Number(r.id),Number(r.station),r.current,r.certified]),final.rows);assert.deepEqual(sql(),final);
  console.log(JSON.stringify({wire,fingerprint:f.fingerprint,constraint,final,winner:winningId,loser:outcomes[loser].code,adopted:"EXTERNAL_SCHEMA",replay:replay.result.replayed}));
 }finally{await f.stop();}
});
