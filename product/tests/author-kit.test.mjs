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

function expectedRepairRecord(stage,kind,item){
  const row={stage,kind,code:item.code};
  if(item.located!==false && Number.isSafeInteger(item.line) && item.line>0 && Number.isSafeInteger(item.column) && item.column>0){
    row.line=item.line; row.column=item.column;
  }
  return row;
}
function verifyRegistryGuide(guide){
  const codes=[...new Set(guide.records.map(row=>row.code))].sort();
  assert.deepEqual(guide.entries.map(entry=>entry.code),codes);
  for(const item of guide.entries){
    const direct=run(binary,["explain-code",item.code,"--json"]);
    let entry;
    if(direct.status===0 && direct.stderr.length===0)entry=JSON.parse(direct.stdout);
    if(entry && !Array.isArray(entry) && entry.code===item.code && !Object.hasOwn(entry,"renamedFrom") &&
       ["def","wire","client","operator"].includes(entry.area) && typeof entry.explain==="string" && typeof entry.fix==="string"){
      const guidance={code:entry.code,area:entry.area,explain:entry.explain,fix:entry.fix};
      for(const field of ["kind","title","class","retry"])if(typeof entry[field]==="string")guidance[field]=entry[field];
      assert.deepEqual(item,{code:item.code,status:"registered",guidance});
    }else assert.deepEqual(item,{code:item.code,status:"unavailable"});
  }
  assert.equal(guide.complete,!guide.truncated && !guide.malformed && guide.entries.every(entry=>entry.status==="registered"));
}
for(const wire of ["decimal","safe"]){
  test("explicit repair guide preserves exact individual failures and static registry guidance ("+wire+")",()=>{
    const dir=mkdtempSync(join(tmpdir(),"aip-author-repair-"));
    try{
      const invalid=join(dir,"invalid.aip"), bad=join(dir,"bad.json"), goodInput=join(dir,"good.json"), manifest=join(dir,"cases.json");
      const marker="PRIVATE_REPAIR_SOURCE_MARKER";
      writeFileSync(invalid,"resource Probe { fields { id: "+marker+" } }\n");
      const direct=cli(["check",invalid]);
      assert.notEqual(direct.status,0);
      const refusal=JSON.parse(direct.stderr);
      assert.equal(refusal.code,"DEF.INVALID_DEFINITION");
      assert.ok(refusal.diagnostics.length>0);
      const rejected=join(dir,"rejected");
      const result=kit([invalid,"--out",rejected,"--wire",wire,"--repair-guide"]);
      assert.equal(result.status,1);
      const rejectedIndex=indexAt(rejected);
      assert.equal(rejectedIndex.ok,false);
      assert.equal(rejectedIndex.requests.length,0);
      const guide=JSON.parse(readFileSync(join(rejected,"repair-guide.json")));
      assert.equal(guide.version,"aip-author-kit-repair-guide/1");
      assert.equal(guide.scope,"local-definition");
      assert.equal(guide.truncated,false);
      assert.equal(guide.malformed,false);
      assert.equal(guide.registryGuidanceOnly,true);
      for(const key of ["executed","authorizationChecked","deploymentChecked","adapterChecked"])assert.equal(guide[key],false);
      assert.deepEqual(guide.records,[{stage:"check",kind:"refusal",code:refusal.code},
        ...refusal.diagnostics.map(item=>expectedRepairRecord("check","definition-error",item))]);
      assert.ok(guide.entries.some(entry=>entry.status==="registered" && entry.code!==refusal.code));
      verifyRegistryGuide(guide);
      assert.equal(rejectedIndex.repairGuide.complete,guide.complete);
      assert.equal(JSON.stringify(guide).includes(marker),false);
      verifyArtifacts(rejected,rejectedIndex);

      const requestMarker="PRIVATE-REPAIR-REQUEST-MARKER";
      writeFileSync(bad,JSON.stringify({read:requestMarker,select:["id"]}));
      writeFileSync(goodInput,JSON.stringify({read:"Calibration",select:["id"],limit:1}));
      const now="2026-12-31T00:00:00Z";
      writeFileSync(manifest,JSON.stringify({version:"aip-author-kit-requests/1",cases:[
        {name:"bad-one",kind:"read",file:"bad.json",now},
        {name:"good",kind:"read",file:"good.json",now},
        {name:"bad-two",kind:"read",file:"bad.json",now},
      ]}));
      const common=[app,"--wire",wire,"--requests",manifest];
      const oldOut=join(dir,"old"), newOut=join(dir,"new");
      const oldResult=kit([...common,"--out",oldOut]);
      const newResult=kit([...common,"--out",newOut,"--repair-guide"]);
      assert.equal(oldResult.status,1);
      assert.equal(newResult.status,1);
      const oldIndex=indexAt(oldOut), newIndex=indexAt(newOut);
      assert.equal(oldIndex.repairGuide,undefined);
      assert.equal(existsSync(join(oldOut,"repair-guide.json")),false);
      assert.deepEqual(newIndex.requests,oldIndex.requests);
      assert.deepEqual(newIndex.errors,oldIndex.errors);
      assert.deepEqual(newIndex.requests.map(row=>row.outcome),["FAIL","PASS","FAIL"]);
      for(const path of ["reports/check.json","reports/catalog.json","reports/public.json","reports/canonical.json","ts/binding.ts","python/binding.py","requests/good.json"]){
        assert.deepEqual(readFileSync(join(oldOut,path)),readFileSync(join(newOut,path)),path);
      }
      const requestFailure=cli(["explain-read",app,"--wire",wire,"--request-stdin","--now",now],readFileSync(bad));
      assert.notEqual(requestFailure.status,0);
      const requestCode=JSON.parse(requestFailure.stderr).code;
      const checked=JSON.parse(good(cli(["check",app])));
      const partial=JSON.parse(readFileSync(join(newOut,"repair-guide.json")));
      assert.deepEqual(partial.records,[
        ...checked.advisories.map(item=>expectedRepairRecord("check","advisory",item)),
        {stage:"explain-bad-one",kind:"refusal",code:requestCode},
        {stage:"explain-bad-two",kind:"refusal",code:requestCode},
      ]);
      assert.equal(partial.entries.filter(item=>item.code===requestCode).length,1);
      assert.equal(JSON.stringify(partial).includes(requestMarker),false);
      verifyRegistryGuide(partial);
      verifyArtifacts(newOut,newIndex);
      const duplicate=join(dir,"duplicate");
      assert.notEqual(kit([app,"--out",duplicate,"--repair-guide","--repair-guide"]).status,0);
      assert.equal(existsSync(duplicate),false);
    }finally{rmSync(dir,{recursive:true,force:true});}
  });
}

