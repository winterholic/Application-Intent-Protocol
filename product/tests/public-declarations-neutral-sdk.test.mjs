// Actual neutral public CLI projection → existing TS/Python SDK validators.
// No adapter, service, worker, provider request, or private application source.
import assert from "node:assert/strict";
import {spawnSync} from "node:child_process";
import {mkdtempSync,readFileSync,rmSync,writeFileSync} from "node:fs";
import {tmpdir} from "node:os";
import {join,resolve} from "node:path";
import {test} from "node:test";
const root=resolve(import.meta.dirname,"../..");
const binary=resolve(process.env.AIP_BIN||resolve(root,process.env.CARGO_TARGET_DIR||"target","debug/aip"));
const sdk=process.env.AIP_INSTALLED_TS_SDK||join(root,"product/sdk/index.ts");
const python=process.env.AIP_PYTHON||"python3", pySdk=process.env.AIP_INSTALLED_PY_SDK||join(root,"product/python");
const fixture=join(root,"product/tests/fixtures/neutral-metrology-declarations/app.aip");
const env=Object.fromEntries(["PATH","HOME","TMPDIR","LANG","LD_LIBRARY_PATH"].filter(k=>process.env[k]!==undefined).map(k=>[k,process.env[k]]));
function run(program,args,dir,extra={}){
 const r=spawnSync(program,args,{cwd:dir,env:{...env,...extra},encoding:"utf8",timeout:60000,maxBuffer:8*1024*1024});
 assert.ifError(r.error);assert.equal(r.signal,null);assert.equal(r.status,0,r.stdout+"\n"+r.stderr);return r.stdout;
}
for(const wire of ["decimal","safe"])test("neutral metrology public declaration schema and SDK projection "+wire,()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-neutral-declaration-sdk-"));
 try{
  const publicReport=JSON.parse(run(binary,["service","catalog",fixture,"--wire",wire,"--public"],dir));
  const full=JSON.parse(run(binary,["service","catalog",fixture,"--wire",wire],dir));
  assert.equal(publicReport.ok,true);
  assert.deepEqual(publicReport.declarations,full.publicDeclarations);
  const fingerprint=publicReport.contractFingerprint;
  assert.match(fingerprint,/^[a-f0-9]{64}$/u);
  for(const lang of ["ts","python"]){
   const output=join(dir,lang==="ts"?"binding.ts":"binding.py");
   const gen=JSON.parse(run(binary,["service","gen",fixture,"--wire",wire,"--lang",lang,"--out",output],dir));
   assert.equal(gen.fingerprint,fingerprint);
  }
  const declaration=publicReport.declarations;
  assert.equal(declaration.authorization,"checked-on-call");
  assert.equal(declaration.idWire,wire==="decimal"?"decimal-string-v13":"safe-number-v13");
  const surface=declaration.resources;
  assert.ok(surface.Instrument.read&&surface.Instrument.create&&surface.Instrument.apply.adjust&&surface.Instrument.aggregates.inventoryCount);
  assert.ok(surface.Specimen.read.traverse.instrument&&surface.Technician.writeExtensions.settleLedger);
  assert.equal(surface.CalibrationLedger.apply,undefined,"internal CAS excluded");
  assert.equal(surface.ArchiveIndex.read.fields.payload.type,"Json");
  assert.deepEqual(declaration.operations.importObservations.accessKinds,["create","http","mongo","read"]);
  for(const secret of ["private_lab.","neutral_measurement_feed","neutral_observations","neutral-lab:","sourceAccess","nativePlan","executionDigest"])
    assert.equal(JSON.stringify(declaration).includes(secret),false,secret);
  // The same actual compiler value reaches both SDK validators. Mutations
  // exercise private metadata refusal and malformed typed descriptors.
  writeFileSync(join(dir,"report.json"),JSON.stringify(publicReport));
  writeFileSync(join(dir,"package.json"),'{"type":"module"}\n');
  writeFileSync(join(dir,"validate.ts"),`import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import {validateDeclarations} from ${JSON.stringify(sdk)};
const raw=JSON.parse(readFileSync("./report.json","utf8"));
const value=validateDeclarations(raw,raw.contractFingerprint);
assert.deepEqual(value.declarations,raw.declarations);
for(const mutate of [
 r=>r.declarations.operations.importObservations.implementation="private-marker",
 r=>r.declarations.operations.importObservations.dependencies.nativePlan={},
 r=>delete r.declarations.resources.ArchiveIndex.read.fields.payload.nullable,
 r=>r.declarations.operations.importObservations.accessKinds.push("bad.grant")
]){
 const bad=structuredClone(raw);mutate(bad);assert.throws(()=>validateDeclarations(bad),{code:"CLIENT.PROTOCOL_ERROR"});
}
console.log(JSON.stringify(value.declarations));
`);
  const ts=JSON.parse(run(process.execPath,["--experimental-strip-types","validate.ts"],dir));
  assert.deepEqual(ts,declaration);
  writeFileSync(join(dir,"validate.py"),`import copy, json
from aip_sdk import validate_declarations, AipError
with open("report.json",encoding="utf-8") as f: raw=json.load(f)
value=validate_declarations(raw,raw["contractFingerprint"])
assert value["declarations"] == raw["declarations"]
for mutate in (
 lambda r:r["declarations"]["operations"]["importObservations"].update(implementation="private-marker"),
 lambda r:r["declarations"]["operations"]["importObservations"]["dependencies"].update(nativePlan={}),
 lambda r:r["declarations"]["resources"]["ArchiveIndex"]["read"]["fields"]["payload"].pop("nullable"),
 lambda r:r["declarations"]["operations"]["importObservations"]["accessKinds"].append("bad.grant"),
):
 bad=copy.deepcopy(raw);mutate(bad)
 try: validate_declarations(bad)
 except AipError as exc: assert exc.code=="CLIENT.PROTOCOL_ERROR"
 else: raise AssertionError("invalid declaration accepted")
print(json.dumps(value["declarations"]))
`);
  const py=JSON.parse(run(python,["validate.py"],dir,{PYTHONPATH:pySdk}));
  assert.deepEqual(py,declaration);
 }finally{rmSync(dir,{recursive:true,force:true});}
});
