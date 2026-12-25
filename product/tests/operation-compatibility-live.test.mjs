// This test exercises actual signed product sessions, managed PG migration,
// worker and both generated SDK binding directions. Run only on guarded test DB.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { after, test } from "node:test";
import { binary, cleanupTemp, root, run, startFixture } from "../test-support/service-fixture.mjs";
import { requireTestDatabase } from "../test-support/postgres-guard.mjs";
import { connectCompatibilityReads } from "../sdk/index.ts";

const database = requireTestDatabase().raw;
const version = "aip-operation-compatibility/1";
const old = `resource Member { fields { id: Id } rows read when id = actor }
actor Member
operation read existing { input { text: Text } output { length: Int } allow actor != null effect none deadline 2s implementation "compute.length" }
operation read denied { input {} output { length: Int } allow false effect none deadline 2s implementation "compute.denied" }
operation read unlisted { input {} output { length: Int } allow true effect none deadline 2s implementation "compute.denied" }
`;
const newer = old + `operation read added { input {} output { length: Int } allow true effect none deadline 2s implementation "compute.denied" }\n`;
const tightened = newer.replace("allow actor != null", "allow false");
const ext = { "compute.mjs": `export function length(input) { return {length: [...input.text].length}; } export function denied() { return {length: 1}; }` };
const fixtures=[];
after(async()=>{for(const f of fixtures) await f.stop(); cleanupTemp();});

function catalog(path){return JSON.parse(run(binary,["service","catalog",path]));}
async function startServer(f,path){
 const child=spawn(binary,["service","serve",path,"--config",f.configPath],{cwd:root,env:{...process.env,AIP_TEST_DATABASE:database},stdio:["ignore","pipe","pipe"]});
 let stdout="",stderr="";
 child.stdout.setEncoding("utf8");child.stderr.setEncoding("utf8");child.stderr.on("data",s=>stderr+=s);
 try {
  const listening=await new Promise((resolve,reject)=>{
   const timer=setTimeout(()=>reject(new Error(`startup timeout ${stderr}`)),20_000);
   child.stdout.on("data",s=>{stdout+=s;if(!stdout.includes("\n"))return;clearTimeout(timer);try{const v=JSON.parse(stdout.split("\n")[0]);if(v.ok&&v.event==="listening")resolve(v);else reject(new Error(stdout));}catch(e){reject(e);}});
   child.once("exit",code=>{clearTimeout(timer);reject(new Error(`startup exit ${code} ${stdout} ${stderr}`));});
  });
  return {child,base:`http://${listening.address}`};
 } catch(error){await stopServer(child);throw error;}
}
async function stopServer(child){if(child&&child.exitCode===null&&child.signalCode===null) await new Promise(done=>{child.once("exit",done);child.kill("SIGTERM");});}
async function post(base,path,body,token,fp){
 const headers={"content-type":"application/json"};if(token)headers.authorization=`Bearer ${token}`;if(fp)headers["x-aip-contract"]=fp;
 const response=await fetch(base+path,{method:"POST",headers,body:JSON.stringify(body),redirect:"error"});
 return response.json();
}
const operation={operation:"existing",input:{text:"abc"}};
const discovery={compatibility:version};
const allowed=["existing","denied"];
const code=expected=>({code:expected});

async function bothSdk(base,f,selected,peer,generatedTs){
 const binding=(await import(pathToFileURL(generatedTs).href)).contract;
 const client=connectCompatibilityReads(base,f.tokens.user,binding,{serverFingerprint:peer.contractFingerprint,serverFactsDigest:peer.executionDigest,allowedOperations:allowed});
 assert.deepEqual(await client.operation("existing",{text:"abc"}),{length:3});
 await assert.rejects(client.operation("denied",{}),code("WIRE.ACCESS_DENIED"));
 await assert.rejects(client.operation("unlisted",{}),code("WIRE.NOT_EXPOSED"));
 const py=`import json,sys\nfrom aip_sdk import connect_compatibility_reads,AipError\nselected,peer=json.loads(sys.argv[3]),json.loads(sys.argv[4])\nc=connect_compatibility_reads(sys.argv[1],sys.argv[2],selected['contractFingerprint'],selected['idWire'],selected['operations'],server_fingerprint=peer['contractFingerprint'],server_facts_digest=peer['executionDigest'],allowed_operations=['existing','denied'])\nassert c.operation('existing',{'text':'abc'})=={'length':3}\ntry:\n c.operation('denied',{})\nexcept AipError as e:\n assert e.code=='WIRE.ACCESS_DENIED'\nelse: raise AssertionError('denied operation succeeded')\n`;
 run("python3",["-c",py,base,f.tokens.user,JSON.stringify(selected),JSON.stringify(peer)],{env:{PYTHONPATH:join(root,"product/python")}});
 const response=await post(base,"/capabilities",discovery,f.tokens.user,selected.contractFingerprint);
 assert.deepEqual(response,{ok:true,contractFingerprint:selected.contractFingerprint,idWire:selected.idWire,compatibility:{version,serverFingerprint:peer.contractFingerprint,serverFactsDigest:peer.executionDigest},operations:{existing:peer.operations.existing,denied:peer.operations.denied}});
 for(const [route,body,fp,want] of [["/operation",{operation:"unlisted",input:{}},selected.contractFingerprint,"WIRE.CONTRACT_MISMATCH"],["/operation",{operation:"added",input:{}},selected.contractFingerprint,"WIRE.CONTRACT_MISMATCH"],["/operation",operation,"f".repeat(64),"WIRE.CONTRACT_MISMATCH"],["/read",{query:{read:"Member",select:["id"]}},selected.contractFingerprint,"WIRE.CONTRACT_MISMATCH"],["/apply",{key:"never",request:{}},selected.contractFingerprint,"WIRE.CONTRACT_MISMATCH"]]){
  assert.equal((await post(base,route,body,f.tokens.user,fp)).code,want,route);
 }
 assert.equal((await post(base,"/operation",operation,null,selected.contractFingerprint)).code,"WIRE.UNAUTHENTICATED");
 assert.equal((await post(base,"/capabilities",discovery,null,selected.contractFingerprint)).code,"WIRE.UNAUTHENTICATED");
 const normal=await post(base,"/capabilities",{},f.tokens.user);
 assert.equal(normal.contractFingerprint,peer.contractFingerprint);assert.equal(normal.compatibility,undefined);
}

