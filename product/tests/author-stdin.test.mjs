// Real product CLI: each local explain entrypoint accepts the same bounded
// request via file or explicit piped stdin, and retains its existing validator.
import assert from "node:assert/strict";
import {spawnSync} from "node:child_process";
import {mkdtempSync,rmSync,writeFileSync} from "node:fs";
import {tmpdir} from "node:os";
import {join,resolve} from "node:path";
import {test} from "node:test";

const root=resolve(import.meta.dirname,"../..");
const app=join(root,"product/examples/calibration-authoring/app.aip");
const binary=resolve(process.env.AIP_BIN || resolve(root,process.env.CARGO_TARGET_DIR || "target","debug/aip"));
const env=Object.fromEntries(["PATH","HOME","TMPDIR","LANG"].filter(key=>process.env[key]!==undefined).map(key=>[key,process.env[key]]));
const maxBytes=1024*1024;
function command(args,{input,cwd=root}={}){
  const r=spawnSync(binary,["service",...args],{cwd,env,input,encoding:"utf8",timeout:30000,maxBuffer:4*1024*1024});
  assert.ifError(r.error);
  assert.equal(r.signal,null);
  return r;
}
function asError(r,code,reason){
  assert.equal(r.status,1,r.stderr || r.stdout);
  assert.equal(r.stdout,"");
  const e=JSON.parse(r.stderr);
  assert.equal(e.ok,false);
  assert.equal(e.code,code);
  if(reason)assert.equal(e.reason,reason);
  assert.doesNotMatch(r.stderr,/private-marker/u);
  return e;
}
for(const wire of ["decimal","safe"])test(`all author explain paths accept exact equivalent file/stdin JSON, ${wire}`,()=>{
  const dir=mkdtempSync(join(tmpdir(),"aip-author-stdin-"));
  const path=join(dir,"input.json");
  try{
    const id=wire==="decimal"?"1":1;
    const cases=[
      ["explain-read",["--now","2026-12-31T00:00:00Z"],"--request","--request-stdin",{read:"Calibration",select:["id"],limit:1}],
      ["explain-read",["--now","2026-12-31T00:00:00Z"],"--request","--request-stdin",{aggregate:"Measurement.completedCount",input:{stationId:id}}],
      ["explain-write",[],"--request","--request-stdin",{apply:"Calibration.archive",target:{ids:[id]}}],
      ["explain-extension",["--name","Calibration.stationSummary"],"--input","--input-stdin",{stationId:id}],
      ["explain-extension",["--name","Calibration.archiveOne"],"--input","--input-stdin",{id}],
      ["explain-operation",["--name","prepareInspectionDigest"],"--input","--input-stdin",{}],
    ];
    for(const [name,extra,fileFlag,pipeFlag,input] of cases){
      const args=[name,app,"--wire",wire,...extra];
      const json=JSON.stringify(input);
      writeFileSync(path,json);
      const file=command([...args,fileFlag,path]);
      const pipe=command([...args,pipeFlag],{input:json});
      assert.equal(file.status,0,file.stderr);
      assert.equal(pipe.status,0,pipe.stderr || pipe.stdout);
      assert.equal(pipe.stdout,file.stdout,"existing explanation bytes remain exact");
      assert.equal(pipe.stderr,file.stderr);
      assert.equal(JSON.parse(pipe.stdout).executed,false);
    }
    // The existing descriptor-only operation call must not consume stdin.
    const descriptor=command(["explain-operation",app,"--name","prepareInspectionDigest","--wire",wire],{input:"ordinary unused stdin"});
    assert.equal(descriptor.status,0,descriptor.stderr);
    assert.equal(JSON.parse(descriptor.stdout).inputValidated,false);
    // A literal file named '-' is still a file under the old option.
    writeFileSync(join(dir,"-"),JSON.stringify({read:"Calibration",select:["id"],limit:1}));
    const literal=command(["explain-read",app,"--wire",wire,"--now","2026-12-31T00:00:00Z","--request","-"],{cwd:dir});
    assert.equal(literal.status,0,literal.stderr);
  }finally{rmSync(dir,{recursive:true,force:true});}
});
test("explicit stdin preserves bounded input, UTF-8, parser diagnostics and mutually exclusive flags",()=>{
  const dir=mkdtempSync(join(tmpdir(),"aip-author-stdin-boundary-"));
  const path=join(dir,"input.json");
  const operation=["explain-operation",app,"--name","prepareInspectionDigest","--wire","decimal"];
  try{
    for(const [input,code,reason] of [
      ['{"private-marker":not_json}',"BAD_REQUEST","SYNTAX"],
      ['{\n"private-marker":',"BAD_REQUEST","EOF"],
      ["","BAD_REQUEST","EOF"],
      [Buffer.from([0xff]),"REQUEST_IO","NOT_UTF8"],
      [Buffer.alloc(maxBytes+1,0x20),"INPUT_TOO_LARGE","OVER_LIMIT"],
    ]){
      writeFileSync(path,input);
      const file=asError(command([...operation,"--input",path]),code,reason);
      const pipe=asError(command([...operation,"--input-stdin"],{input}),code,reason);
      if(code==="BAD_REQUEST")assert.deepEqual(pipe,file,"same parser diagnosis, no raw values");
    }
    const exact=Buffer.concat([Buffer.alloc(maxBytes-2,0x20),Buffer.from("{}")]);
    writeFileSync(path,exact);
    const file=command([...operation,"--input",path]);
    const pipe=command([...operation,"--input-stdin"],{input:exact});
    assert.equal(file.status,0,file.stderr);
    assert.equal(pipe.status,0,pipe.stderr);
    assert.equal(pipe.stdout,file.stdout);
    for(const [args,fileFlag,pipeFlag] of [
      [["explain-read",app,"--now","2026-12-31T00:00:00Z"],"--request","--request-stdin"],
      [["explain-write",app],"--request","--request-stdin"],
      [["explain-extension",app,"--name","Calibration.stationSummary"],"--input","--input-stdin"],
      [operation,"--input","--input-stdin"],
    ]){
      const conflict=command([...args,fileFlag,path,pipeFlag],{input:"{}"});
      assert.equal(conflict.status,2,conflict.stderr);
      assert.equal(conflict.stdout,"");
      assert.match(conflict.stderr,/cannot be used with/u);
      assert.ok(conflict.stderr.includes(fileFlag) && conflict.stderr.includes(pipeFlag), conflict.stderr);
    }
    for(const args of [["explain-read",app,"--now","2026-12-31T00:00:00Z"],["explain-write",app]]){
      const missing=command(args,{input:"{}"});
      assert.equal(missing.status,2);
      assert.equal(missing.stdout,"");
    }
  }finally{rmSync(dir,{recursive:true,force:true});}
});


