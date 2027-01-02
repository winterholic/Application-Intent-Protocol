// Actual CLI comparisons against the existing redacted typed preflight projection.
import assert from "node:assert/strict";
import {spawnSync} from "node:child_process";
import {mkdtempSync,rmSync,writeFileSync} from "node:fs";
import {tmpdir} from "node:os";
import {join,resolve} from "node:path";
import {test} from "node:test";
const root=resolve(import.meta.dirname,"../..");
const binary=process.env.AIP_BIN??join(root,"target/debug/aip");
const base={schema:"aip_config_diff",auth:{issuer:"https://before-private.example",audience:"before-private-audience",jwks:{kind:"file",path:"BEFORE_PRIVATE_KEY"}},database_url_env:"BEFORE_PRIVATE_DB"};
const afterPrivate={...base,auth:{issuer:"https://after-private.example",audience:"after-private-audience",jwks:{kind:"file",path:"AFTER_PRIVATE_KEY"}},database_url_env:"AFTER_PRIVATE_DB"};
const sentinels=["before-private","after-private","BEFORE_PRIVATE","AFTER_PRIVATE","FORBIDDEN_INPUT_SENTINEL"];
const entry=(value,source)=>({present:true,entry:{value,source}});
const absent={present:false};
function fixture(fn){
 const dir=mkdtempSync(join(tmpdir(),"aip-config-diff-"));
 try{
  const write=(name,value)=>{const path=join(dir,name);writeFileSync(path,typeof value==="string"?value:JSON.stringify(value));return path;};
  const app=write("app.aip","actor principal\nresource Reading { fields { id: Id; label: Text } rows read when true }\n");
  const env={PATH:process.env.PATH??"",HOME:dir};
  const run=(args)=>spawnSync(binary,args,{cwd:dir,env,encoding:"utf8",timeout:30000,maxBuffer:4*1024*1024});
  const compare=(before,after)=>{
   const result=run(["service","config-diff","--before",before,"--after",after]);
   assert.equal(result.status,0,result.stdout+result.stderr);assert.equal(result.stderr,"");
   for(const sentinel of sentinels)assert.ok(!result.stdout.includes(sentinel));
   const report=JSON.parse(result.stdout);
   assert.equal(report.schema,"aip-effective-config-diff/1");
   assert.equal(report.scope,"static-redacted-projection-only");assert.equal(report.arrayIdentity,"ordinal-only");
   assert.equal(report.unprojectedSettingsCompared,false);assert.equal(report.readinessChecked,false);assert.equal(report.deploymentAuthorized,false);
   assert.deepEqual(report.changes.map(c=>c.path),report.changes.map(c=>c.path).sort());
   return report;
  };
  const effective=(file)=>{
   const r=run(["service","preflight",app,"--config",file]);
   assert.equal(r.status,0,r.stderr+r.stdout);
   return JSON.parse(r.stdout).effectiveConfig;
  };
  fn({write,run,compare,effective});
 }finally{rmSync(dir,{recursive:true,force:true});}
}
test("partial overrides, source-only pin, explicit null, derived budgets, exact preflight projection",()=>fixture(({write,compare,effective})=>{
 const old=write("old.json",base);
 const next=write("next.json",{...afterPrivate,db_pool:{max_size:16},limits:{jobs:4},rate_limit:null,retention:{events_days:7},wire:"safe"});
 const report=compare(old,next);
 assert.equal(report.projectionEqual,false);
 const byPath=Object.fromEntries(report.changes.map(c=>[c.path,c]));
 const check=(path,before,after,kind)=>assert.deepEqual(byPath[path],{path,before,after,kind});
 check("/fields/db_pool.max_size",entry(16,"default"),entry(16,"explicit"),"source-changed");
 check("/fields/limits.jobs",entry(2,"default"),entry(4,"explicit"),"value-and-source-changed");
 check("/derived/job_slots",entry(2,"derived"),entry(4,"derived"),"value-changed");
 check("/fields/rate_limit.enabled",entry(true,"default"),entry(false,"explicit-null"),"value-and-source-changed");
 check("/fields/rate_limit.limit",entry(600,"default"),absent,"removed");
 check("/fields/retention.events_days",entry(null,"default"),entry(7,"explicit"),"value-and-source-changed");
 check("/fields/wire",entry("decimal","default"),entry("safe","explicit"),"value-and-source-changed");
 const a=effective(old),b=effective(next);
 for(const change of report.changes){
   const get=(r)=>change.path.slice(1).split("/").reduce((v,key)=>v?.[key.replace(/~1/g,"/").replace(/~0/g,"~")],r);
   for(const [side,value] of [[change.before,get(a)],[change.after,get(b)]]){
     assert.equal(side.present,value!==undefined);
     if(side.present)assert.deepEqual(side.entry,value);
   }
 }
 assert.deepEqual(compare(old,next),report);
 assert.deepEqual(compare(next,old).changes.map(c=>c.path),report.changes.map(c=>c.path));
}));
test("redacted names and hidden changes never compared, optional provider removal and positional workload report",()=>fixture(({write,compare})=>{
 const old=write("old.json",base), hidden=write("hidden.json",afterPrivate);
 assert.deepEqual(compare(old,hidden).changes,[]);
 assert.equal(compare(old,hidden).projectionEqual,true);
 const disabled=write("disabled.json",{...base,otlp:null});
 let r=compare(old,disabled);
 assert.deepEqual(r.changes,[{path:"/workloadBudgets/otlp/configured",kind:"added",before:absent,after:entry(false,"explicit-null")}]);
 const enabled=write("enabled.json",{...base,otlp:{endpoint:"https://before-private.example",timeout_ms:2500}});
 const changed=write("changed.json",{...afterPrivate,otlp:{endpoint:"https://after-private.example",timeout_ms:3000}});
 r=compare(enabled,changed);
 assert.deepEqual(r.changes,[{path:"/workloadBudgets/otlp/fields/timeout_ms",kind:"value-changed",before:entry(2500,"explicit"),after:entry(3000,"explicit")}]);
 const removed=compare(changed,old);
 assert.ok(removed.changes.every(c=>c.kind==="removed"&&c.after.present===false));
 const policiesA=write("policies-a.json",{...base,job_policies:[
  {operation:"BEFORE_PRIVATE_JOB_A"},
  {operations:["BEFORE_PRIVATE_JOB_B","BEFORE_PRIVATE_JOB_C"],max_attempts:2}
 ]});
 const policiesB=write("policies-b.json",{...afterPrivate,job_policies:[
  {operation:"AFTER_PRIVATE_JOB_A",max_attempts:2},
  {operations:["AFTER_PRIVATE_JOB_B"],max_attempts:2}
 ]});
 r=compare(policiesA,policiesB);
 const paths=r.changes.map(c=>c.path);
 assert.ok(paths.includes("/jobPolicy/overrides/0/max_attempts"));
 assert.deepEqual(r.changes.find(c=>c.path==="/jobPolicy/overrides/1/targetCount"),{
  path:"/jobPolicy/overrides/1/targetCount",kind:"value-changed",before:entry(2,"derived"),after:entry(1,"derived")
 });
 assert.ok(r.changes.every(c=>c.path.startsWith("/jobPolicy/overrides/")));

}));
test("each full config independently rejects invalid fields, duplicate keys and oversize without leaking",()=>fixture(({write,run})=>{
 const valid=write("valid.json",base);
 const invalid=[
  write("unknown.json",{...base,FORBIDDEN_INPUT_SENTINEL:true}),
  write("duplicate.json",JSON.stringify(base).replace(/}$/,',"wire":"decimal","wire":"safe"}')),
  write("invalid-wire.json",{...base,wire:"FORBIDDEN_INPUT_SENTINEL"}),
  write("oversized.json"," ".repeat(65537)),
 ];
 for(const bad of invalid)for(const side of ["before","after"]){
  const result=run(["service","config-diff","--before",side==="before"?bad:valid,"--after",side==="after"?bad:valid]);
  assert.equal(result.status,1,result.stdout+result.stderr);assert.equal(result.stdout,"");
  const failure=JSON.parse(result.stderr);assert.equal(failure.code,"CONFIG_DIFF_"+side.toUpperCase());
  for(const sentinel of sentinels)assert.ok(!result.stderr.includes(sentinel));
 }
}));
