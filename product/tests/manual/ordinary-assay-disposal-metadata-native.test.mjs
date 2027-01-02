// Independent ordinary metadata+physical disposal; real CLI/PG and generated SDK.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {createHash} from "node:crypto";
import {existsSync,readFileSync,rmSync} from "node:fs";
import {basename,dirname,join} from "node:path";
import {pathToFileURL} from "node:url";
import {binary,cleanupTemp,run,startFixture} from "../../test-support/service-fixture.mjs";
import {pythonRun,tsClient,sdkEntry} from "../final-support.mjs";
const source=readFileSync(new URL("../fixtures/ordinary-assay-disposal-metadata/app.aip",import.meta.url),"utf8");
const core="ab531943-668d-4e56-9c5e-bafa7fb3cc40";
const survivorCore="dc531943-668d-4e56-9c5e-bafa7fb3cc40";
const survivor="cafe44b0-064e-42ba-bcff-57490627a19a";
const survivorTime="2026-05-03T13:45:00Z";
const origin="bafe44b0-064e-42ba-bcff-57490627a19a";
const latest="0746029a-b389-4dd2-ad03-dcbbfa15d65e";
const absent="eb8532b9-adc3-449d-9758-ff82155725f4";
const beforeTime="2026-05-02T07:30:00Z";
const afterTime="2026-05-04T18:15:00Z";
const seed=
 "INSERT INTO ${S}.analyst(id,label) VALUES (7,'Juniper'),(8,'Mica');"+
 "INSERT INTO ${S}.shelf(id,label) VALUES (13,'Quartz'),(14,'Other shelf');"+
 "INSERT INTO ${S}.core_run(id,shelf_id,title) VALUES ('"+core+"',13,'Granite core'),('"+survivorCore+"',13,'Basalt core');"+
 "INSERT INTO ${S}.assay_receipt(id) VALUES (41),(53),(67);"+
 "INSERT INTO ${S}.assay(id,core_id,analyst_id,receipt_id,measured,label) VALUES ('"+origin+"','"+core+"',7,41,'"+beforeTime+"','Origin section'),('"+latest+"','"+core+"',7,67,'"+afterTime+"','Follow-up section'),('"+survivor+"','"+survivorCore+"',8,53,'"+survivorTime+"','Basalt section');"+
 "UPDATE ${S}.assay_receipt SET assay_id=CASE id WHEN 41 THEN '"+origin+"'::uuid WHEN 53 THEN '"+survivor+"'::uuid ELSE '"+latest+"'::uuid END;"+
 "INSERT INTO ${S}.origin_marker(id,core_id,assay_id) VALUES(5,'"+core+"','"+origin+"'),(6,'"+survivorCore+"','"+survivor+"');"+
 "UPDATE ${S}.core_run SET newest_id='"+latest+"',measured='"+afterTime+"' WHERE id='"+core+"';"+
 "UPDATE ${S}.core_run SET newest_id='"+survivor+"',measured='"+survivorTime+"' WHERE id='"+survivorCore+"';"+
 "UPDATE ${S}.shelf SET newest_id='"+latest+"',lead_id=7,display='Juniper',core_title='Granite core',measured='"+afterTime+"' WHERE id=13;";
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary keyed disposal metadata and deletion projection "+wire,{timeout:120000},async()=>{
 const f=await startFixture({definition:source,seed,wire,actors:{owner:7,other:8},sdkImport:sdkEntry});
 try{
  const binding=await import(pathToFileURL(join(f.dir,"binding.ts")).href+"?disposal="+wire);
  const desc=binding.contract.operations.inspectDisposal;
  assert.deepEqual(desc.input.assayId,{type:"Uuid",nullable:false});
  assert.deepEqual(desc.output.coreId,{type:"Uuid",nullable:false});
  assert.deepEqual(desc.output.origin,{type:"Bool",nullable:false});
  assert.deepEqual(desc.output.shelfId,{type:"Id",nullable:true});
  const id=n=>wire==="safe"?n:String(n);
  const sql=f.sql;
  const snapshot=()=>JSON.parse(sql("SELECT jsonb_build_object('assays',(SELECT jsonb_agg(to_jsonb(a) ORDER BY id) FROM ${S}.assay a),'receipts',(SELECT jsonb_agg(to_jsonb(r) ORDER BY id) FROM ${S}.assay_receipt r),'origins',(SELECT jsonb_agg(to_jsonb(o) ORDER BY id) FROM ${S}.origin_marker o),'cores',(SELECT jsonb_agg(to_jsonb(c) ORDER BY id) FROM ${S}.core_run c),'shelves',(SELECT jsonb_agg(to_jsonb(s) ORDER BY id) FROM ${S}.shelf s),'analysts',(SELECT jsonb_agg(to_jsonb(a) ORDER BY id) FROM ${S}.analyst a))"));
  const audits=target=>JSON.parse(run(binary,["service","audit","--config",f.configPath,"list","--resource","Assay","--target-id",target]));
  const owner=await tsClient(f,"owner"),other=await tsClient(f,"other");
  const before=snapshot(),initialAudit=audits(latest);
  assert.equal(before.assays.length,3);assert.equal(before.receipts.length,3);assert.equal(before.origins.length,2);
  assert.deepEqual(before.receipts.map(r=>[r.id,r.assay_id]),[[41,origin],[53,survivor],[67,latest]]);
  assert.deepEqual(before.shelves[1],{id:14,label:"Other shelf",newest_id:null,lead_id:null,display:null,core_title:null,measured:null});
  assert.deepEqual([before.shelves[0].newest_id,before.shelves[0].lead_id,before.shelves[0].display,before.shelves[0].core_title],[latest,7,"Juniper","Granite core"]);
  assert.equal(new Date(before.shelves[0].measured).toISOString(),new Date(afterTime).toISOString());
  const firstMetadata={coreId:core,origin:true,shelfId:id(13)};
  const nextMetadata={coreId:core,origin:false,shelfId:null};
  assert.deepEqual(await owner.operation("inspectDisposal",{assayId:origin}),firstMetadata);
  assert.deepEqual(await owner.operation("inspectDisposal",{assayId:latest}),nextMetadata);
  const py=pythonRun(f,`
print(json.dumps([client.operation("inspectDisposal",{"assayId":os.environ["ORIGIN"]}),client.operation("inspectDisposal",{"assayId":os.environ["LATEST"]})]))
`,{token:"owner",env:{ORIGIN:origin,LATEST:latest}});
  assert.deepEqual(py,[firstMetadata,nextMetadata]);
  assert.deepEqual(snapshot(),before,"metadata operation is read-only");
  assert.deepEqual(audits(latest),initialAudit);
  await assert.rejects(other.operation("inspectDisposal",{assayId:latest}),{code:"WIRE.ACCESS_DENIED"});
  await assert.rejects(owner.operation("inspectDisposal",{assayId:absent}),{code:"WIRE.ACCESS_DENIED"});
  assert.deepEqual(snapshot(),before,"same denied/missing code, all business and projection rows unchanged");
  assert.deepEqual(audits(latest),initialAudit);
  const refused=await other.bundle({atomic:[{apply:"Assay.discard",target:{ids:[latest]}}]},{key:"other-discard"});
  assert.equal(refused.ok,false,JSON.stringify(refused));assert.equal(refused.code,"WIRE.FORBIDDEN",JSON.stringify(refused));assert.deepEqual(snapshot(),before);assert.deepEqual(audits(latest),initialAudit);
  const mutation={atomic:[{apply:"Assay.discard",target:{ids:[latest]}}]};
  const result=await owner.bundle(mutation,{key:"owner-discard"});
  assert.equal(result.ok,true,JSON.stringify(result));
  assert.equal(sql("SELECT count(*) FROM ${S}.assay WHERE id='"+latest+"'"),"0");
  assert.equal(sql("SELECT count(*) FROM ${S}.assay_receipt WHERE assay_id='"+latest+"'"),"0");
  assert.equal(sql("SELECT assay_id::text FROM ${S}.assay_receipt WHERE assay_id='"+origin+"'"),origin);
  const after=snapshot();
  assert.deepEqual(after.assays,before.assays.filter(a=>a.id!==latest));
  assert.deepEqual(after.receipts,before.receipts.filter(a=>a.assay_id!==latest));
  assert.deepEqual(after.origins,before.origins);
  assert.deepEqual(after.analysts,before.analysts);
  assert.deepEqual(after.cores.find(c=>c.id===survivorCore),before.cores.find(c=>c.id===survivorCore),"other core unchanged");
  for(const field of ["newest_id","lead_id","display","core_title","measured"])assert.notEqual(after.shelves[0][field],before.shelves[0][field],field+" must genuinely change");
  assert.deepEqual(after.shelves[1],before.shelves[1],"unrelated shelf unchanged");
  const parentOracle=JSON.parse(sql("SELECT json_build_array(newest_id,to_char(measured AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"')) FROM ${S}.core_run WHERE id='"+core+"'"));
  const shelfOracle=JSON.parse(sql("SELECT json_build_array(newest_id,lead_id,display,core_title,to_char(measured AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"')) FROM ${S}.shelf WHERE id=13"));
  assert.deepEqual(parentOracle,[origin,beforeTime]);
  assert.deepEqual(shelfOracle,[survivor,8,"Mica","Basalt core",survivorTime]);
  const reader=await tsClient(f,"owner");
  const canonicalTime=value=>{assert.equal(typeof value,"string");return new Date(value).toISOString();};
  const cores=(await reader.read({read:"CoreRun",select:["id","newest","measured"]})).rows;
  assert.deepEqual(cores.map(r=>({...r,measured:canonicalTime(r.measured)})).sort((a,b)=>a.id.localeCompare(b.id)),[{id:core,newest:origin,measured:canonicalTime(beforeTime)},{id:survivorCore,newest:survivor,measured:canonicalTime(survivorTime)}]);
  const shelves=(await reader.read({read:"Shelf",select:["id","newest","lead","display","coreTitle","measured"],sort:[{field:"id",dir:"asc"}]})).rows;
  assert.deepEqual(shelves.map(r=>({...r,measured:r.measured===null?null:canonicalTime(r.measured)})),[{id:id(13),newest:survivor,lead:id(8),display:"Mica",coreTitle:"Basalt core",measured:canonicalTime(survivorTime)},{id:id(14),newest:null,lead:null,display:null,coreTitle:null,measured:null}]);
  const deletionAudit=audits(latest);
  assert.deepEqual([deletionAudit.audit[0].transition,deletionAudit.audit[0].after],["discard",null]);
  assert.equal(deletionAudit.audit.length,initialAudit.audit.length+1);
  assert.equal((await owner.bundle(mutation,{key:"owner-discard"})).ok,true);
  assert.deepEqual(snapshot(),after);assert.deepEqual(audits(latest),deletionAudit);
  console.log(JSON.stringify({wire,descriptor:desc.output,firstMetadata,nextMetadata,denial:"WIRE.ACCESS_DENIED",parentOracle,shelfOracle,deleteAudit:deletionAudit.audit[0].transition,reverseReceiptCount:after.receipts.length}));
 }finally{
  const child=f.child;
  assert.match(f.schema,/^aip_sem_[0-9a-f]{24}$/u);
  const infra="aip_infra_"+createHash("sha256").update(f.schema).digest("hex").slice(0,52);
  await f.stop();
  assert.ok(child&&Number.isSafeInteger(child.pid)&&(child.exitCode!==null||child.signalCode!==null),"owned service exited");
  assert.equal(f.sql("SELECT to_regnamespace('"+f.schema+"') IS NULL AND to_regnamespace('"+infra+"') IS NULL"),"t","owned schema pair removed");
  assert.match(basename(f.dir),/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/u);
  assert.match(basename(dirname(f.dir)),/^aip-semantic-/u);
  rmSync(f.dir,{recursive:true,force:true});
  assert.equal(existsSync(f.dir),false,"owned fixture temp directory removed");
  console.log("NATIVE_ASSAY_DISPOSAL_CLEANUP "+JSON.stringify({wire,pid:child.pid,exited:true,schema:f.schema,infra,schemaPairAbsent:true,tempRemoved:true}));
 }
});