// Same ordinary contract across every supported operation lifetime: the
// local explanation must use exactly the corresponding existing validator.
const lifetimeDefinition = `actor principal
resource Entry { fields { id: Id; label: Text } rows read when true }
operation read inspect {
 input { entry: Entry; label: Text(1..4)?; limit: Int(1..3) }
 output { count: Int }
 allow actor != null
 effect none
 deadline 2s
 implementation "compute.inspect"
}
operation stream display {
 input { entry: Entry; label: Text(1..4)?; limit: Int(1..3) }
 chunk { label: Text(1..4) }
 output { count: Int }
 allow actor != null
 effect none
 deadline 2s
 maxChunks 3
 maxBytes 1000
 implementation "compute.display"
}
operation job prepare {
 input { entry: Entry; label: Text(1..4)?; limit: Int(1..3) }
 output { count: Int }
 allow actor != null
 effect none
 deadline 2s
 implementation "compute.prepare"
}`;
for (const wire of ["decimal", "safe"]) test(`offline explain-operation validates stream, sync and durable inputs, ${wire}`, () => {
  const dir=mkdtempSync(join(tmpdir(),"aip-author-lifetime-"));
  try {
    const definition=join(dir,"app.aip"), file=join(dir,"input.json");
    writeFileSync(definition,lifetimeDefinition);
    const catalogResult=command(["catalog",definition,"--wire",wire]);
    assert.equal(catalogResult.status,0,catalogResult.stderr);
    const catalog=JSON.parse(catalogResult.stdout);
    const id=wire==="decimal"?"1":1, wrongId=wire==="decimal"?1:"1";
    const valid={entry:id,label:"雪",limit:2};
    const cases=[
      [valid,true],[{...valid,label:null},true],
      [{...valid,label:"private-marker"},false],[{entry:id,limit:2},false],
      [{...valid,entry:wrongId},false],[{...valid,limit:4},false],
      [{...valid,extra:"private-marker"},false],[null,false],
    ];
    for (const [name,lifetime] of [["inspect","sync"],["display","stream"],["prepare","durable"]]) {
      const args=["explain-operation",definition,"--name",name,"--wire",wire];
      const description=command(args);
      assert.equal(description.status,0,description.stderr);
      const base=JSON.parse(description.stdout);
      assert.equal(base.inputValidated,false);
      assert.equal(base.contract.lifetime,lifetime);
      assert.deepEqual(base.contract,catalog.operations[name]);
      assert.equal(base.contractFingerprint,catalog.contractFingerprint);
      assert.equal(base.executionDigest,catalog.executionDigest);
      assert.equal(base.idempotencyKeyRequired,lifetime==="durable");
      for(const key of ["executed","authorizationChecked","deploymentChecked","adapterChecked","dependenciesChecked","costMeasured","outputValidated","workerChecked","requestEnvelopeChecked"]) assert.equal(base[key],false,key);
      for(const [value,ok] of cases){
        const payload=JSON.stringify(value);
        writeFileSync(file,payload);
        const disk=command([...args,"--input",file]);
        const pipe=command([...args,"--input-stdin"],{input:payload});
        assert.equal(disk.status,ok?0:1,disk.stderr);
        assert.equal(pipe.status,disk.status);
        assert.equal(pipe.stdout,disk.stdout);
        assert.equal(pipe.stderr,disk.stderr);
        if(ok){
          assert.deepEqual(JSON.parse(disk.stdout),{...base,inputValidated:true});
          assert.equal(disk.stderr,"");
          assert.doesNotMatch(disk.stdout,/雪|private-marker/u);
        } else {
          asError(disk,"WIRE.BAD_VALUE");
        }
      }
    }
  } finally {rmSync(dir,{recursive:true,force:true});}
});
