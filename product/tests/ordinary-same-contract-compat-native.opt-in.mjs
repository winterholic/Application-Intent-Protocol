// Bounded same-definition cross-build compatibility, not a changed-schema
// coexistence or installed release test. Supply exact authorized historical
// CLI and SDK source root explicitly; there is no network or fallback.
import assert from "node:assert/strict";
import {readFileSync,writeFileSync,mkdirSync,realpathSync} from "node:fs";
import {createHash} from "node:crypto";
import {join,resolve} from "node:path";
import {after,test} from "node:test";
import {connect} from "../sdk/index.ts";
import {startFixture,cleanupTemp,root,run,binary} from "../test-support/service-fixture.mjs";
const oldBin=process.env.AIP_COMPAT_OLD_BIN;
const oldRoot=process.env.AIP_COMPAT_OLD_SDK_ROOT;
assert.ok(oldBin && oldRoot,"explicit historical CLI and SDK source inputs required");
assert.equal(createHash("sha256").update(readFileSync(oldBin)).digest("hex"),"88621bea0a966a6c56d6c20fff64bbdab6c1f6fe883166866c7b6e1146ef85f6");
// The fixed checked-in manifest attests byte equality to the retained source
// tree only; it is not publisher authenticity or a package signature.
const manifest=JSON.parse(readFileSync(new URL("./fixtures/same-contract-compat-88621be.sha256.json",import.meta.url),"utf8"));
assert.equal(manifest.version,1);
assert.equal(manifest.sourceTree,"b24582105dac09beb641b06c104a54458272cb03");
assert.equal(manifest.cliSha256,"88621bea0a966a6c56d6c20fff64bbdab6c1f6fe883166866c7b6e1146ef85f6");
const archiveRoot=realpathSync(oldRoot);
const entries=Object.entries(manifest.files);
assert.equal(entries.length,110);
for(const [relative,expected] of entries) {
  assert.match(relative,/^(?:product\/(?:sdk|python)|crates\/(?:aip-transport\/client|aip-sdk-gen\/sdk))\/[A-Za-z0-9._/-]+$/u);
  assert.ok(relative.split("/").every(part=>part!=="" && part!=="." && part!==".."));
  assert.match(expected,/^[0-9a-f]{64}$/u);
  const file=resolve(archiveRoot,relative);
  assert.equal(realpathSync(file),file,"historical SDK archive paths must be regular extracted paths");
  assert.equal(createHash("sha256").update(readFileSync(file)).digest("hex"),expected,relative);
}

