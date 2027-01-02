// Existing compatibility manifest → exact SDK client configuration. No
// service or authority is created; the SDK still performs its live handshake.
import assert from "node:assert/strict";
import {spawnSync} from "node:child_process";
import {mkdtempSync,readFileSync,rmSync,writeFileSync,existsSync} from "node:fs";
import {tmpdir} from "node:os";
import {join,resolve} from "node:path";
import {test} from "node:test";
const root=resolve(import.meta.dirname,"../..");
const binary=resolve(process.env.AIP_BIN||resolve(root,process.env.CARGO_TARGET_DIR||"target","debug/aip"));
const sdk=process.env.AIP_INSTALLED_TS_SDK||join(root,"product/sdk/index.ts");
const python=process.env.AIP_PYTHON||"python3";
const pySdk=process.env.AIP_INSTALLED_PY_SDK||join(root,"product/python");
const env=Object.fromEntries(["PATH","HOME","TMPDIR","LANG","LD_LIBRARY_PATH"].filter(k=>process.env[k]!==undefined).map(k=>[k,process.env[k]]));
const base=readFileSync(join(root,"product/examples/calibration-authoring/app.aip"),"utf8");
const existing='\noperation read inspect { input {} output { length: Int } allow actor != null effect none deadline 2s implementation "private.inspect" }\n';
const added='\noperation read added { input {} output { length: Int } allow false effect none deadline 2s implementation "private.added" }\n';
const job=added.replace("operation read added","operation job addedJob");
function invoke(program,args,dir,extra={}){
 const r=spawnSync(program,args,{cwd:dir,env:{...env,...extra},encoding:"utf8",timeout:60000,maxBuffer:8*1024*1024});
 assert.ifError(r.error);assert.equal(r.signal,null);return r;
}
function good(r){assert.equal(r.status,0,r.stdout+"\n"+r.stderr);return r.stdout;}
function selectionShape(report,entry,wire,marker,serverSide,version){
 const other=serverSide==="old"?"new":"old";
 assert.equal(report.ok,true);assert.equal(report.reportVersion,"aip-compat-client-selection/1");
 assert.equal(report.scope,"local-definition");assert.equal(report.manifestVersion,version);
 assert.equal(report.contractScope,entry.scope??"all-extensions");
 assert.equal(report.idWire,wire==="decimal"?"decimal-string-v13":"safe-number-v13");
 assert.equal(report.localFingerprint,entry[other+"Fingerprint"]);
 assert.equal(report.localFactsDigest,entry[other+"FactsDigest"]);
 assert.equal(report.serverFingerprint,entry[serverSide+"Fingerprint"]);
 assert.equal(report.declaredServerFactsDigest,entry[serverSide+"FactsDigest"]);
 assert.equal(report.serverFactsDigest,marker);assert.equal(report.serverFactsDigestSource,"operator-supplied-unverified");
 for(const key of ["manifestCreated","allowlistSelected","authorizationChecked","deploymentChecked","adapterChecked","executed","operatorApprovalChecked"])assert.equal(report[key],false,key);
 assert.doesNotMatch(JSON.stringify(report),/private\.inspect|private\.added|oldDefinition|newDefinition|implementation|activeTechnician/u);
 const common={serverFingerprint:entry[serverSide+"Fingerprint"],serverFactsDigest:marker};
 const pyCommon={server_fingerprint:common.serverFingerprint,server_facts_digest:marker};
 const sorted=values=>[...values].sort();
 if(version.endsWith("/1")){
  assert.equal(report.connector,"connectCompatibilityReads");
  assert.deepEqual(report.typescript,{...common,allowedOperations:sorted(entry.allowSharedReads)});
  assert.deepEqual(report.python,{...pyCommon,allowed_operations:sorted(entry.allowSharedReads)});
 }else{
  assert.equal(report.connector,"connectCompatibility");
  const lists={operations:sorted(entry.allowSharedReads),resourceReads:sorted(entry.allowResourceReads),writes:sorted([...entry.allowWrites,...entry.allowWriteExtensions]),jobs:sorted(entry.allowJobs)};
  assert.deepEqual(report.typescript,{...common,...lists});
  assert.deepEqual(report.python,{...pyCommon,operations:lists.operations,resource_reads:lists.resourceReads,writes:lists.writes,jobs:lists.jobs});
 }
}
for(const wire of ["decimal","safe"])test("explicit operator manifest produces exact existing TS/Python client selection "+wire,{timeout:120000},()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-compat-client-selection-"));
 try{
  const old=join(dir,"old.aip"),newer=join(dir,"new.aip"),other=join(dir,"other.aip"),manifest=join(dir,"operator.json");
  writeFileSync(old,base+existing);writeFileSync(newer,base+existing+added+job);writeFileSync(other,base);
  const cli=args=>invoke(binary,["service",...args],dir);
  const call=(local,server,peer,marker,extra=[])=>cli(["compat-client-selection","--manifest",manifest,"--local",local,"--server-definition",server,"--peer-fingerprint",peer,"--server-facts-digest",marker,"--wire",wire,...extra]);
  const v1args=["compat-plan","--old",old,"--new",newer,"--wire",wire,"--allow-read","inspect"];
  const v2args=[...v1args,"--allow-resource-read","Calibration","--allow-write","Calibration.archive","--allow-write-extension","Calibration.archiveOne","--allow-job","prepareInspectionDigest"];
  const marker="a".repeat(64); // explicit opaque deployment marker, not inferred from either definition
  const scopedArgs=[...v1args,"--scope","extensions","--allow-resource-read","Calibration","--allow-write","Calibration.archive"];
  const v1before=good(cli(v1args)),v2before=good(cli(v2args)),scopedBefore=good(cli(scopedArgs));
  for(const source of [v1before,v2before,scopedBefore]){
   const m=JSON.parse(source).manifest,entry=m.pairs[0],version=m.manifestVersion;
   const narrow=entry.scope==="extensions", scopeArgs=narrow?["--scope","extensions"]:[];
   if(narrow)assert.equal(version,"aip-operation-compatibility/2");
   const raw=JSON.stringify(m);writeFileSync(manifest,raw);
   if(narrow){
    const mismatch=call(old,newer,entry.newFingerprint,marker);
    assert.notEqual(mismatch.status,0);
    assert.equal(JSON.parse(mismatch.stderr).code,"COMPAT_SELECTION");
   }
   for(const [local,server,side] of [[old,newer,"new"],[newer,old,"old"]]){
    const report=JSON.parse(good(call(local,server,entry[side+"Fingerprint"],marker,scopeArgs)));
    selectionShape(report,entry,wire,marker,side,version);
    assert.notEqual(report.serverFactsDigest,report.declaredServerFactsDigest);
    assert.equal(readFileSync(manifest,"utf8"),raw);
   }
   // Existing generated caller + exact new local configuration, with a
   // transport that must never run for a non-approved declared operation.
   const report=JSON.parse(good(call(newer,old,entry.oldFingerprint,marker,scopeArgs)));
   const binding=join(dir,"binding.ts"),catalog=join(dir,"catalog.json"),selection=join(dir,"selection.json");
   if(!existsSync(binding)||narrow)good(cli(["gen",newer,"--lang","ts","--wire",wire,"--sdk-import",sdk,"--out",binding,...(narrow?["--read-only"]:[])]));
   const catalogRaw=good(cli(["catalog",newer,"--wire",wire]));
   const catalogData=JSON.parse(catalogRaw);
   assert.equal(narrow?catalogData.readOnlyContractFingerprint:catalogData.contractFingerprint,report.localFingerprint);
   if(narrow)assert.notEqual(catalogData.contractFingerprint,report.localFingerprint);
   writeFileSync(catalog,catalogRaw);
   writeFileSync(selection,JSON.stringify(report));
   writeFileSync(join(dir,"package.json"),'{"type":"module"}\n');
   writeFileSync(join(dir,"probe.ts"),`import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import {connectCompatibility,connectCompatibilityReads} from ${JSON.stringify(sdk)};
import {contract} from "./binding.ts";
const report=JSON.parse(readFileSync("./selection.json","utf8"));
assert.equal(contract.fingerprint,report.localFingerprint);
let calls=0; const transport=async()=>{calls++;throw new Error("unexpected network");};
const client=report.connector==="connectCompatibilityReads"?connectCompatibilityReads("https://aip.invalid","fixture",contract,report.typescript,transport):connectCompatibility("https://aip.invalid","fixture",contract,report.typescript,transport);
await assert.rejects((client as any).operation("added",{}),{code:"WIRE.NOT_EXPOSED"});
assert.equal(calls,0);
`);
   good(invoke(process.execPath,["--experimental-strip-types","probe.ts"],dir));
   writeFileSync(join(dir,"probe.py"),`import json
from aip_sdk import connect_compatibility, connect_compatibility_reads, AipError
with open("selection.json", encoding="utf-8") as f: report = json.load(f)
with open("catalog.json", encoding="utf-8") as f: catalog = json.load(f)
fingerprint = catalog["readOnlyContractFingerprint"] if report["contractScope"] == "extensions" else catalog["contractFingerprint"]
assert report["localFingerprint"] == fingerprint
def transport(*args, **kwargs):
    raise AssertionError("unexpected network")
connect = connect_compatibility_reads if report["connector"] == "connectCompatibilityReads" else connect_compatibility
client = connect("https://aip.invalid", "fixture", fingerprint, report["idWire"], catalog["operations"], transport=transport, **report["python"])
try:
    client.operation("added", {})
except AipError as exc:
    assert exc.code == "WIRE.NOT_EXPOSED"
else:
    raise AssertionError("unapproved operation was accepted")
`);
   good(invoke(python,["probe.py"],dir,{PYTHONPATH:pySdk}));
  }
  // A server-side manifest may include more than one peer. Select exactly
  // the local caller's pair; never union the other pair's approved surface.
  const m=JSON.parse(v2before).manifest,entry=m.pairs[0];
  const otherManifest=JSON.parse(good(cli(["compat-plan","--old",other,"--new",newer,"--wire",wire,"--allow-resource-read","Measurement.completedCount"]))).manifest;
  m.pairs.push(otherManifest.pairs[0]);writeFileSync(manifest,JSON.stringify(m));
  const multi=JSON.parse(good(call(old,newer,entry.newFingerprint,marker)));
  selectionShape(multi,entry,wire,marker,"new",m.manifestVersion);
  assert.ok(!multi.typescript.resourceReads.includes("Measurement.completedCount"));
  const otherSelection=JSON.parse(good(call(other,newer,entry.newFingerprint,marker)));
  selectionShape(otherSelection,otherManifest.pairs[0],wire,marker,"new",m.manifestVersion);
  assert.deepEqual(otherSelection.typescript.operations,[]);
  const reject=r=>{
   assert.notEqual(r.status,0);assert.doesNotMatch(r.stdout+r.stderr,/private\.inspect|private\.added|oldDefinition|newDefinition/u);
   if(r.status===1)assert.equal(JSON.parse(r.stderr).code,"COMPAT_SELECTION");
  };
  reject(call(old,newer,entry.oldFingerprint,marker));
  reject(call(newer,newer,entry.newFingerprint,marker));
  reject(call(old,newer,entry.newFingerprint,"bad-digest"));
  reject(call(old,newer,entry.newFingerprint,marker,["--scope","apply"]));
  const copy=()=>JSON.parse(JSON.stringify(m));
  for(const mutate of [
   x=>x.pairs.push({...x.pairs[0]}),
   x=>x.pairs[0].newFactsDigest="b".repeat(64),
   x=>x.pairs[0].allowSharedReads.push("added"),
   x=>x.pairs[0].allowWrites.push("Calibration.archive"),
   x=>x.pairs[0].idWire=wire==="decimal"?"safe-number-v13":"decimal-string-v13",
   x=>x.pairs[1].newDefinition+="\nresource Unrelated { fields { id: Id } }\n",
  ]){
   const broken=copy();mutate(broken);writeFileSync(manifest,JSON.stringify(broken));
   reject(call(old,newer,entry.newFingerprint,marker));
  }
  assert.equal(good(cli(v1args)),v1before);
  assert.equal(good(cli(v2args)),v2before);
  assert.equal(good(cli(scopedArgs)),scopedBefore);
 }finally{rmSync(dir,{recursive:true,force:true});}
});
