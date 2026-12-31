// Explicit manual proof of two independently installed debug SDK builds
// against one current local service. This is not prior published-version
// compatibility: both artifacts may have the same declared package version.
import assert from "node:assert/strict";
import {test} from "node:test";
import {createHash,randomUUID} from "node:crypto";
import {mkdirSync,mkdtempSync,readFileSync,rmSync,writeFileSync} from "node:fs";
import {tmpdir} from "node:os";
import {join,resolve} from "node:path";
import {spawn,spawnSync} from "node:child_process";
import {once} from "node:events";
import {requireTestDatabase} from "../../test-support/postgres-guard.mjs";
const oldKit=process.env.AIP_PRIOR_PRODUCT_KIT_DIR;
const newKit=process.env.AIP_PRODUCT_KIT_DIR;
const tsc=process.env.AIP_TSC,types=process.env.AIP_TS_TYPE_ROOTS;
assert.ok(oldKit&&newKit&&tsc&&types,"explicit prior/current kits and pinned TS toolchain required");
assert.notEqual(resolve(oldKit),resolve(newKit));
const db=requireTestDatabase().raw;
const digest=path=>createHash("sha256").update(readFileSync(path)).digest("hex");
const run=(command,args,cwd,env={})=>{
 const r=spawnSync(command,args,{cwd,env:{...process.env,...env},encoding:"utf8",timeout:30000});
 assert.equal(r.status,0,`${command} ${args[0]??""}: ${r.stderr} ${r.stdout}`);
 return r.stdout.trim();
};
const sql=q=>run("psql",["-X","-At","-v","ON_ERROR_STOP=1","-d",db,"-c",q],process.cwd());
const definition=`
actor Technician
resource Technician { fields { id: Id } }
enum Review { PENDING, REVIEWED }
resource Trial {
 fields { id: Id; technician: Technician; label: Text(1..40); score: Int(0..20); review: Review }
 rows read when technician = actor
 expose read {
  select id,label,score,review,technician
  refIds technician
  sort id
  window standing = rank partition technician order score desc
  budget { rows 20; depth 1; deadline 2s; cost 1000; windowRows 50 }
 }
 expose create { allow technician = actor; fields technician,label,score,review }
 transition finish { from review = PENDING; allow technician = actor; to review = REVIEWED }
 expose apply finish { target id; bulk maxRows 1 }
}
`;
const source=`
import assert from "node:assert/strict";
import {connect} from "@aip/sdk";
import {contract} from "./binding.ts";
assert.ok(import.meta.resolve("@aip/sdk").includes("/node_modules/@aip/sdk/"));
const client=connect(process.env.BASE!,process.env.TOKEN!,contract);
const id=__ONE__,ten=__TEN__,twenty=__TWENTY__;
const mode=process.env.MODE;
if(mode==="create"){
 const result=await client.bundle(b=>{b.create("Trial",{technician:id,label:"Balance trial",score:5,review:"PENDING"});},{key:"coexist-create"});
 assert.equal(result.ok,true,JSON.stringify(result));assert.equal(result.created[0].id,id);
 console.log(JSON.stringify({mode,id,replayed:result.replayed===true}));
}else if(mode==="finish"){
 const result=await client.apply({apply:"Trial.finish",target:{ids:[id]}},{key:"coexist-finish"});
 assert.equal(result.ok,true,JSON.stringify(result));
 console.log(JSON.stringify({mode,id,replayed:result.replayed===true}));
}else if(mode==="read"){
 const rows=(await client.read({read:"Trial",select:["id","label","score","review"]} as const)).rows;
 assert.deepEqual(rows,[{id,label:"Balance trial",score:5,review:"REVIEWED"},{id:ten,label:"Lens A",score:9,review:"REVIEWED"},{id:twenty,label:"Lens B",score:9,review:"REVIEWED"}]);
 const ranks=(await client.window("Trial",{window:["standing"],select:["id","score"],rankAtMost:{standing:2}})).rows;
 const normalized=ranks.map(r=>({id:r.id,score:r.score,standing:r.standing})).sort((a,b)=>Number(a.id)-Number(b.id));
 assert.deepEqual(normalized,[{id:ten,score:9,standing:1},{id:twenty,score:9,standing:1}]);
 console.log(JSON.stringify({mode,rows,ranks:normalized}));
}else throw Error("unknown local fixture stage");
`;
async function launch(bin,cwd,config){
 const child=spawn(bin,["service","serve","app.aip","--config",config],{cwd,env:{...process.env,AIP_DATABASE_URL:db},stdio:["ignore","pipe","pipe"]});
 let buf="",err="";child.stderr.setEncoding("utf8").on("data",v=>err+=v);child.stdout.setEncoding("utf8");
 const stop=async()=>{if(child.exitCode===null&&child.signalCode===null){const done=once(child,"exit");child.kill("SIGTERM");await done;}};
 try{
  const event=await new Promise((ok,bad)=>{const timer=setTimeout(()=>bad(Error("listen timeout "+err)),20000);child.once("error",bad);child.once("exit",c=>bad(Error("early exit "+c+" "+err)));child.stdout.on("data",v=>{buf+=v;const i=buf.indexOf("\n");if(i>=0){clearTimeout(timer);try{ok(JSON.parse(buf.slice(0,i)));}catch(e){bad(e);}}});});
  assert.equal(event.ok,true);assert.equal(event.event,"listening");return {base:"http://"+event.address,event,stop};
 }catch(e){await stop();throw e;}
}
async function invoke(cwd,env,mode){
 const child=spawn("node",["consumer.ts"],{cwd,env:{...process.env,...env,MODE:mode,NODE_PATH:""},stdio:["ignore","pipe","pipe"]});
 let out="",err="";child.stdout.setEncoding("utf8").on("data",v=>out+=v);child.stderr.setEncoding("utf8").on("data",v=>err+=v);
 const [code]=await once(child,"close");assert.equal(code,0,err+" "+out);return JSON.parse(out);
}
for(const wire of ["decimal","safe"])test("two distinct installed npm builds coexist "+wire,{timeout:120000},async()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-sdk-coexistence-"));
 const prior=join(dir,"prior"),current=join(dir,"current");
 const oldBin=join(resolve(oldKit),"bin","aip"),newBin=join(resolve(newKit),"bin","aip");
 const schema="aip_coexist_"+randomUUID().replaceAll("-","").slice(0,20);
 const infra="aip_infra_"+createHash("sha256").update(schema).digest("hex").slice(0,52);
 let owned=false,server;
 try{
  const tars=[];
  for(const [kit,consumer,bin] of [[resolve(oldKit),prior,oldBin],[resolve(newKit),current,newBin]]){
   assert.equal(run("sha256sum",["-c","SHA256SUMS"],kit).split("\n").length,9);
   const tar=join(kit,"sdk","aip-sdk-1.0.0.tgz");tars.push(digest(tar));
   mkdirSync(consumer);writeFileSync(join(consumer,"package.json"),JSON.stringify({name:"coexistence-consumer",private:true,type:"module"}));
   run("npm",["install","--offline","--ignore-scripts","--no-audit","--no-fund",tar],consumer);
   writeFileSync(join(consumer,"app.aip"),definition);
   run(bin,["service","gen","app.aip","--wire",wire,"--out","binding.ts","--sdk-import","@aip/sdk"],consumer);
   const literal=n=>wire==="safe"?String(n):JSON.stringify(String(n));
   writeFileSync(join(consumer,"consumer.ts"),source.replace("__ONE__",literal(1)).replace("__TEN__",literal(10)).replace("__TWENTY__",literal(20)));
   run(tsc,["--noEmit","--strict","--module","NodeNext","--moduleResolution","NodeNext","--target","ES2022","--allowImportingTsExtensions","--types","node","--typeRoots",types,"consumer.ts"],consumer);
  }
  assert.notEqual(tars[0],tars[1]);assert.notEqual(digest(oldBin),digest(newBin));
  const installed=consumer=>join(consumer,"node_modules","@aip","sdk");
  const versions=[prior,current].map(consumer=>JSON.parse(readFileSync(join(installed(consumer),"package.json"),"utf8")).version);
  assert.equal(versions[0],versions[1]);
  const implementations=[prior,current].map(consumer=>digest(join(installed(consumer),"product","sdk","transport","typed.js")));
  assert.notEqual(implementations[0],implementations[1],"actual installed implementation builds must be distinct");
  assert.equal(digest(join(prior,"binding.ts")),digest(join(current,"binding.ts")),"actual old and new generators must agree on this independent app");
  const token=run("node",[join(resolve(newKit),"tools","dev-jwt.mjs"),"--dir","./dev-idp","--subject","local-technician"],current);
  const config=join(current,"service.json");
  writeFileSync(config,JSON.stringify({schema,database_url_env:"AIP_DATABASE_URL",listen:"127.0.0.1:0",wire,auth:{issuer:"https://issuer.example",audience:"aip-api",jwks:{kind:"file",path:join(current,"dev-idp","jwks.json")}}}));
  const aip=(...args)=>JSON.parse(run(newBin,["service",...args],current,{AIP_DATABASE_URL:db}));
  assert.equal(aip("check","app.aip").ok,true);
  assert.equal(sql("SELECT count(*) FROM pg_namespace WHERE nspname IN ('"+schema+"','"+infra+"')"),"0");owned=true;
  assert.equal(aip("init","app.aip","--config",config).ok,true);
  sql("INSERT INTO "+schema+".technician(id) VALUES(1); INSERT INTO "+schema+".trial(id,technician_id,label,score,review) VALUES(10,1,'Lens A',9,'REVIEWED'),(20,1,'Lens B',9,'REVIEWED')");
  assert.equal(aip("principal","--config",config,"bind","--subject","local-technician","--actor","1").ok,true);
  server=await launch(newBin,current,config);
  const env=()=>({BASE:server.base,TOKEN:token,WIRE:wire});
  assert.equal((await fetch(server.base+"/ready")).status,200);
  assert.equal((await invoke(prior,env(),"create")).replayed,false);
  assert.equal((await invoke(current,env(),"create")).replayed,true);
  assert.equal((await invoke(current,env(),"finish")).replayed,false);
  assert.equal((await invoke(prior,env(),"finish")).replayed,true);
  const before=await Promise.all([invoke(prior,env(),"read"),invoke(current,env(),"read")]);assert.deepEqual(before[0],before[1]);
  const oracle=[[1,"Balance trial",5,"REVIEWED"],[10,"Lens A",9,"REVIEWED"],[20,"Lens B",9,"REVIEWED"]];
  const assertStorage=()=>{assert.deepEqual(JSON.parse(sql("SELECT json_agg(json_build_array(id,label,score,review) ORDER BY id) FROM "+schema+".trial")),oracle);assert.equal(sql("SELECT count(*) FROM "+schema+".aip_idem"),"2");};
  assertStorage();await server.stop();server=await launch(newBin,current,config);
  assert.equal((await fetch(server.base+"/ready")).status,200);
  for(const consumer of [current,prior]){
   assert.equal((await invoke(consumer,env(),"create")).replayed,true);
   assert.equal((await invoke(consumer,env(),"finish")).replayed,true);
  }
  const after=await Promise.all([invoke(prior,env(),"read"),invoke(current,env(),"read")]);assert.deepEqual(after,before);
  assertStorage();
  console.log(JSON.stringify({wire,versions,tars,implementations,binding:digest(join(current,"binding.ts")),concurrentReadParity:true,restartReplay:true,strictTypecheck:true}));
 }finally{
  await server?.stop();
  if(owned)sql("DROP SCHEMA IF EXISTS "+schema+" CASCADE; DROP SCHEMA IF EXISTS "+infra+" CASCADE");
  rmSync(dir,{recursive:true,force:true});
 }
});