const definition=`
actor Registrar
resource Registrar { fields { id: Id } }
resource ParcelTag {
  fields { id: Id; label: Text(1..60) }
  rows read when true
  transition rename { from true; allow actor != null; patch label }
  expose apply rename { target id; bulk maxRows 1 }
  expose read { select id, label; sort id; budget { rows 10; depth 1; deadline 2s; cost 100 } }
}
`;
const seed=`
INSERT INTO \${S}.registrar(id) VALUES (1);
INSERT INTO \${S}.parcel_tag(id,label) VALUES (1,'north'),(2,'south'),(3,'east'),(4,'west'),(5,'spare');
`;
after(cleanupTemp);
for(const wire of ["decimal","safe"]) test("unchanged contract historical and current SDKs ("+wire+")",{timeout:120000},async()=>{
  const f=await startFixture({definition,seed,wire,sdkImport:join(root,"product/sdk/index.ts")});
  try {
    const oldDir=join(f.dir,"old");mkdirSync(oldDir);
    const oldCheck=JSON.parse(run(oldBin,["service","check",f.appPath]));
    const newCheck=JSON.parse(run(binary,["service","check",f.appPath]));
    assert.equal(oldCheck.ok,true);assert.equal(newCheck.ok,true);
    assert.equal(oldCheck.executionDigest,newCheck.executionDigest);
    const oldCatalog=JSON.parse(run(oldBin,["service","catalog",f.appPath,"--public","--wire",wire]));
    const newCatalog=JSON.parse(run(binary,["service","catalog",f.appPath,"--public","--wire",wire]));
    assert.equal(oldCatalog.contractFingerprint,newCatalog.contractFingerprint);
    assert.equal(newCatalog.contractFingerprint,f.fingerprint);assert.equal(f.serviceFingerprint,f.fingerprint);
    run(oldBin,["service","gen",f.appPath,"--wire",wire,"--out",join(oldDir,"binding.ts"),"--sdk-import",join(oldRoot,"product/sdk/index.ts")]);
    run(oldBin,["service","gen",f.appPath,"--lang","python","--wire",wire,"--out",join(oldDir,"binding.py")]);
    const oldContract=(await import(join(oldDir,"binding.ts"))).contract;
    const newContract=(await import(join(f.dir,"binding.ts"))).contract;
    assert.equal(oldContract.fingerprint,newContract.fingerprint);
    const oldConnect=(await import(join(oldRoot,"product/sdk/index.ts"))).connect;
    const id=n=>wire==="safe"?n:String(n);
    const labels=["north","south","east","west","spare"];
    const expected=()=>labels.map((label,i)=>({id:id(i+1),label}));
    const db=()=>JSON.parse(f.sql("SELECT json_agg(json_build_array(id,label) ORDER BY id) FROM ${S}.parcel_tag"));
    const dbExpected=()=>labels.map((label,i)=>[i+1,label]);
    const query={read:"ParcelTag",select:["id","label"],sort:[{field:"id",dir:"asc"}]};
    const req=(n,label)=>({apply:"ParcelTag.rename",target:{ids:[id(n)]},values:{label}});
    const oldTs=()=>oldConnect(f.base,f.tokens.user,oldContract);
    const newTs=()=>connect(f.base,f.tokens.user,newContract);
    assert.deepEqual((await oldTs().read(query)).rows,expected());
    assert.deepEqual((await newTs().read(query)).rows,expected());
    for(const [n,label,key,writer,replayer] of [[1,"north dock","old-ts",oldTs,newTs],[2,"south dock","new-ts",newTs,oldTs]]) {
      const first=await writer().apply(req(n,label),{key});
      assert.equal(first.ok,true,JSON.stringify(first));assert.deepEqual(first.changed,[id(n)]);
      labels[n-1]=label;
      assert.deepEqual((await replayer().read(query)).rows,expected());assert.deepEqual(db(),dbExpected());
      const replay=await replayer().apply(req(n,label),{key});
      assert.equal(replay.ok,true,JSON.stringify(replay));assert.equal(replay.replayed,true);
      assert.deepEqual(replay.changed,first.changed);assert.deepEqual(db(),dbExpected());
    }
    const py=async(older,n,label,key)=>{
      const dir=older?oldDir:f.dir;
      const source=older?oldRoot:root;
      const path=join(dir,"run.py");
      writeFileSync(path,`
import json,sys
sys.path.insert(0,${JSON.stringify(join(source,"product/python"))})
from aip_sdk import Client
from binding import CONTRACT_FINGERPRINT, read_parcel_tag, apply_parcel_tag_rename
c=Client(${JSON.stringify(f.base)},${JSON.stringify(f.tokens.user)},contract_fingerprint=CONTRACT_FINGERPRINT)
query=${JSON.stringify(query)}
before=read_parcel_tag(c,query)
receipt=apply_parcel_tag_rename(c,{"ids":[${JSON.stringify(id(n))}]},{"label":${JSON.stringify(label)}},key=${JSON.stringify(key)})
print(json.dumps({"fingerprint":CONTRACT_FINGERPRINT,"before":before,"receipt":receipt,"after":read_parcel_tag(c,query)}))
`);
      const result=JSON.parse(run("python3",[path],{cwd:dir,env:{PYTHONDONTWRITEBYTECODE:"1"}}));
      assert.equal(result.fingerprint,f.fingerprint);
      assert.equal(result.receipt.ok,true,JSON.stringify(result.receipt));assert.deepEqual(result.receipt.changed,[id(n)]);
      return result;
    };
    for(const [older,n,label,key] of [[true,3,"east dock","old-py"],[false,4,"west dock","new-py"]]){
      const before=expected(),first=await py(older,n,label,key);
      assert.deepEqual(first.before,before);labels[n-1]=label;
      assert.deepEqual(first.after,expected());assert.deepEqual(db(),dbExpected());
      const replay=await py(!older,n,label,key);
      assert.equal(replay.receipt.replayed,true);assert.deepEqual(replay.before,expected());assert.deepEqual(replay.after,expected());
      assert.deepEqual(db(),dbExpected());
    }
    assert.deepEqual((await oldTs().read(query)).rows,expected());
    assert.deepEqual((await newTs().read(query)).rows,expected());assert.deepEqual(db(),dbExpected());
    console.log(JSON.stringify({wire,executionDigest:newCheck.executionDigest,fingerprint:f.fingerprint,persisted:dbExpected(),crossBuildReplays:4}));
  } finally {await f.stop();}
});
