// Actual local-only native test. Explicit PG executable directory is required;
// no AIP_TEST_DATABASE, inherited DSN or external database is used.
import assert from "node:assert/strict";
import {spawnSync} from "node:child_process";
import {mkdtempSync,readFileSync,writeFileSync,rmSync,readdirSync} from "node:fs";
import {tmpdir} from "node:os";
import {join,resolve} from "node:path";
import {test} from "node:test";
const root=resolve(import.meta.dirname,"../.."),tool=join(root,"product/tools/dev-fixture.mjs");
const example=join(root,"product/examples/dev-fixture");
const binary=resolve(process.env.AIP_BIN||join(root,"target/debug/aip"));
const pgBin=process.env.AIP_PG_BIN;
assert.ok(pgBin,"AIP_PG_BIN must explicitly name the installed PostgreSQL binary directory");
const env=Object.fromEntries(["PATH","HOME","LANG","LD_LIBRARY_PATH"].filter(k=>process.env[k]!==undefined).map(k=>[k,process.env[k]]));
function run(dir,wire,file){
 const result=spawnSync(process.execPath,[tool,"--aip",binary,"--pg-bin",resolve(pgBin),"--definition",join(example,"app.aip"),"--fixture",file,"--wire",wire],{cwd:dir,env:{...env,TMPDIR:dir,AIP_DATABASE_URL:"postgres://never-used.invalid/production",PGHOST:"never-used.invalid"},encoding:"utf8",timeout:180000,maxBuffer:1024*1024});
 assert.ifError(result.error);assert.equal(result.signal,null);assert.equal(result.stderr,"");
 assert.doesNotMatch(result.stdout,/postgresql:\/\/|Bearer |Private sample|never-used\.invalid/u);
 return {exit:result.status,report:JSON.parse(result.stdout)};
}
for(const wire of ["decimal","safe"])test("owned native fixture policy/read/write/replay and cleanup "+wire,{timeout:200000},()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-native-dev-fixture-"));
 try{
  const file=join(example,wire+".json");
  for(let i=0;i<2;i++){
   const r=run(dir,wire,file);
   assert.equal(r.exit,0,JSON.stringify(r.report));assert.equal(r.report.ok,true);assert.equal(r.report.cleanupConfirmed,true);
   assert.equal(r.report.scope,"owned-local-disposable-postgres");assert.equal(r.report.wire,wire);
   assert.deepEqual(r.report.cases.map(c=>[c.name,c.passed,c.status]),["before","row-policy","mark","after","replay"].map(name=>[name,true,200]));
   assert.deepEqual(readdirSync(dir),[],"the owned cluster, service and credentials must be torn down after each run");
  }
  const input=JSON.parse(readFileSync(file,"utf8"));
  input.cases[0].expect.body.rows=[];
  const failing=join(dir,"negative.json");writeFileSync(failing,JSON.stringify(input));
  const r=run(dir,wire,failing);assert.equal(r.exit,1);assert.deepEqual(r.report.failure,{stage:"case",code:"EXPECTATION_FAILED"});assert.equal(r.report.cleanupConfirmed,true);
  assert.deepEqual(r.report.cases,[{name:"before",passed:false,status:200}]);assert.deepEqual(readdirSync(dir),["negative.json"]);
 }finally{rmSync(dir,{recursive:true,force:true});}
});
