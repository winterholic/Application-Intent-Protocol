// Actual offline CLI compatibility candidate discovery. Nothing is approved,
// installed, deployed, or sent to a service.
import assert from "node:assert/strict";
import {spawnSync} from "node:child_process";
import {mkdtempSync,readFileSync,rmSync,writeFileSync,existsSync} from "node:fs";
import {tmpdir} from "node:os";
import {join,resolve} from "node:path";
import {test} from "node:test";

const root=resolve(import.meta.dirname,"../..");
const binary=resolve(process.env.AIP_BIN || resolve(root,process.env.CARGO_TARGET_DIR || "target","debug/aip"));
const env=Object.fromEntries(["PATH","HOME","TMPDIR","LANG"].filter(key=>process.env[key]!==undefined).map(key=>[key,process.env[key]]));
const base=readFileSync(join(root,"product/examples/calibration-authoring/app.aip"),"utf8");
const existing='\noperation read inspect { input {} output { length: Int } allow actor != null effect none deadline 2s implementation "private.inspect" }\n';
const added='\noperation read added { input {} output { length: Int } allow false effect none deadline 2s implementation "private.added" }\n';
const addedJob=added.replace("operation read added","operation job addedJob");
const oldText=base+existing, newText=oldText+added+addedJob;
function command(args){
  const r=spawnSync(binary,["service",...args],{cwd:root,env,encoding:"utf8",timeout:30_000,maxBuffer:4*1024*1024});
  assert.ifError(r.error);assert.equal(r.signal,null);return r;
}
function good(args){
  const r=command(args);
  assert.equal(r.status,0,r.stderr);
  assert.equal(r.stderr,"");
  return JSON.parse(r.stdout);
}
function inspect(old,newer,wire="decimal",scope="all-extensions"){
  return good(["compat-inspect","--old",old,"--new",newer,"--wire",wire,"--scope",scope]);
}
function flags(result){
  assert.equal(result.ok,true);
  assert.equal(result.reportVersion,"aip-compat-inspect/1");
  assert.equal(result.scope,"local-definition");
  assert.equal(result.approvalRequired,true);
  for(const key of ["manifestCreated","allowlistSelected","executed","authorizationChecked","deploymentChecked","adapterChecked"])assert.equal(result[key],false,key);
  assert.equal("manifest" in result,false);
  const text=JSON.stringify(result);
  for(const marker of ["private.inspect","private.added","calibration.prepareInspectionDigest","activeTechnician","implementation","oldDefinition","newDefinition"])assert.equal(text.includes(marker),false,marker);
}
for(const wire of ["decimal","safe"]){
  test("compat-inspect reports only public shared candidates and exact contract identities ("+wire+")",()=>{
    const dir=mkdtempSync(join(tmpdir(),"aip-compat-inspect-"));
    try{
      const old=join(dir,"old.aip"), newer=join(dir,"new.aip"), embedded=join(dir,"new.e.py");
      writeFileSync(old,oldText);writeFileSync(newer,newText);
      writeFileSync(embedded,'from aip.define import aip\ndefinition = aip("""\n'+newText+'\n""")\n');
      const planArgs=["compat-plan","--old",old,"--new",newer,"--wire",wire,"--allow-read","inspect"];
      const planBefore=good(planArgs);
      const result=inspect(old,newer,wire);flags(result);
      assert.equal(result.eligible,true);assert.equal(result.reason,null);
      assert.equal(result.idWire,wire==="decimal"?"decimal-string-v13":"safe-number-v13");
      assert.equal(result.contractScope,"all-extensions");
      assert.deepEqual(result.candidates,{
        sharedReads:["inspect"],
        resourceReads:["Calibration","Measurement.completedCount"],
        writes:["Calibration.$compose","Calibration.archive","Measurement.$create"],
        writeExtensions:["Calibration.archiveOne"],
        jobs:["prepareInspectionDigest"],
      });
      assert.deepEqual(result.added,{reads:["added"],jobs:["addedJob"]});
      // Neither unexposed resource names, imaginary create actions nor the
      // read-extension name (not a compat-plan read-operation family) appears.
      assert.equal(JSON.stringify(result.candidates).includes("Technician"),false);
      assert.equal(JSON.stringify(result.candidates).includes("Station"),false);
      assert.equal(JSON.stringify(result.candidates).includes("Calibration.stationSummary"),false);
      for(const [side,file] of [["old",old],["new",newer]]){
        const catalog=good(["catalog",file,"--wire",wire,"--canonical"]);
        assert.deepEqual(result[side],{executionDigest:catalog.executionDigest,contractFingerprint:catalog.legacyFingerprints["all-extensions"]});
      }
      assert.deepEqual(inspect(old,embedded,wire),result);
      // Inspection itself never writes or mutates a plan. Existing explicit
      // compat-plan output remains exactly unchanged.
      assert.deepEqual(good(planArgs),planBefore);
      assert.deepEqual(planBefore.manifest.pairs[0].allowSharedReads,["inspect"]);
      const out=join(dir,"should-not-exist.json");
      assert.notEqual(command(["compat-inspect","--old",old,"--new",newer,"--out",out]).status,0);
      assert.equal(existsSync(out),false);
      assert.notEqual(command(["compat-inspect","--old",old,"--new",newer,"--allow-read","inspect"]).status,0);
      // Candidate projection is constrained by the selected contract scope,
      // not a promise that a configured adapter supports every call.
      const narrower=inspect(old,newer,wire,"extensions");flags(narrower);
      assert.equal(narrower.eligible,true);
      assert.deepEqual(narrower.candidates.sharedReads,["inspect"]);
      assert.deepEqual(narrower.candidates.jobs,[]);
      assert.deepEqual(narrower.candidates.writeExtensions,[]);
      assert.deepEqual(narrower.added.jobs,[]);
      const apply=inspect(old,newer,wire,"apply");flags(apply);
      assert.equal(apply.eligible,false);
      assert.equal(apply.reason,"fingerprint-unchanged");
      assert.ok(Object.values(apply.candidates).every(list=>list.length===0));
    }finally{rmSync(dir,{recursive:true,force:true});}
  });
}
test("compat-inspect reports existing ineligibility reasons, no proposed allow-list or private definition text",()=>{
  const dir=mkdtempSync(join(tmpdir(),"aip-compat-inspect-negative-"));
  try{
    const old=join(dir,"old.aip"), newer=join(dir,"new.aip");
    const cases=[
      ["no-addition",oldText,oldText],
      ["global-facts-changed",oldText,newText+"\nresource HiddenExtra { fields { id: Id } }\n"],
      ["existing-operation-changed",oldText,newText.replace('implementation "private.inspect"','implementation "private.changed"')],
      ["existing-operation-removed",oldText,base+added],
      ["non-read-operation-added",oldText,oldText+added.replace("operation read added { input {}","operation stream added { input {} chunk { text: Text(0..20) }")],
      ["old-definition-invalid","private-invalid-old",newText],
      ["new-definition-invalid",oldText,"private-invalid-new"],
    ];
    for(const [reason,before,after] of cases){
      writeFileSync(old,before);writeFileSync(newer,after);
      const result=inspect(old,newer);flags(result);
      assert.equal(result.eligible,false,reason);
      assert.equal(result.reason,reason);
      assert.ok(Object.values(result.candidates).every(list=>list.length===0));
      assert.deepEqual(result.added,{reads:[],jobs:[]});
      const invalid=reason.endsWith("-definition-invalid");
      assert.equal(result.old===null,invalid);
      assert.equal(result.new===null,invalid);
      assert.equal(JSON.stringify(result).includes("private-invalid"),false);
      assert.equal(JSON.stringify(result).includes("private.changed"),false);
      if(!invalid){
        assert.match(result.old.executionDigest,/^[a-f0-9]{64}$/u);
        assert.match(result.new.contractFingerprint,/^[a-f0-9]{64}$/u);
      }
    }
    writeFileSync(old,oldText);writeFileSync(newer,newText);
    assert.notEqual(command(["compat-inspect","--old",old,"--new",newer,"--scope","other"]).status,0);
    assert.notEqual(command(["compat-inspect","--old",join(dir,"missing.aip"),"--new",newer]).status,0);
  }finally{rmSync(dir,{recursive:true,force:true});}
});
