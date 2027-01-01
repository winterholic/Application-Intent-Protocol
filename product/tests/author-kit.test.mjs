// Execute the public author kit against the built product CLI. The kit does
// not replace individual compiler gates or generate its own request semantics.
import assert from "node:assert/strict";
import {test} from "node:test";
import {spawnSync} from "node:child_process";
import {createHash} from "node:crypto";
import {existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync} from "node:fs";
import {tmpdir} from "node:os";
import {join,resolve} from "node:path";

const root=resolve(import.meta.dirname,"../..");
const binary=resolve(process.env.AIP_BIN || resolve(root,process.env.CARGO_TARGET_DIR || "target","debug/aip"));
const tool=join(root,"product/tools/author-kit.mjs");
const app=join(root,"product/examples/calibration-authoring/app.aip");
const cases=join(root,"product/examples/author-kit");
const env=Object.fromEntries(["PATH","HOME","TMPDIR","LANG"].filter(key=>process.env[key]!==undefined).map(key=>[key,process.env[key]]));
const hash=bytes=>createHash("sha256").update(bytes).digest("hex");
const run=(cmd,args,input)=>spawnSync(cmd,args,{cwd:root,env,input,timeout:120_000,maxBuffer:16*1024*1024});
const cli=(args,input)=>run(binary,["service",...args],input);
const kit=(args)=>run(process.execPath,[tool,...args,"--aip",binary]);
function good(result){
  assert.ifError(result.error);
  assert.equal(result.signal,null);
  assert.equal(result.status,0,result.stderr.toString("utf8").slice(0,1000));
  assert.equal(result.stderr.length,0);
  return result.stdout;
}
function indexAt(out){return JSON.parse(readFileSync(join(out,"index.json"),"utf8"));}
function verifyArtifacts(out,index){
  assert.equal(new Set(index.artifacts.map(item=>item.path)).size,index.artifacts.length);
  for(const item of index.artifacts){
    const bytes=readFileSync(join(out,item.path));
    assert.equal(bytes.length,item.bytes,item.path);
    assert.equal(hash(bytes),item.sha256,item.path);
  }
}
for(const wire of ["decimal","safe"]){
  test("author kit produces directly reusable exact compiler assets and request plans ("+wire+")",()=>{
    const dir=mkdtempSync(join(tmpdir(),"aip-author-kit-"));
    try{
      const out=join(dir,"kit"), manifest=join(cases,"cases-"+wire+".json");
      const generated=JSON.parse(good(kit([app,"--out",out,"--wire",wire,"--helpers","aggregate,write,compose","--requests",manifest])));
      const index=indexAt(out);
      assert.deepEqual(index,generated);
      assert.equal(index.version,"aip-author-kit/1");
      assert.equal(index.ok,true);
      assert.equal(index.scope,"local-definition");
      assert.equal(index.idWire,wire==="decimal"?"decimal-string-v13":"safe-number-v13");
      assert.equal(index.source.sha256,hash(readFileSync(app)));
      for(const key of ["executed","authorizationChecked","deploymentChecked","adapterChecked","costMeasured"])assert.equal(index[key],false);
      assert.deepEqual(index.errors,[]);
      assert.equal(index.requests.length,5);
      assert.ok(index.requests.every(item=>item.outcome==="PASS"));
      assert.deepEqual(index.helpers,["aggregate","write","compose"]);
      verifyArtifacts(out,index);
      // Existing canonical command outputs must not be generated anew by JS.
      const common=["--wire",wire];
      for(const [stage,args] of [
        ["check",["check",app]],
        ["catalog",["catalog",app,...common]],
        ["public",["catalog",app,...common,"--public"]],
        ["canonical",["catalog",app,...common,"--canonical"]],
        ["aggregate-requests",["catalog",app,...common,"--aggregate-requests"]],
        ["write-requests",["catalog",app,...common,"--write-requests"]],
      ])assert.deepEqual(readFileSync(join(out,"reports",stage+".json")),good(cli(args)),stage);
      for(const lang of ["ts","python"]){
        for(const [stem,flag] of [["binding",null],["aggregate_requests","--aggregate-requests"],["write_requests","--write-requests"],["compose_requests","--compose-requests"]]){
          const ext=lang==="ts"?".ts":".py", path=join(dir,lang+"-"+stem+ext);
          const args=["gen",app,...common,"--lang",lang,"--out",path,...(flag?[flag,"--binding-import",lang==="ts"?"./binding.ts":"binding"]:[])];
          good(cli(args));
          assert.deepEqual(readFileSync(join(out,lang,stem+ext)),readFileSync(path),stem);
          assert.ok(readFileSync(join(out,lang,stem+ext),"utf8").includes(index.contractFingerprint));
        }
      }
      const requests=JSON.parse(readFileSync(manifest,"utf8")).cases;
      for(const entry of requests){
        const bytes=readFileSync(join(cases,entry.file));
        const member=["operation","extension"].includes(entry.kind);
        const args=["explain-"+entry.kind,app,...common,...(member?["--name",entry.member,"--input-stdin"]:["--request-stdin"]),...(entry.kind==="read"?["--now",entry.now]:[])];
        assert.deepEqual(readFileSync(join(out,"requests",entry.name+".json")),good(cli(args,bytes)),entry.name);
        assert.equal(index.requests.find(item=>item.name===entry.name).inputSha256,hash(bytes));
      }
      assert.match(readFileSync(join(out,"README.md"),"utf8"),/not permission/u);
      const before=readFileSync(join(out,"index.json"));
      const duplicate=kit([app,"--out",out,"--wire",wire]);
      assert.notEqual(duplicate.status,0);
      assert.deepEqual(readFileSync(join(out,"index.json")),before);
    }finally{rmSync(dir,{recursive:true,force:true});}
  });
}