test("operator approved common reads coexist across actual PG deployment migration, denied/private policy cannot downgrade",{timeout:180_000},async()=>{
 const f=await startFixture({definition:old,seed:"INSERT INTO ${S}.member(id) VALUES(1)",extensions:ext,serve:false,sdkImport:join(root,"product/sdk/index.ts")}); fixtures.push(f);
 const newPath=join(f.dir,"new.aip"),tightPath=join(f.dir,"tight.aip"),newBinding=join(f.dir,"new-binding.ts");
 writeFileSync(newPath,newer);writeFileSync(tightPath,tightened);
 const oldCat=catalog(f.appPath),newCat=catalog(newPath);assert.notEqual(oldCat.contractFingerprint,newCat.contractFingerprint);
 run(binary,["service","gen",newPath,"--out",newBinding,"--sdk-import",join(root,"product/sdk/index.ts")]);
 const manifest={manifestVersion:version,pairs:[{oldDefinition:old,newDefinition:newer,oldFactsDigest:oldCat.executionDigest,newFactsDigest:newCat.executionDigest,oldFingerprint:oldCat.contractFingerprint,newFingerprint:newCat.contractFingerprint,idWire:oldCat.idWire,allowSharedReads:allowed}]};
 const original=JSON.parse(readFileSync(f.configPath,"utf8"));
 // Unconfigured binary must retain original strict behavior.
 let active=await startServer(f,f.appPath);
 try {
  assert.equal((await post(active.base,"/operation",operation,f.tokens.user,newCat.contractFingerprint)).code,"WIRE.CONTRACT_MISMATCH");
  assert.equal((await post(active.base,"/capabilities",discovery,f.tokens.user,newCat.contractFingerprint)).ok,false);
 } finally {await stopServer(active.child);}
 writeFileSync(join(f.dir,"compatibility.json"),JSON.stringify(manifest));
 writeFileSync(f.configPath,JSON.stringify({...original,operation_compatibility_manifest:"compatibility.json"}));
 active=await startServer(f,f.appPath);
 try {
  await bothSdk(active.base,f,newCat,oldCat,newBinding);
  const plan=JSON.parse(run(binary,["service","migrate",newPath,"--config",f.configPath]));
  assert.equal(plan.blocked,false);run(binary,["service","migrate",newPath,"--config",f.configPath,"--apply",plan.digest]);
  assert.equal((await post(active.base,"/operation",operation,f.tokens.user,newCat.contractFingerprint)).code,"WIRE.DEPLOYMENT_CHANGED");
  assert.equal((await post(active.base,"/capabilities",discovery,f.tokens.user,newCat.contractFingerprint)).code,"WIRE.DEPLOYMENT_CHANGED");
 } finally {await stopServer(active.child);}
 active=await startServer(f,newPath);
 try {
  await bothSdk(active.base,f,oldCat,newCat,join(f.dir,"binding.ts"));
  const plan=JSON.parse(run(binary,["service","migrate",tightPath,"--config",f.configPath]));
  assert.equal(plan.blocked,false);run(binary,["service","migrate",tightPath,"--config",f.configPath,"--apply",plan.digest]);
  assert.equal((await post(active.base,"/operation",operation,f.tokens.user,oldCat.contractFingerprint)).code,"WIRE.DEPLOYMENT_CHANGED");
 } finally {await stopServer(active.child);}
 const rejected=spawnSync(binary,["service","serve",tightPath,"--config",f.configPath],{cwd:root,env:{...process.env,AIP_TEST_DATABASE:database},encoding:"utf8",timeout:15000});
 assert.equal(rejected.error,undefined);assert.notEqual(rejected.status,0,"tightened current policy is outside approved pair");
 writeFileSync(f.configPath,JSON.stringify(original));
 active=await startServer(f,tightPath);
 try {assert.equal((await post(active.base,"/operation",operation,f.tokens.user,catalog(tightPath).contractFingerprint)).code,"WIRE.ACCESS_DENIED");}
 finally {await stopServer(active.child);}
});
