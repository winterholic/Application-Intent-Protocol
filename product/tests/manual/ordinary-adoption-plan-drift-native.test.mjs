// Independent source-owner DDL between explicit adoption planning and ACK.
// All source/deployment schemas belong to this disposable test database.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {createHash,randomUUID} from "node:crypto";
import {readFileSync,writeFileSync} from "node:fs";
import {join} from "node:path";
import {spawn} from "node:child_process";
import {once} from "node:events";
import {cleanupTemp,startFixture,psql,run,binary,root} from "../../test-support/service-fixture.mjs";
import {requireTestDatabase} from "../../test-support/postgres-guard.mjs";
import {pythonRun,tsClient,sdkEntry} from "../final-support.mjs";

const definition=readFileSync(new URL("../fixtures/ordinary-adoption-plan-drift/app.aip",import.meta.url),"utf8");
const db=requireTestDatabase().raw;
const infrastructure=schema=>"aip_infra_"+createHash("sha256").update(schema).digest("hex").slice(0,52);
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

for(const wire of ["decimal","safe"])test("ordinary adoption plan source drift acknowledgement ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition,seed:"INSERT INTO ${S}.delivery_clerk(id) VALUES(1);",wire,actors:{clerk:1},sdkImport:sdkEntry,serve:false});
 const suffix=randomUUID().replaceAll("-","").slice(0,20);
 const src="aip_src_"+suffix,schema="aip_deploy_"+suffix,infra=infrastructure(schema);
 const config=join(f.dir,"adopt.json"),mapping=join(f.dir,"mapping.json"),draft=join(f.dir,"adopt-draft.aip");
 const settings={...JSON.parse(readFileSync(f.configPath,"utf8")),schema};
 const aip=(...args)=>JSON.parse(run(binary,["service",...args],{cwd:f.dir}));
 const rejected=(code,...args)=>{
  const r=run(binary,["service",...args],{cwd:f.dir,allowFail:true});
  assert.equal(r.signal,null);assert.notEqual(r.status,0);const body=JSON.parse(r.stderr.trim()||r.stdout.trim());
  assert.equal(body.code,code,JSON.stringify(body));return body;
 };
 const absent=()=>assert.equal(psql("SELECT count(*) FROM pg_namespace WHERE nspname IN ('"+schema+"','"+infra+"')"),"0");
 const structure=()=>JSON.parse(psql("SELECT json_build_object('columns',(SELECT json_agg(json_build_array(table_name,column_name,data_type,is_nullable,column_default) ORDER BY table_name,column_name) FROM information_schema.columns WHERE table_schema='"+src+"'),'constraints',(SELECT json_agg(pg_get_constraintdef(c.oid) ORDER BY r.relname,c.conname) FROM pg_constraint c JOIN pg_class r ON r.oid=c.conrelid JOIN pg_namespace n ON n.oid=r.relnamespace WHERE n.nspname='"+src+"'))"));
 const plan=()=>aip("adopt-external",f.appPath,"--config",config);
 const apply=digest=>aip("adopt-external",f.appPath,"--config",config,"--apply",digest);
 const id=n=>wire==="safe"?Number(n):String(n);
 const canonical=x=>{assert.equal(typeof x,wire==="safe"?"number":"string");return String(x);};
 let primary,created=false,ownsDeployment=false;
 try{
  assert.equal(psql("SELECT count(*) FROM pg_namespace WHERE nspname IN ('"+src+"','"+schema+"','"+infra+"')"),"0");
  // Arm cleanup only after the exact new namespaces have been proven absent.
  // Unexpected planner side effects before ACK are still test-owned.
  ownsDeployment=true;
  psql("BEGIN; CREATE SCHEMA "+src+"; CREATE TABLE "+src+".delivery_clerk(id bigint PRIMARY KEY); CREATE TABLE "+src+".delivery_lot(id bigint PRIMARY KEY,label text NOT NULL); CREATE TABLE "+src+".specimen_delivery(id bigserial PRIMARY KEY,lot_id bigint NOT NULL REFERENCES "+src+".delivery_lot(id),label text NOT NULL,accepted boolean NOT NULL); INSERT INTO "+src+".delivery_clerk(id) VALUES(1); INSERT INTO "+src+".delivery_lot(id,label) VALUES(1,'linen lot'); COMMIT;");
  created=true;
  writeFileSync(config,JSON.stringify(settings));
  assert.equal(aip("introspect","--config",config,"--source-schema",src,"--out",draft,"--mapping-out",mapping).ok,true);
  const mapBytes=readFileSync(mapping,"utf8");
  const mapped=JSON.parse(mapBytes);
  assert.deepEqual(Object.keys(mapped.tables.SpecimenDelivery.columns).sort(),["accepted","id","label","lot"]);
  writeFileSync(config,JSON.stringify({...settings,external_mapping:mapping}));

  // An independent source-owner DDL change, not an AIP migration. An extra
  // NOT NULL column without a default prevents complete mapped creates.
  const originalStructure=structure();
  psql("ALTER TABLE "+src+".specimen_delivery ADD COLUMN intake_note text NOT NULL");
  const impossibleStructure=structure();
  assert.notDeepEqual(impossibleStructure,originalStructure);
  const incompatible=rejected("EXTERNAL_SCHEMA","adopt-external",f.appPath,"--config",config);
  assert.match(JSON.stringify(incompatible),/NOT NULL/);absent();assert.deepEqual(structure(),impossibleStructure);
  psql("ALTER TABLE "+src+".specimen_delivery DROP COLUMN intake_note");
  assert.deepEqual(structure(),originalStructure);

  psql("INSERT INTO "+src+".specimen_delivery(lot_id,label,accepted) VALUES(1,'initial specimen',false)");
  const firstPlan=plan();
  assert.equal(firstPlan.ok,true);assert.deepEqual(firstPlan.businessDDL,[]);absent();
  assert.equal(firstPlan.oldFactsDigest,null);
  assert.deepEqual(structure(),originalStructure);

  // A different, allowed source structure now has an unmapped nullable
  // column and independent value. Old ACK must not silently adopt it.
  psql("ALTER TABLE "+src+".specimen_delivery ADD COLUMN intake_note text; UPDATE "+src+".specimen_delivery SET intake_note='source owner note' WHERE id=1");
  const changedStructure=structure();
  assert.notDeepEqual(changedStructure,originalStructure);
  const business=()=>JSON.parse(psql("SELECT json_agg(json_build_array(id::text,lot_id::text,label,accepted,intake_note) ORDER BY id) FROM "+src+".specimen_delivery"));
  const initialRows=[["1","1","initial specimen",false,"source owner note"]];
  assert.deepEqual(business(),initialRows);
  const fresh=plan();assert.equal(fresh.ok,true);assert.deepEqual(fresh.businessDDL,[]);absent();
  for(const field of ["structureDigest","factsDigest","digest"])assert.notEqual(fresh[field],firstPlan[field],field);
  assert.equal(fresh.oldFactsDigest,null);
  assert.deepEqual(Object.keys(fresh.facts.resources.SpecimenDelivery.fields).sort(),["accepted","id","label","lot"]);
  assert.equal(readFileSync(mapping,"utf8"),mapBytes);

  // Existing exact ACK rule, not an authorization event. Deliberately
  // refuse the previous plan while current source remains untouched.
  rejected("PLAN_CHANGED","adopt-external",f.appPath,"--config",config,"--apply",firstPlan.digest);
  absent();assert.deepEqual(structure(),changedStructure);assert.deepEqual(business(),initialRows);
  const approved=apply(fresh.digest);
  assert.equal(approved.ok,true);assert.equal(approved.digest,fresh.digest);assert.equal(approved.factsDigest,fresh.factsDigest);assert.deepEqual(approved.businessDDL,[]);
  const metadata=()=>JSON.parse(psql("SELECT json_build_object('facts',(SELECT facts_digest FROM "+schema+".aip_migrate_meta WHERE singleton),'structure',(SELECT structure_digest FROM "+schema+".aip_migrate_meta WHERE singleton),'journal',(SELECT json_agg(plan_digest ORDER BY id) FROM "+schema+".aip_migrate_journal))"));
  const marker=metadata();assert.deepEqual(marker,{facts:fresh.factsDigest,structure:fresh.structureDigest,journal:[fresh.digest]});
  const repeated=apply(fresh.digest);assert.equal(repeated.ok,true);assert.equal(repeated.alreadyApplied,true);assert.equal(repeated.digest,fresh.digest);
  assert.deepEqual(metadata(),marker);assert.deepEqual(structure(),changedStructure);assert.deepEqual(business(),initialRows);
  assert.equal(readFileSync(mapping,"utf8"),mapBytes);
  assert.deepEqual(JSON.parse(psql("SELECT json_agg(column_name ORDER BY column_name) FROM information_schema.columns WHERE table_schema='"+schema+"' AND table_name='specimen_delivery'")),["accepted","id","label","lot_id"]);

  // Real service against the adopted view. Same source remains externally
  // owned and its extra field is neither exposed nor assigned by SDK writes.
  assert.equal(aip("provision","--config",config).ok,true);
  assert.equal(aip("principal","--config",config,"bind","--subject","clerk","--actor","1").ok,true);
  primary=await launch(f.appPath,config,f.fingerprint);
  const env={base:primary.base,dir:f.dir,tokens:f.tokens};
  let client=await tsClient(env,"clerk");
  const query={read:"SpecimenDelivery",select:["id","lot","label","accepted"],sort:[{field:"id",dir:"asc"}],limit:12};
  const verifyReads=async(expected)=>{
   const projected=expected.map(x=>x.slice(0,4));
   const rows=(await client.read(query)).rows;
   assert.deepEqual(rows.map(x=>[canonical(x.id),canonical(x.lot),x.label,x.accepted]),projected);
   assert.ok(rows.every(x=>Object.keys(x).sort().join(",")==="accepted,id,label,lot"));
   const py=pythonRun(env,`
q=json.loads(os.environ["QUERY"])
rows=binding.read_specimen_delivery(client,q)
kind=int if binding.ID_WIRE=="safe-number-v13" else str
for row in rows:
 assert type(row["id"]) is kind and type(row["lot"]) is kind
 assert set(row)=={"id","lot","label","accepted"}
print(json.dumps([[str(row["id"]),str(row["lot"]),row["label"],row["accepted"]] for row in rows]))
`,{token:"clerk",env:{QUERY:JSON.stringify(query)}});
   assert.deepEqual(py,projected);
  };
  await verifyReads(initialRows);
  const create={create:"SpecimenDelivery",values:{lot:id(1),label:"second specimen",accepted:true}};
  const settled=await client.bundle({atomic:[create]},{key:"delivery-create"});
  assert.equal(settled.ok,true,JSON.stringify(settled));assert.equal(settled.created.length,1);
  const inserted=settled.created[0].id;canonical(inserted);assert.notEqual(String(inserted),"1");
  const afterCreate=[...initialRows,[String(inserted),"1","second specimen",true,null]];
  assert.deepEqual(business(),afterCreate);await verifyReads(afterCreate);
  const revise=pythonRun(env,`
kind=int if binding.ID_WIRE=="safe-number-v13" else str
r=binding.apply_specimen_delivery_revise(client,{"ids":[kind(1)]},values={"label":"initial specimen checked","accepted":True},key="delivery-revise")
assert r["ok"] and r["changed"]==[kind(1)]
print(json.dumps({"changed":r["changed"]}))
`,{token:"clerk"});
  assert.deepEqual(revise,{changed:[id(1)]});
  client=await tsClient(env,"clerk");
  const finalRows=[["1","1","initial specimen checked",true,"source owner note"],afterCreate[1]];
  assert.deepEqual(business(),finalRows);await verifyReads(finalRows);
  assert.deepEqual(structure(),changedStructure);assert.deepEqual(metadata(),marker);
  const receipts=()=>JSON.parse(psql("SELECT json_agg(key ORDER BY key) FROM "+schema+".aip_idem"));
  assert.deepEqual(receipts(),["delivery-create","delivery-revise"]);

  await primary.stop();primary=await launch(f.appPath,config,f.fingerprint);env.base=primary.base;
  client=await tsClient(env,"clerk");
  const again=await client.bundle({atomic:[create]},{key:"delivery-create"});assert.equal(again.ok,true);assert.equal(again.replayed,true);assert.deepEqual(again.created,settled.created);
  const pyReplay=pythonRun(env,`
kind=int if binding.ID_WIRE=="safe-number-v13" else str
r=binding.apply_specimen_delivery_revise(client,{"ids":[kind(1)]},values={"label":"initial specimen checked","accepted":True},key="delivery-revise")
assert r["ok"] and r["replayed"] and r["changed"]==[kind(1)]
print(json.dumps({"replayed":r["replayed"]}))
`,{token:"clerk"});
  assert.deepEqual(pyReplay,{replayed:true});assert.deepEqual(business(),finalRows);await verifyReads(finalRows);
  assert.deepEqual(receipts(),["delivery-create","delivery-revise"]);assert.deepEqual(metadata(),marker);assert.deepEqual(structure(),changedStructure);
  assert.equal(psql("SELECT count(*) FROM "+infra+".aip_audit"),"2");
  console.log(JSON.stringify({wire,old:firstPlan.digest,current:fresh.digest,structure:fresh.structureDigest,marker,initialRows,finalRows,receipts:receipts(),replayed:true}));
 }finally{
  try{await primary?.stop();}
  finally{
   try{if(ownsDeployment)psql("DROP SCHEMA IF EXISTS "+schema+" CASCADE; DROP SCHEMA IF EXISTS "+infra+" CASCADE");}
   finally{
    try{if(created)psql("DROP SCHEMA "+src+" CASCADE");}
    finally{await f.stop();}
   }
  }
 }
});