test("repair guide bounds and refuses unknown or renamed registry guidance (synthetic compiler boundary)",()=>{
  const dir=mkdtempSync(join(tmpdir(),"aip-repair-boundary-"));
  try{
    // This deliberately untrusted fixture checks wrapper behavior only. Real
    // compiler/registry evidence is the independent both-wire cases above.
    const fixture=join(dir,"fixture-cli"), out=join(dir,"kit");
    writeFileSync(fixture,`#!/usr/bin/env node
const marker="PRIVATE-BOUNDARY-MARKER";
if(process.argv[2]==="service"){
  console.error(JSON.stringify({ok:false,code:"DEF.INVALID_DEFINITION",diagnostics:Array.from({length:300},(_,i)=>({code:"DEF.A"+String(i%40).padStart(2,"0"),line:i+1,column:2,located:true,message:marker,help:marker,scope:marker}))}));
  process.exitCode=1;
}else{
  console.log(JSON.stringify({code:"DEF.OTHER",renamedFrom:process.argv[3],area:"def",explain:marker,fix:marker}));
}
`,{mode:0o700});
    const result=run(process.execPath,[tool,app,"--out",out,"--repair-guide","--aip",fixture]);
    assert.equal(result.status,1);
    const index=indexAt(out), guide=JSON.parse(readFileSync(join(out,"repair-guide.json")));
    assert.equal(index.ok,false);
    assert.equal(guide.complete,false);
    assert.equal(guide.truncated,true);
    assert.equal(guide.records.length,256);
    assert.equal(guide.entries.length,32);
    assert.ok(guide.entries.every(entry=>entry.status==="unavailable" && !Object.hasOwn(entry,"guidance")));
    assert.equal(JSON.stringify(guide).includes("PRIVATE-BOUNDARY-MARKER"),false);
    verifyArtifacts(out,index);
  }finally{rmSync(dir,{recursive:true,force:true});}
});

