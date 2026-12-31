// Explicit manual artifact test. The consumer runs from a relocated kit and
// installed npm tarball. No runtime or SDK source import is available there.
import assert from "node:assert/strict";
import {test} from "node:test";
import {createHash,randomUUID} from "node:crypto";
import {cpSync,mkdirSync,mkdtempSync,readFileSync,rmSync,writeFileSync} from "node:fs";
import {tmpdir} from "node:os";
import {join,resolve} from "node:path";
import {spawn,spawnSync} from "node:child_process";
import {once} from "node:events";
import {requireTestDatabase} from "../../test-support/postgres-guard.mjs";

const input=process.env.AIP_PRODUCT_KIT_DIR;
assert.ok(input,"explicit AIP_PRODUCT_KIT_DIR is required");
const artifact=resolve(input);
const tsc=process.env.AIP_TSC,types=process.env.AIP_TS_TYPE_ROOTS;
assert.ok(tsc&&types,"explicit pinned AIP_TSC and AIP_TS_TYPE_ROOTS required");
const db=requireTestDatabase().raw;
const definition=`
actor Inspector
resource Inspector { fields { id: Id } }
enum Stage { OPEN, REVIEWED }
resource Calibration {
 fields { id: Id; inspector: Inspector; label: Text(1..60); stage: Stage }
 rows read when inspector = actor
 expose read { select id,label,stage; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
 expose create { allow inspector = actor; fields inspector,label,stage }
 transition review { from stage = OPEN; allow inspector = actor; to stage = REVIEWED }
 expose apply review { target id; bulk maxRows 1 }
}
`;
const consumer=`
import assert from "node:assert/strict";
import {connect} from "@aip/sdk";
import {contract} from "./binding.ts";
assert.ok(import.meta.resolve("@aip/sdk").includes("/node_modules/@aip/sdk/"));
const client=connect(process.env.BASE!,process.env.TOKEN!,contract);
const id=__WIRE_ID__;
const first=await client.bundle(b=>{b.create("Calibration",{inspector:id,label:"Optical standard",stage:"OPEN"});},{key:"kit-create"});
assert.equal(first.ok,true,JSON.stringify(first));
const receipt=first.created[0].id;
assert.ok(receipt!==null);
const replay=await client.bundle(b=>{b.create("Calibration",{inspector:id,label:"Optical standard",stage:"OPEN"});},{key:"kit-create"});
assert.equal(replay.ok,true);assert.equal(replay.replayed,true);assert.equal(replay.created[0].id,receipt);
const query={read:"Calibration",select:["id","label","stage"]} as const;
const before=await client.read(query);
assert.deepEqual(before.rows,[{id:receipt,label:"Optical standard",stage:"OPEN"}]);
const changed=await client.apply({apply:"Calibration.review",target:{ids:[receipt]}},{key:"kit-review"});
assert.equal(changed.ok,true,JSON.stringify(changed));
const after=await client.read(query);
assert.deepEqual(after.rows,[{id:receipt,label:"Optical standard",stage:"REVIEWED"}]);
const final=await client.apply({apply:"Calibration.review",target:{ids:[receipt]}},{key:"kit-review"});
assert.equal(final.ok,true);assert.equal(final.replayed,true);
console.log(JSON.stringify({wire:process.env.WIRE,id:receipt,stage:"REVIEWED",firstReplay:replay.replayed,reviewReplay:final.replayed,installedSdk:import.meta.resolve("@aip/sdk").includes("/node_modules/")}));
`;
const restarted=`
import assert from "node:assert/strict";
import {connect} from "@aip/sdk";
import {contract} from "./binding.ts";
assert.ok(import.meta.resolve("@aip/sdk").includes("/node_modules/@aip/sdk/"));
const client=connect(process.env.BASE!,process.env.TOKEN!,contract);
const id=__WIRE_ID__;
const before=await client.read({read:"Calibration",select:["id","label","stage"]} as const);
assert.deepEqual(before.rows,[{id,label:"Optical standard",stage:"REVIEWED"}]);
const again=await client.bundle(b=>{b.create("Calibration",{inspector:id,label:"Optical standard",stage:"OPEN"});},{key:"kit-create"});
assert.equal(again.ok,true);assert.equal(again.replayed,true);assert.equal(again.created[0].id,id);
const review=await client.apply({apply:"Calibration.review",target:{ids:[id]}},{key:"kit-review"});
assert.equal(review.ok,true);assert.equal(review.replayed,true);
console.log(JSON.stringify({restart:true,createReplay:again.replayed,reviewReplay:review.replayed}));
`;
function run(cmd,args,{cwd,env={}}={}){
 const result=spawnSync(cmd,args,{cwd,env:{...process.env,...env},encoding:"utf8",timeout:30000});
 assert.equal(result.status,0,`${cmd} ${args[0]??""}: ${result.stderr} ${result.stdout}`);
 return result.stdout.trim();
}
const sql=q=>run("psql",["-X","-At","-v","ON_ERROR_STOP=1","-d",db,"-c",q]);
async function launch(bin,cwd,config){
 const child=spawn(bin,["service","serve","app.aip","--config",config],{cwd,env:{...process.env,AIP_DATABASE_URL:db},stdio:["ignore","pipe","pipe"]});
 let buffer="",errors="";child.stderr.setEncoding("utf8").on("data",s=>errors+=s);
 child.stdout.setEncoding("utf8");
 const stop=async()=>{if(child.exitCode===null&&child.signalCode===null){const end=once(child,"exit");child.kill("SIGTERM");await end;}};
 try{
  const event=await new Promise((res,rej)=>{const timer=setTimeout(()=>rej(Error("listen timeout: "+errors)),20000);child.once("error",rej);child.once("exit",n=>rej(Error("early exit "+n+" "+errors)));child.stdout.on("data",s=>{buffer+=s;const i=buffer.indexOf("\n");if(i>=0){clearTimeout(timer);try{res(JSON.parse(buffer.slice(0,i)));}catch(e){rej(e);}}});});
  assert.equal(event.ok,true);assert.equal(event.event,"listening");
  return {event,base:"http://"+event.address,stop};
 }catch(e){await stop();throw e;}
}
for(const wire of ["decimal","safe"])test("relocated independently installed debug product kit "+wire,{timeout:120000},async()=>{
 const temp=mkdtempSync(join(tmpdir(),"aip-relocated-kit-"));
 const kit=join(temp,"kit"),app=join(temp,"consumer");
 const schema="aip_kit_"+randomUUID().replaceAll("-","").slice(0,20);
 const infra="aip_infra_"+createHash("sha256").update(schema).digest("hex").slice(0,52);
 let owned=false,server;
 try{
  cpSync(artifact,kit,{recursive:true,errorOnExist:true});
  mkdirSync(app);const bin=join(kit,"bin","aip");
  const sums=run("sha256sum",["-c","SHA256SUMS"],{cwd:kit});
  assert.equal(sums.split("\n").length,9);
  const tar=join(kit,"sdk","aip-sdk-1.0.0.tgz");
  writeFileSync(join(app,"package.json"),JSON.stringify({name:"independent-calibration-consumer",private:true,type:"module"}));
  run("npm",["install","--offline","--ignore-scripts","--no-audit","--no-fund",tar],{cwd:app});
  const token=run("node",[join(kit,"tools","dev-jwt.mjs"),"--dir","./dev-idp","--subject","local-inspector"],{cwd:app});
  const config=join(app,"service.json");
  writeFileSync(join(app,"app.aip"),definition);
  writeFileSync(config,JSON.stringify({schema,database_url_env:"AIP_DATABASE_URL",listen:"127.0.0.1:0",wire,auth:{issuer:"https://issuer.example",audience:"aip-api",jwks:{kind:"file",path:join(app,"dev-idp","jwks.json")}}}));
  const aip=(...args)=>JSON.parse(run(bin,["service",...args],{cwd:app,env:{AIP_DATABASE_URL:db}}));
  assert.equal(aip("check","app.aip").ok,true);
  assert.equal(sql("SELECT count(*) FROM pg_namespace WHERE nspname IN ('"+schema+"','"+infra+"')"),"0");
  owned=true;
  assert.equal(aip("init","app.aip","--config",config).ok,true);
  sql("INSERT INTO "+schema+".inspector(id) VALUES(1)");
  assert.equal(aip("principal","--config",config,"bind","--subject","local-inspector","--actor","1").ok,true);
  const generated=run(bin,["service","gen","app.aip","--wire",wire,"--out","binding.ts","--sdk-import","@aip/sdk"],{cwd:app});
  assert.ok(readFileSync(join(app,"binding.ts"),"utf8").includes("@aip/sdk"));
  const literal=wire==="safe"?"1":'"1"';
  writeFileSync(join(app,"consumer.ts"),consumer.replace("__WIRE_ID__",literal));
  writeFileSync(join(app,"restart.ts"),restarted.replace("__WIRE_ID__",literal));
  run(tsc,["--noEmit","--strict","--module","NodeNext","--moduleResolution","NodeNext","--target","ES2022","--allowImportingTsExtensions","--types","node","--typeRoots",types,"consumer.ts","restart.ts"],{cwd:app});
  server=await launch(bin,app,config);
  assert.equal((await fetch(server.base+"/ready")).status,200);
  const result=JSON.parse(run("node",["consumer.ts"],{cwd:app,env:{BASE:server.base,TOKEN:token,WIRE:wire,NODE_PATH:""}}));
  assert.equal(result.installedSdk,true);assert.equal(result.firstReplay,true);assert.equal(result.reviewReplay,true);
  assert.deepEqual(JSON.parse(sql("SELECT json_build_array(count(*),min(label),min(stage)) FROM "+schema+".calibration")),[1,"Optical standard","REVIEWED"]);
  assert.equal(sql("SELECT count(*) FROM "+schema+".aip_idem"),"2");
  await server.stop();
  server=await launch(bin,app,config);
  assert.equal((await fetch(server.base+"/ready")).status,200);
  const restart=JSON.parse(run("node",["restart.ts"],{cwd:app,env:{BASE:server.base,TOKEN:token,WIRE:wire,NODE_PATH:""}}));
  assert.deepEqual(restart,{restart:true,createReplay:true,reviewReplay:true});
  assert.deepEqual(JSON.parse(sql("SELECT json_build_array(count(*),min(label),min(stage)) FROM "+schema+".calibration")),[1,"Optical standard","REVIEWED"]);
  assert.equal(sql("SELECT count(*) FROM "+schema+".aip_idem"),"2");
  console.log(JSON.stringify({wire,result,restart,artifactSums:9,strictTypecheck:true}));
 }finally{
  await server?.stop();
  if(owned)sql("DROP SCHEMA IF EXISTS "+schema+" CASCADE; DROP SCHEMA IF EXISTS "+infra+" CASCADE");
  rmSync(temp,{recursive:true,force:true});
 }
});
