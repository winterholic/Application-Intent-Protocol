// Partial cross-definition ordinary compatibility proof. No operation or
// worker is executed. The existing full Worker/job coexistence gate remains.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {createHash} from "node:crypto";
import {mkdtempSync,rmSync,writeFileSync,readFileSync} from "node:fs";
import {tmpdir} from "node:os";
import {join} from "node:path";
import {binary,root,run,psql,startFixture,cleanupTemp} from "../test-support/service-fixture.mjs";
import {sdkEntry,tsClient} from "./final-support.mjs";
import {connectCompatibility} from "../sdk/index.ts";

const oldDefinition=`
resource Steward { fields { id: Id } }
actor Steward
resource Stock {
 fields { id: Id; steward: Steward; label: Text(1..20); amount: Int(0..100) }
 rows read when steward = actor
 expose read { select id,label,amount; sort id; budget { rows 20; depth 1; deadline 1s; cost 100 } }
 transition revise { allow steward = actor; from true; patch amount }
 expose apply revise { target id; bulk maxRows 1 }
 expose create { allow steward = actor; fields steward,label,amount }
}
`;
// Eligibility uses the existing additive-read-operation contract. This added
// operation is deliberately absent from the approved list and not invoked.
const newDefinition=oldDefinition+`operation read summary { input { label: Text } output { count: Int } allow true effect none deadline 2s implementation "unused.summary" }\n`;
const seed="INSERT INTO ${S}.steward(id) VALUES(1); INSERT INTO ${S}.stock(id,steward_id,label,amount) VALUES(1,1,'north',3),(2,1,'south',6); SELECT setval(pg_get_serial_sequence('${S}.stock','id'),50);";
const read={read:"Stock",select:["id","label","amount"],sort:[{field:"id"}]};
const names=["Stock.revise","Stock.$create"];
const infra=s=>"aip_infra_"+createHash("sha256").update(s).digest("hex").slice(0,52);
const digest=f=>psql(`SELECT facts_digest FROM ${f.schema}.aip_migrate_meta WHERE singleton`).trim();
const sql=f=>JSON.parse(psql(`SELECT json_build_object('rows',(SELECT json_agg(json_build_array(id,label,amount) ORDER BY id) FROM ${f.schema}.stock),'journal',(SELECT COALESCE(json_agg(key ORDER BY key),'[]'::json) FROM ${f.schema}.aip_idem),'audits',(SELECT count(*) FROM ${infra(f.schema)}.aip_audit))`));
after(cleanupTemp);

