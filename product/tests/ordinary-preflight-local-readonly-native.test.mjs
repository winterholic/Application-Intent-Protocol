// Offline and live preflight must only observe existing local provider paths;
// actual serve, not preflight, retains operational root/lock initialization.
import assert from "node:assert/strict";
import {chmodSync,existsSync,lstatSync,mkdirSync,mkdtempSync,readFileSync,readdirSync,rmSync,symlinkSync,writeFileSync} from "node:fs";
import {tmpdir} from "node:os";
import {join} from "node:path";
import {after,test} from "node:test";
import {binary,cleanupTemp,root,run,startFixture} from "../test-support/service-fixture.mjs";
import {sdkEntry} from "./final-support.mjs";
const app=join(root,"product/tests/fixtures/ordinary-gallery-pdf/app.aip");
const definition=readFileSync(app,"utf8");
const seed="INSERT INTO ${S}.curator(id) VALUES(1);";
const base={schema:"aip_test_preflight_readonly",auth:{issuer:"https://issuer.example",audience:"aip-api",jwks:{kind:"file",path:"unused.json"}}};
const mode=p=>lstatSync(p).mode&0o777;
const warning=report=>report.warnings.some(w=>w.code==="LOCAL_OBJECT_READINESS_NOT_CHECKED");
after(cleanupTemp);

test("offline local preflight does not initialize, chmod or create quota lock",{skip:process.platform==="win32",timeout:30000},()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-preflight-local-readonly-"));
 try{
  const existing=join(dir,"existing"),withLock=join(dir,"with-lock"),readonly=join(dir,"readonly"),missing=join(dir,"missing","nested"),alias=join(dir,"alias");
  for(const p of [existing,withLock]){mkdirSync(p,{mode:0o750});chmodSync(p,0o750);}
  mkdirSync(readonly,{mode:0o555});chmodSync(readonly,0o555);symlinkSync(existing,alias);
  const lock=join(withLock,".quota-lock");writeFileSync(lock,"fixture lock");
  chmodSync(lock,0o640);
  const config=path=>({...base,objects:{kind:"local",directory:path}});
  const reports=[];
  for(const [i,path] of [existing,withLock,readonly,missing,alias].entries()){
    const cfg=join(dir,"valid-"+i+".json");writeFileSync(cfg,JSON.stringify(config(path)));
    const result=run(binary,["service","preflight",app,"--config",cfg],{allowFail:true});
    const report=JSON.parse(result.stdout);assert.equal(result.status,0,JSON.stringify(report.blocking));assert.equal(report.ok,true);
    reports.push(report);
  }
  assert.equal(mode(existing),0o750);assert.equal(existsSync(join(existing,".quota-lock")),false);assert.ok(lstatSync(alias).isSymbolicLink());
  assert.equal(mode(withLock),0o750);assert.equal(mode(lock),0o640);assert.equal(readFileSync(lock,"utf8"),"fixture lock");
  assert.equal(mode(readonly),0o555);assert.equal(existsSync(join(readonly,".quota-lock")),false);
  assert.equal(existsSync(join(dir,"missing")),false);
  assert.ok(reports.every(warning),"static configuration success does not establish writable provider readiness");
  assert.ok(reports.every(r=>!JSON.stringify(r.warnings).includes(dir)),"fixed warning must not contain the configured root");
  assert.ok(reports.every(r=>r.effectiveConfig.fields["objects.kind"].value==="local"));
 }finally{rmSync(dir,{recursive:true,force:true});}
});
test("offline local preflight preserves invalid quota, impossible path and unsafe lock refusals",{skip:process.platform==="win32",timeout:30000},()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-preflight-local-invalid-"));
 try{
   const regular=join(dir,"regular");writeFileSync(regular,"fixture");
   const lockDirectory=join(dir,"lock-directory");mkdirSync(lockDirectory,{mode:0o750});chmodSync(lockDirectory,0o750);mkdirSync(join(lockDirectory,".quota-lock"));
   const lockLink=join(dir,"lock-link");mkdirSync(lockLink,{mode:0o750});chmodSync(lockLink,0o750);symlinkSync(regular,join(lockLink,".quota-lock"));
   const broken=join(dir,"broken");symlinkSync(join(dir,"does-not-exist"),broken);
   const cases=[
     {kind:"local",directory:join(dir,"invalid-quota"),max_objects:0},
     {kind:"local",directory:regular},
     {kind:"local",directory:join(regular,"child")},
     {kind:"local",directory:lockDirectory},
     {kind:"local",directory:lockLink},
     {kind:"local",directory:broken},
   ];
   for(const [i,objects] of cases.entries()){
     const cfg=join(dir,"invalid-"+i+".json");writeFileSync(cfg,JSON.stringify({...base,objects}));
     const result=run(binary,["service","preflight",app,"--config",cfg],{allowFail:true});
     const report=JSON.parse(result.stdout);assert.equal(result.status,1);assert.equal(report.ok,false);
     assert.ok(report.blocking.some(x=>x.code==="INFRASTRUCTURE_CONFIG"),JSON.stringify(report.blocking));
   }
   assert.equal(existsSync(join(dir,"invalid-quota")),false);
   assert.equal(readFileSync(regular,"utf8"),"fixture");
   assert.equal(mode(lockDirectory),0o750);assert.ok(lstatSync(join(lockDirectory,".quota-lock")).isDirectory());
   assert.equal(mode(lockLink),0o750);assert.ok(lstatSync(join(lockLink,".quota-lock")).isSymbolicLink());
   assert.ok(lstatSync(broken).isSymbolicLink());assert.equal(existsSync(join(dir,"does-not-exist")),false);
 }finally{rmSync(dir,{recursive:true,force:true});}
});
test("actual serve initializes its own local root; live preflight does not initialize an alternative root",{skip:process.platform==="win32",timeout:120000},async()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-preflight-local-serve-"));
 let f;
 try{
   const operational=join(dir,"operational"),alternative=join(dir,"alternative");
   mkdirSync(operational,{mode:0o750});chmodSync(operational,0o750);
   f=await startFixture({definition,seed,actors:{user:1},sdkImport:sdkEntry,config:{objects:{kind:"local",directory:operational,max_objects:2}}});
   assert.equal(mode(operational),0o700);assert.ok(lstatSync(join(operational,".quota-lock")).isFile());
   const received=await fetch(f.base+"/objects/put",{method:"POST",headers:{authorization:"Bearer "+f.tokens.user,"x-aip-contract":f.fingerprint,"content-type":"application/octet-stream"},body:Buffer.from("ordinary local fixture")});
   assert.equal(received.status,201);
   const cfg=join(dir,"live.json");const original=JSON.parse(readFileSync(f.configPath,"utf8"));
   writeFileSync(cfg,JSON.stringify({...original,objects:{kind:"local",directory:alternative,max_objects:2}}));
   const result=run(binary,["service","preflight",f.appPath,"--config",cfg,"--live"],{allowFail:true});
   const report=JSON.parse(result.stdout);assert.equal(result.status,0,JSON.stringify(report.blocking));assert.equal(report.ok,true);
   assert.equal(existsSync(alternative),false);assert.equal(mode(operational),0o700);
   assert.ok(report.live&&warning(report));
   assert.ok(readdirSync(operational).length>=2,"operational object provider remains initialized");
 }finally{try{if(f)await f.stop();}finally{rmSync(dir,{recursive:true,force:true});}}
});
