// DEFAULT-03: the actual offline preflight static allow-list distinguishes
// provider selection and existing quota defaults/overrides, without identifying
// a storage endpoint, directory, bucket, credentials or environment names.
import assert from "node:assert/strict";
import {spawnSync} from "node:child_process";
import {mkdtempSync,rmSync,writeFileSync} from "node:fs";
import {tmpdir} from "node:os";
import {dirname,join,resolve} from "node:path";
import {fileURLToPath} from "node:url";
import {test} from "node:test";
const root=resolve(dirname(fileURLToPath(import.meta.url)),"../..");
const binary=process.env.AIP_BIN??join(root,"target/debug/aip");
const definition=join(root,"product/tests/fixtures/ordinary-gallery-pdf/app.aip");
const G=1024**3;
const field=(value,source)=>({value,source});
const base={schema:"aip_test_object_provenance",auth:{issuer:"https://issuer.example",audience:"aip-api",jwks:{kind:"file",path:"UNUSED_PUBLIC_KEY_SENTINEL"}}};

const s3={kind:"s3",endpoint:"https://private-endpoint-sentinel.invalid",bucket:"private-bucket-sentinel",region:"private-region-sentinel",access_key_env:"PRIVATE_ACCESS_ENV_SENTINEL",secret_key_env:"PRIVATE_SECRET_ENV_SENTINEL",session_token_env:"PRIVATE_SESSION_ENV_SENTINEL",ca_file:"PRIVATE_CA_FILE_SENTINEL"};
const gcs={kind:"gcs_hmac",bucket:"private-gcs-bucket-sentinel",access_key_env:"PRIVATE_GCS_ACCESS_SENTINEL",secret_key_env:"PRIVATE_GCS_SECRET_SENTINEL"};
const sentinels=["UNUSED_PUBLIC_KEY_SENTINEL","PRIVATE_LOCAL_OBJECT_DIRECTORY_SENTINEL","private-endpoint-sentinel","private-bucket-sentinel","private-region-sentinel","PRIVATE_ACCESS_ENV_SENTINEL","PRIVATE_SECRET_ENV_SENTINEL","PRIVATE_SESSION_ENV_SENTINEL","PRIVATE_CA_FILE_SENTINEL","private-gcs-bucket-sentinel","PRIVATE_GCS_ACCESS_SENTINEL","PRIVATE_GCS_SECRET_SENTINEL"];
function stripped(e){
  const clone=structuredClone(e);
  for(const key of Object.keys(clone.fields))if(key.startsWith("objects."))delete clone.fields[key];
  delete clone.sections.objects;
  // The interpretation law lists the `objects` key itself (given/null/omitted), which varies with the profile like its fields.
  delete clone.interpretation.keys.objects;
  return clone;
}
test("offline object provider quota provenance, unchanged unrelated defaults and redaction",()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-object-provenance-"));
 try{
  // Existing static local-provider validation initializes its own directory.
  // Keep that side effect inside this fixture, not the repository working tree.
  const local={kind:"local",directory:join(dir,"PRIVATE_LOCAL_OBJECT_DIRECTORY_SENTINEL")};
  const profiles=[
    ["omitted",{}, {enabled:field(false,"default")}, "default"],
    ["null",{objects:null},{enabled:field(false,"explicit-null")},"explicit-null"],
    ["local-default",{objects:local},{enabled:field(true,"explicit"),kind:field("local","explicit"),max_bytes:field(5*G,"default"),max_total_bytes:field(10*G,"default"),max_objects:field(1000,"default")},"explicit"],
    ["local-partial",{objects:{...local,max_objects:7}},{enabled:field(true,"explicit"),kind:field("local","explicit"),max_bytes:field(5*G,"default"),max_total_bytes:field(10*G,"default"),max_objects:field(7,"explicit")},"explicit"],
    ["local-explicit-bytes",{objects:{...local,max_bytes:4096,max_total_bytes:8192}},{enabled:field(true,"explicit"),kind:field("local","explicit"),max_bytes:field(4096,"explicit"),max_total_bytes:field(8192,"explicit"),max_objects:field(1000,"default")},"explicit"],
    ["s3-default",{objects:s3},{enabled:field(true,"explicit"),kind:field("s3","explicit"),max_total_bytes:field(10*G,"default"),max_objects:field(1000,"default")},"explicit"],
    ["gcs-partial",{objects:{...gcs,max_total_bytes:123456,max_objects:11}},{enabled:field(true,"explicit"),kind:field("gcs_hmac","explicit"),max_total_bytes:field(123456,"explicit"),max_objects:field(11,"explicit")},"explicit"],
  ];
  let reference;
  for(const [name,extra,expected,origin] of profiles){
    const file=join(dir,name+".json");writeFileSync(file,JSON.stringify({...base,...extra}));
    // No --live: remote providers must not be contacted. There are no real
    // credentials, keys or database in these candidates. The local provider root is owned by this temporary fixture.
    const child=spawnSync(binary,["service","preflight",definition,"--config",file],{cwd:root,encoding:"utf8",timeout:30000,maxBuffer:4*1024*1024});
    assert.equal(child.error,undefined,child.error?.message);
    const remote=name.startsWith("s3")||name.startsWith("gcs");
    assert.equal(child.status,remote?1:0,"remote synthetic provider has no configured credentials");
    const report=JSON.parse(child.stdout),e=report.effectiveConfig;
    assert.equal(report.ok,!remote);
    if(remote)assert.ok(report.blocking.some(f=>f.code==="INFRASTRUCTURE_CONFIG"),"static provenance is not provider readiness");
    assert.equal(e.schema,"aip-effective-config/1");assert.equal(e.scope,"static-config-only");assert.equal(e.defaultsContract.status,"compatible");
    const selected=Object.fromEntries(Object.entries(e.fields).filter(([key])=>key.startsWith("objects.")).map(([key,value])=>[key.slice(8),value]));
    assert.deepEqual(selected,expected,name);assert.deepEqual(e.sections.objects,{source:origin},name);
    for(const sentinel of sentinels)assert.ok(!JSON.stringify(e).includes(sentinel),"sensitive config name/path not emitted");
    if(reference===undefined)reference=stripped(e);else assert.deepEqual(stripped(e),reference,"unrelated effective fields unchanged");
  }
 }finally{rmSync(dir,{recursive:true,force:true});}
});
