import assert from "node:assert/strict";
import {spawnSync} from "node:child_process";
import {mkdtempSync,readFileSync,writeFileSync,rmSync,readdirSync} from "node:fs";
import {tmpdir} from "node:os";
import {join,resolve} from "node:path";
import {test} from "node:test";
const root=resolve(import.meta.dirname,"../.."),tool=join(root,"product/tools/dev-fixture.mjs");
const example=join(root,"product/examples/dev-fixture"),definition=join(example,"app.aip");
const valid=JSON.parse(readFileSync(join(example,"decimal.json"),"utf8"));
const baseEnv=Object.fromEntries(["PATH","HOME","LANG","LD_LIBRARY_PATH"].filter(k=>process.env[k]!==undefined).map(k=>[k,process.env[k]]));
function invoke(dir,args){
  const r=spawnSync(process.execPath,[tool,...args],{env:{...baseEnv,TMPDIR:dir},cwd:dir,encoding:"utf8",timeout:120000,maxBuffer:1024*1024});
  assert.ifError(r.error);assert.equal(r.signal,null);assert.equal(r.stderr,"");
  return {exit:r.status,report:JSON.parse(r.stdout)};
}
function args(dir,file){
  return ["--aip",join(dir,"not-a-compiler"),"--pg-bin",join(dir,"not-postgres"),"--definition",definition,"--fixture",file,"--wire","decimal"];
}
test("fixture rejects malformed data and authority/SQL options before any child work",()=>{
  const dir=mkdtempSync(join(tmpdir(),"aip-dev-fixture-admission-"));
  try{
    const file=join(dir,"manifest.json");
    const cases=[
      ["BAD_FIXTURE",x=>x.databaseUrl="postgres://not-used.invalid/db"],
      ["BAD_SEED",x=>x.seed[0].table="member; drop table event"],
      ["BAD_SEED",x=>x.seed[0].table="aip_private"],
      ["BAD_SEED",x=>x.seed[0].row["id;select"]=1],
      ["BAD_SEED",x=>x.seed[0].row.id={raw:"sql"}],
      ["BAD_PRINCIPAL",x=>x.principals.push({...x.principals[0]})],
      ["BAD_CASE",x=>x.cases[0].route="https://not-used.invalid/read"],
      ["BAD_CASE",x=>x.cases[0].subject="other"],
      ["BAD_CASE",x=>x.cases[0].expect.body={}],
      ["BAD_CASE",x=>x.cases.push({...x.cases[0]})],
    ];
    for(const [code,edit] of cases){
      const input=structuredClone(valid);edit(input);writeFileSync(file,JSON.stringify(input));
      const r=invoke(dir,args(dir,file));assert.equal(r.exit,1);assert.deepEqual(r.report.failure,{stage:"fixture",code});
      assert.equal(r.report.cleanupConfirmed,true);assert.deepEqual(readdirSync(dir),["manifest.json"]);
    }
    for(const raw of [
      JSON.stringify(valid).replace('"version":','"version":"aip-dev-fixture/1","version":'),
      JSON.stringify(valid).replace('"id":"42"','"id":9007199254740991.1'),
      JSON.stringify(valid).replace('"id":"42"','"id":1e2')
    ]){
      writeFileSync(file,raw);const r=invoke(dir,args(dir,file));assert.equal(r.exit,1);assert.equal(r.report.failure.stage,"fixture");assert.ok(["BAD_JSON","BAD_NUMBER"].includes(r.report.failure.code));assert.deepEqual(readdirSync(dir),["manifest.json"]);
    }
    writeFileSync(file,JSON.stringify(valid));const r=invoke(dir,[...args(dir,file),"--server","http://not-used.invalid"]);
    assert.equal(r.exit,1);assert.deepEqual(r.report.failure,{stage:"arguments",code:"BAD_ARGS"});
    assert.deepEqual(readdirSync(dir),["manifest.json"]);
  }finally{rmSync(dir,{recursive:true,force:true});}
});
test("unavailable local compiler does not start PostgreSQL, leaves no fixture temp directory",()=>{
  const dir=mkdtempSync(join(tmpdir(),"aip-dev-fixture-missing-"));
  try{
    const path=join(dir,"manifest.json");writeFileSync(path,JSON.stringify(valid));
    const r=invoke(dir,args(dir,path));assert.equal(r.exit,1);assert.deepEqual(r.report.failure,{stage:"check",code:"COMMAND_FAILED"});
    assert.equal(r.report.cleanupConfirmed,true);assert.deepEqual(readdirSync(dir),["manifest.json"]);
  }finally{rmSync(dir,{recursive:true,force:true});}
});
