// Independent ordinary material register authoring evidence. No database or provider.
import assert from "node:assert/strict";
import {spawnSync} from "node:child_process";
import {mkdtempSync,readFileSync,rmSync,writeFileSync} from "node:fs";
import {tmpdir} from "node:os";
import {join,resolve} from "node:path";
import {test} from "node:test";
const root=resolve(import.meta.dirname,"../..");
const binary=process.env.AIP_BIN??join(root,"target/debug/aip");
const app=join(root,"product/tests/fixtures/ordinary-material-reconciliation/app.aip");
const source=readFileSync(app,"utf8");
function cli(args){
 const r=spawnSync(binary,["service",...args],{cwd:root,encoding:"utf8",timeout:20000,maxBuffer:4*1024*1024});
 assert.equal(r.error,undefined,r.error?.message);
 return r;
}
function ok(args){const r=cli(args);assert.equal(r.status,0,r.stderr);assert.equal(r.stderr,"");return r.stdout;}
const decimal=(precision,scale,nullable)=>({encoding:"decimal-string",json:"string",kind:"Decimal",nullable,precision,scale});

test("ordinary material register admits precise decimal, revision, deterministic keyset and window contracts in both wires",()=>{
 const checked=JSON.parse(ok(["check",app,"--for-postgres-init"]));
 assert.equal(checked.ok,true);assert.deepEqual(checked.workers,{extensions:[],required:false});
 for(const wire of ["decimal","safe"]){
  const c=JSON.parse(ok(["catalog",app,"--canonical","--wire",wire]));
  assert.equal(c.executionDigest,checked.executionDigest);
  const {MaterialBatch:batch,Weighing:w}=c.model.resources;
  assert.deepEqual(batch.read.fields.netMass,decimal(28,2,true));
  assert.deepEqual(w.read.fields.delta,decimal(22,2,false));
  assert.equal(w.read.fields.id.json,wire==="safe"?"integer":"string");
  assert.deepEqual(w.read.filter,["batch.eq"]);
  assert.deepEqual(w.read.sort,["id","observed"]);
  assert.equal(w.read.maxRows,20);assert.equal(w.read.cursor,true);
  assert.deepEqual(w.read.window.definition.runningMass,{field:"delta",fn:"sum",frame:{kind:"rows",preceding:null},order:[{desc:false,field:"observed"}],partition:["batch"]});
  assert.deepEqual(w.read.window.windows.runningMass.type,decimal(38,2,false));
  assert.deepEqual(w.apply.correct.expect.revision,{json:"integer",kind:"Int",nullable:false,range:[0,1000000]});
  assert.deepEqual(Object.keys(w.apply.correct.patch).sort(),["delta","note"]);
  assert.deepEqual(w.apply.correct.patch.delta,decimal(22,2,false));
  assert.deepEqual(w.apply.correct.targets,["id"]);
  assert.equal(w.apply.correct.maxRows,1);
  assert.equal(w.create.fields.delta.optional,false);assert.equal(w.create.fields.delta.acceptsValue,true);
  assert.equal(w.create.fields.observed.acceptsValue,false,"historical normal binding is not widened");
 }
});

test("actual normal and explicit ordinary material bindings keep decimal strings, version expect and typed Time create",()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-material-authoring-"));
 try{
  for(const wire of ["decimal","safe"]){
   const ts=join(dir,"binding-"+wire+".ts"),py=join(dir,"binding_"+wire+".py"),tw=join(dir,"write-"+wire+".ts"),pw=join(dir,"write_"+wire+".py"),win=join(dir,"window_"+wire+".py");
   ok(["gen",app,"--wire",wire,"--out",ts]);
   ok(["gen",app,"--wire",wire,"--lang","python","--out",py]);
   ok(["gen",app,"--wire",wire,"--write-requests","--binding-import","./binding-"+wire+".ts","--out",tw]);
   ok(["gen",app,"--wire",wire,"--lang","python","--write-requests","--binding-import","binding_"+wire,"--out",pw]);
   ok(["gen",app,"--wire",wire,"--lang","python","--window-requests","--binding-import","binding_"+wire,"--out",win]);
   const t=readFileSync(ts,"utf8"), p=readFileSync(py,"utf8"), w=readFileSync(tw,"utf8"), q=readFileSync(pw,"utf8"), x=readFileSync(win,"utf8");
   assert.match(t,/delta: string;/);assert.match(t,/runningMass: string;/);assert.match(t,/observed: never/);
   assert.match(t,/"expect":\{"revision":\{"range":\[0,1000000\],"ty":"Int"\}\}/);
   assert.match(p,/def apply_weighing_correct\(client: Client, target: WeighingCorrectIds, values: WeighingCorrectValues, expect: WeighingCorrectExpect/);
   assert.match(w,/"delta": string;.*"observed": string;.*"revision": number/);
   assert.match(w,/function createOrdinary\(/);
   assert.match(q,/"delta": str, "note": str, "observed": str, "revision": int/);
   assert.match(q,/def create_ordinary\(/);
   assert.match(x,/def window_weighing\(/);
   const fingerprint=t.match(/export const contractFingerprint = "([a-f0-9]{64})"/)?.[1];
   assert.ok(fingerprint);for(const text of [p,w,q,x])assert.ok(text.includes(fingerprint));
  }
 }finally{rmSync(dir,{recursive:true,force:true});}
});

test("bad precision, unknown revision, nonnumeric running sum and absent sort field fail actual definition admission",()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-material-invalid-"));
 try{
  for(const [old,replacement,code] of [
   ["Decimal(22,2)","Decimal(39,2)","DEF.BAD_DECIMAL_TYPE"],
   ["expect revision","expect missing","DEF.UNKNOWN_FIELD"],
   ["window runningMass = sum delta","window runningMass = sum note","DEF.UNSUPPORTED"],
   ["sort observed,id","sort missing,id","DEF.UNKNOWN_FIELD"],
  ]){
   assert.equal(source.split(old).length,2);
   const file=join(dir,"invalid.aip");writeFileSync(file,source.replace(old,replacement));
   const r=cli(["check",file,"--for-postgres-init"]);
   assert.equal(r.status,1,r.stdout);assert.equal(r.stdout,"");
   const report=JSON.parse(r.stderr);
   assert.equal(report.code,"DEF.INVALID_DEFINITION");
   assert.ok(report.diagnostics.some(d=>d.code===code && d.located===true),JSON.stringify(report));
  }
 }finally{rmSync(dir,{recursive:true,force:true});}
});