test("author kit preserves valid independent plans after a refused example, without copying input values",()=>{
  const dir=mkdtempSync(join(tmpdir(),"aip-author-kit-partial-"));
  try{
    const out=join(dir,"kit"), manifest=join(dir,"cases.json");
    writeFileSync(join(dir,"bad.json"),'{"read":"PRIVATE-INPUT-MARKER","select":["id"]}');
    writeFileSync(join(dir,"good.json"),'{"read":"Calibration","select":["id"],"limit":1}');
    writeFileSync(manifest,JSON.stringify({version:"aip-author-kit-requests/1",cases:[
      {name:"bad",kind:"read",file:"bad.json",now:"2026-12-31T00:00:00Z"},
      {name:"good",kind:"read",file:"good.json",now:"2026-12-31T00:00:00Z"},
    ]}));
    const result=kit([app,"--out",out,"--requests",manifest]);
    assert.equal(result.status,1);
    assert.equal(result.stderr.length,0);
    const index=indexAt(out);
    assert.equal(index.ok,false);
    assert.equal(index.requests[0].outcome,"FAIL");
    assert.equal(index.requests[1].outcome,"PASS");
    assert.equal(index.errors.length,1);
    assert.equal(index.errors[0].stage,"explain-bad");
    assert.equal(existsSync(join(out,"requests","bad.json")),false);
    assert.equal(index.artifacts.some(item=>item.path==="requests/good.json"),true);
    assert.equal(JSON.stringify(index).includes("PRIVATE-INPUT-MARKER"),false);
    assert.equal(result.stdout.toString("utf8").includes("PRIVATE-INPUT-MARKER"),false);
    verifyArtifacts(out,index);
  }finally{rmSync(dir,{recursive:true,force:true});}
});

test("malformed manifest, options and existing destinations fail before producing a kit",()=>{
  const dir=mkdtempSync(join(tmpdir(),"aip-author-kit-invalid-"));
  try{
    const manifest=join(dir,"cases.json"), out=join(dir,"kit");
    for(const text of [
      '{"version":"aip-author-kit-requests/1","cases":[]}',
      '{"version":"aip-author-kit-requests/1","version":"aip-author-kit-requests/1","cases":[]}',
      '{"version":"aip-author-kit-requests/1","cases":[{"name":"bad","kind":"read","file":"../bad.json","now":"2026-12-31T00:00:00Z"}]}',
    ]){
      writeFileSync(manifest,text);
      assert.notEqual(kit([app,"--out",out,"--requests",manifest]).status,0);
      assert.equal(existsSync(out),false);
    }
    for(const extra of [["--helpers","aggregate,aggregate"],["--helpers","unknown"],["--wire","unknown"],["--out",join(dir,"other")]]){
      assert.notEqual(kit([app,"--out",out,...extra]).status,0);
      assert.equal(existsSync(out),false);
    }
    const invalid=join(dir,"invalid.aip");
    writeFileSync(invalid,"not a valid AIP definition\n");
    const result=kit([invalid,"--out",out]);
    assert.equal(result.status,1);
    const index=indexAt(out);
    assert.equal(index.ok,false);
    assert.ok(index.errors.some(error=>error.stage==="check"));
    assert.equal(index.artifacts.some(item=>item.kind==="generated-binding"),false);
  }finally{rmSync(dir,{recursive:true,force:true});}
});