test("successful author kit keeps ordinary success separate from optional registry coverage",()=>{
  const dir=mkdtempSync(join(tmpdir(),"aip-repair-success-"));
  try{
    const out=join(dir,"kit");
    const index=JSON.parse(good(kit([app,"--out",out,"--repair-guide"])));
    assert.equal(index.ok,true);
    assert.deepEqual(index.errors,[]);
    const guide=JSON.parse(readFileSync(join(out,"repair-guide.json")));
    const direct=JSON.parse(good(cli(["check",app])));
    assert.deepEqual(guide.records,direct.advisories.map(item=>expectedRepairRecord("check","advisory",item)));
    verifyRegistryGuide(guide);
    assert.equal(index.repairGuide.complete,guide.complete);
    verifyArtifacts(out,index);
  }finally{rmSync(dir,{recursive:true,force:true});}
});

test("repair guide marks malformed expected compiler channels incomplete without dropping valid codes",()=>{
  const dir=mkdtempSync(join(tmpdir(),"aip-repair-malformed-"));
  try{
    const marker="PRIVATE-MALFORMED-DIAGNOSTIC";
    const valid={code:"DEF.GOOD",located:true,line:3,column:4,message:marker};
    const invalidPosition={code:"DEF.POSITION",located:true,line:-7,column:4,message:marker};
    for(const [n,diagnostics] of [undefined,{},[],[null,{code:marker.toLowerCase(),message:marker},valid,invalidPosition]].entries()){
      const fixture=join(dir,"fixture-"+n),out=join(dir,"kit-"+n);
      const refusal={ok:false,code:"DEF.INVALID_DEFINITION",diagnostics,message:marker};
      writeFileSync(fixture,`#!/usr/bin/env node
if(process.argv[2]==="service"){
  console.error(JSON.stringify(${JSON.stringify(refusal)}));process.exitCode=1;
}else{
  console.log(JSON.stringify({code:process.argv[3],area:"def",explain:"static",fix:"static"}));
}
`,{mode:0o700});
      const result=run(process.execPath,[tool,app,"--out",out,"--repair-guide","--aip",fixture]);
      assert.equal(result.status,1);
      const index=indexAt(out), guide=JSON.parse(readFileSync(join(out,"repair-guide.json")));
      assert.equal(index.ok,false);
      assert.equal(guide.complete,false);
      assert.equal(guide.truncated,false);
      assert.equal(guide.malformed,true);
      assert.ok(guide.entries.every(entry=>entry.status==="registered"));
      assert.equal(JSON.stringify(guide).includes(marker),false);
      assert.deepEqual(guide.records,n===3?[
        {stage:"check",kind:"refusal",code:"DEF.INVALID_DEFINITION"},
        {stage:"check",kind:"definition-error",code:"DEF.GOOD",line:3,column:4},
        {stage:"check",kind:"definition-error",code:"DEF.POSITION"},
      ]:[{stage:"check",kind:"refusal",code:"DEF.INVALID_DEFINITION"}]);
      verifyArtifacts(out,index);
    }
    // A successful check always supplies an advisories array. This wrapper
    // alters only that one response while forwarding every other command to
    // the actual compiler, to check guide completeness independently of kit success.
    const fixture=join(dir,"malformed-advisory-cli"),out=join(dir,"advisory-kit");
    writeFileSync(fixture,`#!/usr/bin/env node
const {spawnSync}=require("node:child_process");
const {readFileSync}=require("node:fs");
const args=process.argv.slice(2);
const out=spawnSync(${JSON.stringify(binary)},args,{input:readFileSync(0),maxBuffer:16*1024*1024});
if(out.status===0 && args[0]==="service" && args[1]==="check"){
  const report=JSON.parse(out.stdout); report.advisories=[null,{code:"not-a-code",message:${JSON.stringify(marker)}}];
  process.stdout.write(JSON.stringify(report)+"\\n");
}else process.stdout.write(out.stdout);
process.stderr.write(out.stderr);
process.exitCode=out.status??1;
`,{mode:0o700});
    const result=run(process.execPath,[tool,app,"--out",out,"--repair-guide","--aip",fixture]);
    const index=JSON.parse(good(result)), guide=JSON.parse(readFileSync(join(out,"repair-guide.json")));
    assert.equal(index.ok,true);
    assert.deepEqual(index.errors,[]);
    assert.equal(guide.complete,false);
    assert.equal(guide.malformed,true);
    assert.equal(guide.truncated,false);
    assert.deepEqual(guide.records,[]);
    assert.deepEqual(guide.entries,[]);
    assert.equal(JSON.stringify(guide).includes(marker),false);
    verifyArtifacts(out,index);
  }finally{rmSync(dir,{recursive:true,force:true});}
});