for(const wire of ["decimal","safe"]) test(`ordinary stock adjacent-definition compatibility (${wire})`,{timeout:120000},async()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-ordinary-compat-stock-"));
 let oldService,newService;
 try{
  const oldPath=join(dir,"old.aip"),newPath=join(dir,"new.aip"),manifest=join(dir,"manifest.json");
  writeFileSync(oldPath,oldDefinition);writeFileSync(newPath,newDefinition);
  const planned=JSON.parse(run(binary,["service","compat-plan","--old",oldPath,"--new",newPath,"--wire",wire,"--out",manifest,"--allow-resource-read","Stock","--allow-write",names[0],"--allow-write",names[1]]));
  assert.equal(planned.ok,true);assert.equal(planned.manifestVersion,"aip-operation-compatibility/2");
  assert.deepEqual(planned.resourceReads,["Stock"]);assert.deepEqual(planned.writes,names);assert.deepEqual(planned.sharedReads,[]);assert.deepEqual(planned.writeExtensions,[]);assert.deepEqual(planned.jobs,[]);
  const operatorPlan=JSON.parse(readFileSync(manifest,"utf8")).pairs[0];
  const start=definition=>startFixture({definition,seed,wire,actors:{steward:1},sdkImport:sdkEntry,config:{compatibility:{manifest}}});
  oldService=await start(oldDefinition);newService=await start(newDefinition);
  assert.equal(oldService.fingerprint,planned.oldFingerprint);assert.equal(newService.fingerprint,planned.newFingerprint);assert.notEqual(oldService.fingerprint,newService.fingerprint);
  assert.equal(digest(oldService),operatorPlan.oldFactsDigest);assert.equal(digest(newService),operatorPlan.newFactsDigest);
  const id=n=>wire==="safe"?n:String(n);
  for(const [client,server,label,value] of [[oldService,newService,"old-to-new",14],[newService,oldService,"new-to-old",27]]){
   const binding=await import(join(client.dir,"binding.ts"));
   assert.equal(binding.contractFingerprint,client.fingerprint);
   const bindingPin={fingerprint:binding.contractFingerprint,idWire:binding.contract.idWire,operations:binding.operationDescriptors??{}};
   assert.equal(bindingPin.idWire,wire==="safe"?"safe-number-v13":"decimal-string-v13");
   assert.deepEqual(Object.keys(bindingPin.operations),label==="old-to-new"?[]:["summary"]);
   assert.equal(server.serviceFingerprint,server.fingerprint);
   const selection={serverFingerprint:server.fingerprint,serverFactsDigest:digest(server),operations:[],resourceReads:["Stock"],writes:names,jobs:[]};
   const c=connectCompatibility(server.base,server.tokens.steward,bindingPin,selection);
   const expectedIdentity={version:"aip-operation-compatibility/2",serverFingerprint:server.fingerprint,serverFactsDigest:digest(server)};
   const echo=reply=>{assert.equal(reply.contractFingerprint,client.fingerprint);assert.equal(reply.idWire,bindingPin.idWire);assert.deepEqual(reply.compatibility,expectedIdentity);};
   const before=sql(server);
   const found=await c.discover();assert.deepEqual(found.operations,{});assert.deepEqual(found.resourceReads,["Stock"]);assert.deepEqual([...found.writes].sort(),[...names].sort());assert.deepEqual(found.jobs,[]);echo(found);
   const rows=await c.read(read);echo(rows);assert.deepEqual(rows.rows.map(r=>[Number(r.id),r.label,r.amount]),before.rows);
   const revise={apply:"Stock.revise",target:{ids:[id(1)]},values:{amount:value}},key="revise-"+label;
   const first=await c.apply(key,revise);assert.equal(first.ok,true);echo(first);assert.deepEqual(first.changed,[id(1)]);
   const own=(await server.post("/apply",{request:revise,key},{token:"steward"})).body;
   assert.equal(own.replayed,true);assert.deepEqual(own.changed,first.changed);
   const create={atomic:[{create:"Stock",values:{steward:id(1),label:"spare",amount:5}}]},createKey="create-"+label;
   const added=await c.apply(createKey,create);assert.equal(added.ok,true);echo(added);
   const final=sql(server);assert.deepEqual(final.rows,[[1,"north",value],[2,"south",6],[51,"spare",5]]);assert.deepEqual(final.journal,[createKey,key].sort());assert.equal(final.audits,2);
   const same=await tsClient(server,"steward");assert.deepEqual((await same.read(read)).rows.map(r=>[Number(r.id),r.label,r.amount]),final.rows);
   await server.restart();
   const python=`
import json,os,sys
x=json.loads(os.environ["COMPAT_ARGS"])
sys.path.insert(0,x["sdk"])
sys.path.insert(0,x["binding"])
import binding
from aip_sdk import connect_compatibility
assert binding.CONTRACT_FINGERPRINT==x["selected"] and binding.ID_WIRE==x["wire"]
c=connect_compatibility(x["base"],x["token"],binding.CONTRACT_FINGERPRINT,binding.ID_WIRE,{},server_fingerprint=x["server"],server_facts_digest=x["digest"],resource_reads=["Stock"],writes=x["writes"])
print(json.dumps({"catalog":c.discover(),"revise":c.apply(x["key"],x["revise"]),"create":c.apply(x["createKey"],x["create"]),"rows":c.read(x["read"])}))
`;
   const replay=JSON.parse(run("python3",["-I","-c",python],{env:{COMPAT_ARGS:JSON.stringify({sdk:join(root,"product/python"),binding:client.dir,selected:client.fingerprint,wire:bindingPin.idWire,base:server.base,token:server.tokens.steward,server:server.fingerprint,digest:digest(server),writes:names,key,revise,createKey,create,read})}}));
   for(const reply of [replay.catalog,replay.revise,replay.create,replay.rows])echo(reply);
   assert.equal(replay.revise.replayed,true);assert.deepEqual(replay.revise.changed,first.changed);
   assert.equal(replay.create.replayed,true);assert.deepEqual(replay.create.applied,added.applied);
   assert.deepEqual(replay.rows.rows.map(r=>[Number(r.id),r.label,r.amount]),final.rows);assert.deepEqual(sql(server),final);
   assert.ok(readFileSync(client.configPath,"utf8").includes('"compatibility"'));
   assert.equal(JSON.parse(readFileSync(client.configPath,"utf8")).workers,undefined);
   console.log(JSON.stringify({wire,label,selected:client.fingerprint,server:server.fingerprint,final,replay:true}));
  }
 }finally{try{await newService?.stop()}finally{try{await oldService?.stop()}finally{rmSync(dir,{recursive:true,force:true})}}}
});
