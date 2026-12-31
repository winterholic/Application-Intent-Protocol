// Real compiler and pinned language typecheckers for opt-in ordinary creates.
import assert from "node:assert/strict";
import {spawnSync} from "node:child_process";
import {mkdtempSync,readFileSync,rmSync,writeFileSync} from "node:fs";
import {tmpdir} from "node:os";
import {join,resolve} from "node:path";
import {test} from "node:test";
import {source} from "./fixtures/ordinary-write-sidecar-source.mjs";
import {source as upsertSource} from "./fixtures/ordinary-upsert-receipt-source.mjs";
const root=resolve(import.meta.dirname,"../..");
const binary=resolve(process.env.AIP_BIN || resolve(root,process.env.CARGO_TARGET_DIR || "target","debug/aip"));
const baseline=process.env.AIP_BASELINE_BIN;
const tsc=process.env.AIP_TSC || join(root,"product/sdk-toolchain/node_modules/.bin/tsc");
const typeRoots=process.env.AIP_TS_TYPE_ROOTS || join(root,"product/sdk-toolchain/node_modules/@types");
const sdk=process.env.AIP_INSTALLED_TS_SDK || join(root,"product/sdk/index.ts");
const pythonSdk=process.env.AIP_INSTALLED_PY_SDK || join(root,"product/python");
const env=Object.fromEntries(["PATH","HOME","TMPDIR","LANG","UV_OFFLINE"].filter(k=>process.env[k]!==undefined).map(k=>[k,process.env[k]]));
const mypy=process.env.AIP_MYPY ? [process.env.AIP_MYPY] : spawnSync("mypy",["--version"],{env,encoding:"utf8"}).status===0 ? ["mypy"] : ["uv","run","--no-project","--with","mypy==2.4.0","mypy"];
function invoke(program,args,cwd,extra={}){
 const r=spawnSync(program,args,{cwd,env:{...env,...extra},encoding:"utf8",timeout:120000,maxBuffer:8*1024*1024});assert.ifError(r.error);assert.equal(r.signal,null);return r;
}
function ok(r){assert.equal(r.status,0,r.stdout+r.stderr);return r.stdout;}
function gen(dir,app,wire,lang,out,sidecar=false,bin=binary){
 const args=["service","gen",app,"--wire",wire,"--lang",lang,"--out",out];
 if(lang==="ts")args.push("--sdk-import",sdk);
 if(sidecar)args.push("--write-requests","--binding-import",lang==="ts"?"./binding.ts":"binding");
 return JSON.parse(ok(invoke(bin,args,dir)));
}
for(const wire of ["decimal","safe"])test("ordinary write sidecar typed Time/Url and omission ("+wire+")",{timeout:240000},()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-write-sidecar-"));
 try{
  const app=join(dir,"app.aip");writeFileSync(app,source);
  for(const [lang,ext] of [["ts","ts"],["python","py"]]){
   const normal=gen(dir,app,wire,lang,join(dir,"binding."+ext));
   const bytes=readFileSync(join(dir,"binding."+ext));
   const sidecar=gen(dir,app,wire,lang,join(dir,"write."+ext),true);
   assert.equal(sidecar.writeSidecarVersion,"aip-ordinary-write-sidecar/1");assert.equal(sidecar.fingerprint,normal.fingerprint);
   assert.deepEqual(readFileSync(join(dir,"binding."+ext)),bytes);
   gen(dir,app,wire,lang,join(dir,"binding-repeat."+ext));assert.deepEqual(readFileSync(join(dir,"binding-repeat."+ext)),bytes);
   if(baseline){gen(dir,app,wire,lang,join(dir,"binding-baseline."+ext),false,baseline);assert.deepEqual(readFileSync(join(dir,"binding-baseline."+ext)),bytes);}
   const generated=readFileSync(join(dir,"write."+ext),"utf8");assert.doesNotMatch(generated,/"Plain"|"Hidden"/);
   if(lang==="python")ok(invoke("python3",["-c","import ast,sys; ast.parse(open(sys.argv[1]).read(), feature_version=(3,9))",join(dir,"write.py")],dir));
  }
  const tsPrelude=`import {connect} from ${JSON.stringify(sdk)};\nimport {contract} from "./binding.ts";\nimport type {Id} from "./binding.ts";\nimport {createOrdinary} from "./write.ts";\nconst c=connect("http://aip.test",null,contract);\ndeclare const owner:Id<"Editor">;declare const folder:Id<"Folder">;\n`;
  const tsGood=`createOrdinary(c,{create:"Draft",values:{title:"x",owner,occurred:"2026-12-31T03:00:00Z",link:"https://example.test",fallback:null}});\ncreateOrdinary(c,{create:"Draft",values:{title:"x",owner,folder,occurred:"2026-12-31T03:00:00Z",link:"https://example.test",priority:3,memo:null}},{key:"ordinary"});\ncreateOrdinary(c,{create:"Ticket",values:{title:"omitted"}});\ncreateOrdinary(c,{create:"Ticket",values:{title:"explicit",priority:0,memo:null}});\n`;
  const tsBad=[
    'createOrdinary(c,{create:"Draft",values:{owner,occurred:"2026-12-31T03:00:00Z",link:"https://example.test"}});',
    'createOrdinary(c,{create:"Draft",values:{title:"x",owner,link:"https://example.test"}});',
    'createOrdinary(c,{create:"Draft",values:{title:"x",owner,occurred:5,link:"https://example.test"}});',
    'createOrdinary(c,{create:"Draft",values:{title:"x",owner,occurred:"2026-12-31T03:00:00Z",link:3}});',
    'createOrdinary(c,{create:"Draft",values:{title:"x",owner,occurred:"2026-12-31T03:00:00Z",link:"https://example.test",priority:null}});',
    'createOrdinary(c,{create:"Draft",values:{title:"x",owner:folder,occurred:"2026-12-31T03:00:00Z",link:"https://example.test"}});',
    'createOrdinary(c,{create:"Draft",values:{title:"x",owner,occurred:"2026-12-31T03:00:00Z",link:"https://example.test",bogus:true}});',
    'createOrdinary(c,{create:"Plain",values:{label:"x"}});',
    'createOrdinary(c,{create:"Ticket",values:{priority:3}});',
    'createOrdinary(c,{create:"Ticket",values:{title:"x",priority:null}});',
    'createOrdinary(c,{create:"Ticket",values:{title:"x",priority:"3"}});'
  ];
  writeFileSync(join(dir,"ok.ts"),tsPrelude+tsGood);
  writeFileSync(join(dir,"bad.ts"),tsPrelude+tsBad.join("\n")+"\n");
  const args=["--noEmit","--strict","--target","esnext","--module","nodenext","--moduleResolution","nodenext","--allowImportingTsExtensions","--skipLibCheck","--pretty","false","--typeRoots",typeRoots];
  ok(invoke(tsc,[...args,"ok.ts"],dir));
  writeFileSync(join(dir,"base-omission.ts"),tsPrelude+'c.bundle({atomic:[{create:"Ticket",values:{title:"omitted"}}]});\n');
  const baseOmit=invoke(tsc,[...args,"base-omission.ts"],dir);assert.notEqual(baseOmit.status,0);assert.match(baseOmit.stdout,/priority/);
  const tsNegative=invoke(tsc,[...args,"bad.ts"],dir);assert.notEqual(tsNegative.status,0);
  const lines=[...tsNegative.stdout.matchAll(/^bad\.ts\((\d+),\d+\): error TS\d+:/gm)].map(m=>Number(m[1]));
  assert.deepEqual([...new Set(lines)].sort((a,b)=>a-b),tsBad.map((_,i)=>tsPrelude.split("\n").length+i),tsNegative.stdout);
  const pyPrelude=`from aip_sdk import Client\nfrom binding import EditorId, FolderId\nfrom write import create_ordinary\ndef probe(c: Client, owner: EditorId, folder: FolderId) -> None:\n`;
  const pyGood=[
    'create_ordinary(c,{"create":"Draft","values":{"title":"x","owner":owner,"occurred":"2026-12-31T03:00:00Z","link":"https://example.test","fallback":None}})',
    'create_ordinary(c,{"create":"Draft","values":{"title":"x","owner":owner,"folder":folder,"occurred":"2026-12-31T03:00:00Z","link":"https://example.test","priority":3,"memo":None}},key="ordinary")',
    'create_ordinary(c,{"create":"Ticket","values":{"title":"omitted"}})',
    'create_ordinary(c,{"create":"Ticket","values":{"title":"explicit","priority":0,"memo":None}})'
  ];
  const pyBad=[
    'create_ordinary(c,{"create":"Draft","values":{"owner":owner,"occurred":"2026-12-31T03:00:00Z","link":"https://example.test"}})',
    'create_ordinary(c,{"create":"Draft","values":{"title":"x","owner":owner,"link":"https://example.test"}})',
    'create_ordinary(c,{"create":"Draft","values":{"title":"x","owner":owner,"occurred":5,"link":"https://example.test"}})',
    'create_ordinary(c,{"create":"Draft","values":{"title":"x","owner":owner,"occurred":"2026-12-31T03:00:00Z","link":3}})',
    'create_ordinary(c,{"create":"Draft","values":{"title":"x","owner":owner,"occurred":"2026-12-31T03:00:00Z","link":"https://example.test","priority":None}})',
    'create_ordinary(c,{"create":"Draft","values":{"title":"x","owner":folder,"occurred":"2026-12-31T03:00:00Z","link":"https://example.test"}})',
    'create_ordinary(c,{"create":"Draft","values":{"title":"x","owner":owner,"occurred":"2026-12-31T03:00:00Z","link":"https://example.test","bogus":True}})',
    'create_ordinary(c,{"create":"Plain","values":{"label":"x"}})',
    'create_ordinary(c,{"create":"Ticket","values":{"priority":3}})',
    'create_ordinary(c,{"create":"Ticket","values":{"title":"x","priority":None}})',
    'create_ordinary(c,{"create":"Ticket","values":{"title":"x","priority":"3"}})'
  ];
  writeFileSync(join(dir,"ok.py"),pyPrelude+pyGood.map(x=>"    "+x).join("\n")+"\n");
  writeFileSync(join(dir,"bad.py"),pyPrelude+pyBad.map(x=>"    "+x).join("\n")+"\n");
  const pyargs=[...mypy.slice(1),"--strict","--follow-imports=silent","--no-incremental","--cache-dir",join(dir,"mypy-cache")];
  const pyenv={MYPYPATH:pythonSdk};
  ok(invoke(mypy[0],[...pyargs,"binding.py","write.py","ok.py"],dir,pyenv));
  writeFileSync(join(dir,"base_omission.py"),'from aip_sdk import Client\nfrom binding import create_ticket\ndef probe(c: Client) -> None:\n    create_ticket(c,{"title":"omitted"})\n');
  const pyBaseOmit=invoke(mypy[0],[...pyargs,"base_omission.py"],dir,pyenv);assert.equal(pyBaseOmit.status,1);assert.match(pyBaseOmit.stdout,/priority/);
  const pyNegative=invoke(mypy[0],[...pyargs,"bad.py"],dir,pyenv);assert.equal(pyNegative.status,1,pyNegative.stdout+pyNegative.stderr);
  const pyLines=[...pyNegative.stdout.matchAll(/^bad\.py:(\d+): error:/gm)].map(m=>Number(m[1]));
  assert.deepEqual([...new Set(pyLines)].sort((a,b)=>a-b),pyBad.map((_,i)=>pyPrelude.split("\n").length+i),pyNegative.stdout);
 }finally{rmSync(dir,{recursive:true,force:true});}
});
test("ordinary write sidecar explicit flags, empty definitions and mismatched pairing",{timeout:120000},()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-write-sidecar-pair-"));
 try{
  const app=join(dir,"app.aip");writeFileSync(app,source);
  const empty=join(dir,"empty.aip");writeFileSync(empty,"actor principal\nresource Item { fields { id: Id } rows read when true }\n");
  for(const flags of [
   ["--write-requests"],["--binding-import","./binding.ts"],
   ["--write-requests","--binding-import","./binding.ts","--read-only"],
   ["--write-requests","--aggregate-requests","--binding-import","./binding.ts"]
  ]){const r=invoke(binary,["service","gen",app,"--out",join(dir,"invalid.ts"),...flags],dir);assert.equal(r.status,2,r.stderr);}
  const invalid=invoke(binary,["service","gen",app,"--out",join(dir,"bad.py"),"--lang","python","--write-requests","--binding-import","./binding.py"],dir);
  assert.equal(invalid.status,1);assert.equal(JSON.parse(invalid.stderr).code,"BAD_SDK_IMPORT");
  for(const [lang,ext] of [["ts","ts"],["python","py"]]){
   gen(dir,empty,"decimal",lang,join(dir,"binding."+ext));gen(dir,empty,"decimal",lang,join(dir,"write."+ext),true);
   assert.doesNotMatch(readFileSync(join(dir,"write."+ext),"utf8"),/OrdinaryCreateRequest|createOrdinary|create_ordinary/);
   const program=lang==="ts"?["node",["--input-type=module","-e","await import('./write.ts')"]]:["python3",["-c","import write"]];
   const pyenv=lang==="python"?{PYTHONPATH:pythonSdk,PYTHONDONTWRITEBYTECODE:"1"}:{};
   ok(invoke(program[0],program[1],dir,pyenv));
   gen(dir,empty,"safe",lang,join(dir,"binding."+ext));
   const mismatch=invoke(program[0],program[1],dir,pyenv);assert.notEqual(mismatch.status,0);assert.match(mismatch.stderr,/Write sidecar and binding fingerprint differ/);
  }
 }finally{rmSync(dir,{recursive:true,force:true});}
});

// The actual local write catalog describes exactly the already-supported
// sidecar request shape, not default binding or runtime admission.
for(const wire of ["decimal","safe"])test(`ordinary write catalog discovers shared sidecar shape (${wire})`,{timeout:120000},()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-write-request-catalog-"));
 try{
  const app=join(dir,"app.aip");writeFileSync(app,source+`
resource OptionalOnly { fields { id: Id; label: Text; memo: Text? default database } rows read when true expose create { allow actor != null; fields label,memo } }
resource UnexposedTime { fields { id: Id; label: Text; occurred: Time? } rows read when true expose create { allow actor != null; fields label } }
`);
  const command=(args,bin=binary)=>invoke(bin,["service",...args],dir);
  const catalog=(args=[])=>JSON.parse(ok(command(["catalog",app,"--wire",wire,...args])));
  const ordinary=catalog();const projected=catalog(["--write-requests"]);
  assert.equal(projected.catalogVersion,"aip-ordinary-write-requests/1");assert.equal(projected.sidecarVersion,"aip-ordinary-write-sidecar/1");
  assert.equal(projected.scope,"local-definition");assert.equal(projected.availabilityScope,"declared-only");
  for(const key of ["executed","authorizationChecked","deploymentChecked","adapterChecked"])assert.equal(projected[key],false);
  assert.equal(projected.executionDigest,ordinary.executionDigest);assert.equal(projected.contractFingerprint,ordinary.contractFingerprint);assert.equal(projected.idWire,ordinary.idWire);
  assert.deepEqual(Object.keys(projected.writeRequests),["Draft","Ticket"]);
  const {Draft,Ticket}=projected.writeRequests;
  assert.deepEqual(Object.keys(Draft.fields),["fallback","folder","link","memo","occurred","owner","priority","title"]);
  assert.deepEqual(Object.keys(Ticket.fields),["memo","priority","title"]);
  const expected=(kind,json,nullable,required,databaseDefault)=>({kind,json,nullable,required,databaseDefault});
  const select=field=>Object.fromEntries(["kind","json","nullable","required","databaseDefault"].map(k=>[k,field[k]]));
  assert.deepEqual(select(Ticket.fields.title),expected("Text","string",false,true,false));
  assert.deepEqual(select(Ticket.fields.priority),expected("Int","integer",false,false,true));
  assert.deepEqual(Ticket.fields.priority.range,[0,5]);
  assert.deepEqual(select(Ticket.fields.memo),expected("Text","string",true,false,true));
  assert.deepEqual(select(Draft.fields.fallback),expected("Url","string",true,false,false));
  assert.deepEqual(select(Draft.fields.link),expected("Url","string",false,true,false));assert.equal(Draft.fields.link.format,"url");
  assert.deepEqual(select(Draft.fields.occurred),expected("Time","string",false,true,false));assert.equal(Draft.fields.occurred.format,"rfc3339");
  assert.deepEqual(Draft.fields.title.range,[1,30]);
  assert.equal(Draft.fields.owner.resource,"Editor");assert.equal(Draft.fields.owner.identity,"integer");assert.equal(Draft.fields.owner.json,wire==="decimal"?"string":"integer");
  assert.equal(Draft.fields.folder.resource,"Folder");assert.equal(Draft.fields.folder.identity,"uuid");assert.equal(Draft.fields.folder.json,"string");
  assert.equal(Ticket.idOutput.resource,"Ticket");assert.equal(Ticket.idOutput.json,wire==="decimal"?"string":"integer");
  assert.equal(ordinary.createContractDescriptors.Draft.fields.occurred.tsType,"never");assert.ok(!ordinary.createContractDescriptors.Ticket.optional.includes("priority"));
  for(const name of ["Plain","Hidden","OptionalOnly","UnexposedTime","allow","sourceAccess","implementation","defaultValue"])assert.ok(!JSON.stringify(projected).includes(`"${name}"`),name);
  // Derive the required request fields from local discovery, then separately
  // exercise the existing structural planner. Its constraintsChecked:false
  // report is not proof of DB requiredness, default materialization or policy.
  const examples={title:"Reference",owner:wire==="decimal"?"1":1,occurred:"2026-12-31T03:00:00Z",link:"https://example.test/reference"};
  const values=resource=>Object.fromEntries(Object.entries(resource.fields).filter(([,d])=>d.required).map(([name])=>{assert.ok(Object.hasOwn(examples,name));return [name,examples[name]];}));
  const plan=(resource,body,code)=>{
   const request=join(dir,"request.json");writeFileSync(request,JSON.stringify({atomic:[{create:resource,values:body}]}));
   const result=command(["explain-write",app,"--wire",wire,"--request",request]);
   if(code){assert.equal(result.status,1,result.stderr);assert.equal(JSON.parse(result.stderr).code,code);return;}
   const check=JSON.parse(ok(result));assert.equal(check.structuralPreflightPassed,true);assert.equal(check.executed,false);assert.equal(check.constraintsChecked,false);assert.equal(check.contractFingerprint,projected.contractFingerprint);
  };
  const ticket=values(Ticket),draft=values(Draft);assert.deepEqual(Object.keys(ticket),["title"]);assert.deepEqual(Object.keys(draft),["link","occurred","owner","title"]);
  plan("Ticket",ticket);plan("Ticket",{...ticket,priority:0,memo:null});plan("Draft",draft);plan("Draft",{...draft,fallback:null});
  plan("Ticket",{...ticket,priority:null},"WIRE.BAD_VALUE");plan("Ticket",{...ticket,priority:6},"WIRE.BAD_VALUE");plan("Draft",{...draft,occurred:"not-time"},"WIRE.BAD_VALUE");
  // Default, public, canonical and existing aggregate-request catalogs remain
  // independent selections and are byte-identical to the prior real CLI.
  for(const flag of [[],["--public"],["--canonical"],["--aggregate-requests"]]){
   const args=["catalog",app,"--wire",wire,...flag];const previous=command(args);const report=JSON.parse(ok(previous));assert.equal(report.writeRequests,undefined);
   if(baseline){const old=command(args,baseline);assert.equal(old.status,previous.status);assert.equal(old.stdout,previous.stdout);assert.equal(old.stderr,previous.stderr);}
   if(flag.length){const conflict=command([...args,"--write-requests"]);assert.equal(conflict.status,2);assert.equal(conflict.stdout,"");}
  }
  const empty=join(dir,"empty.aip");writeFileSync(empty,"actor principal\nresource Sample { fields { id: Id } rows read when true }\n");
  assert.deepEqual(JSON.parse(ok(command(["catalog",empty,"--write-requests","--wire",wire]))).writeRequests,{});
  // Existing unsupported resource types still reject in the definition
  // compiler; no catalog option widens that grammar or sidecar eligibility.
  const invalid=join(dir,"unsupported.aip");writeFileSync(invalid,source.replace("title: Text(1..30)","title: Float"));
  for(const args of [["catalog",invalid,"--write-requests","--wire",wire],["gen",invalid,"--write-requests","--binding-import","./binding.js","--out",join(dir,"invalid.ts"),"--wire",wire]]){
    const rejected=command(args);assert.equal(rejected.status,1,rejected.stdout);assert.equal(JSON.parse(rejected.stderr).code,"DEF.INVALID_DEFINITION");
  }
 }finally{rmSync(dir,{recursive:true,force:true});}
});

for(const wire of ["decimal","safe"])test("ordinary Python create validates declared receipt identity before settlement ("+wire+")",{timeout:120000},()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-write-identity-"));
 try{
  const app=join(dir,"app.aip");writeFileSync(app,source+`\nresource Publication { fields { id: Uuid; title: Text; occurred: Time } rows read when true expose create { allow actor != null; fields title,occurred } }\nresource FolderLink { fields { owner: Editor; folder: Folder; occurred: Time } unique owner,folder expose create { allow actor != null; fields owner,folder,occurred } }\n`);
  gen(dir,app,wire,"python",join(dir,"binding.py"));gen(dir,app,wire,"python",join(dir,"write.py"),true);
  const probe=`import json
from aip_sdk import AipError, WriteUnsettled, connect
from binding import CONTRACT_FINGERPRINT
from write import create_ordinary
integer = ${wire==="decimal"?'"7"':'7'}
wrong = ${wire==="decimal"?'7':'"7"'}
uid = "12345678-1234-1234-1234-123456789abc"
values = {"Ticket":{"title":"Example"},"Publication":{"title":"Example","occurred":"2026-12-31T03:00:00Z"},"FolderLink":{"owner":integer,"folder":uid,"occurred":"2026-12-31T03:00:00Z"}}
for resource, invalid, valid in [("Ticket",wrong,integer),("Ticket",None,integer),("Publication",wrong,uid),("Publication",None,uid),("FolderLink",integer,None)]:
    calls = []
    reply_id = invalid
    def transport(url, headers, body, timeout):
        if url.endswith("/session"):
            return json.dumps({"ok":True,"principal":{"actorId":"1"},"remainingMs":60000})
        request = json.loads(body)
        calls.append((url.rsplit("/",1)[-1],request))
        return json.dumps({"ok":True,"contractFingerprint":CONTRACT_FINGERPRINT,"applied":[],"created":[{"resource":resource,"id":reply_id}],"tags":[resource]})
    client = connect("http://aip.test","fixture",CONTRACT_FINGERPRINT,transport=transport)
    request={"create":resource,"values":values[resource]}
    atomic={"atomic":[request]}
    key="receipt-identity"
    try:
        create_ordinary(client,request,key=key)
        raise AssertionError("malformed typed create settled")
    except WriteUnsettled as failure:
        assert failure.key==key and client.pending()==[key]
    assert len(calls)==3 and all(body=={"request":atomic,"key":key} for _,body in calls)
    try:
        client.status(atomic,key)
        raise AssertionError("malformed status accepted")
    except AipError as failure:
        assert failure.code=="CLIENT.PROTOCOL_ERROR" and client.pending()==[key]
    assert calls[-1]==("status",{"request":atomic,"key":key})
    assert client.retry_pending()==[] and client.pending()==[key]
    reply_id=valid
    assert client.status(atomic,key)["created"][0]["id"]==valid and client.pending()==[key]
    replay=client.retry_pending()
    assert len(replay)==1 and replay[0]["key"]==key and replay[0]["recovered"] is True and replay[0]["created"][0]["id"]==valid
    assert client.pending()==[] and all(body=={"request":atomic,"key":key} for _,body in calls)
    # Frozen public/dynamic create still uses its historical shape-only receipt contract.
    reply_id=invalid
    assert client.create(resource,values[resource],key="dynamic",retries=0)["ok"] is True and client.pending()==[]
`;
  writeFileSync(join(dir,"receipt.py"),probe);
  ok(invoke("python3",["receipt.py"],dir,{PYTHONPATH:pythonSdk}));
  const checked=`from typing import Literal\nfrom write import OrdinaryCreateResult\ndef validate(reply: OrdinaryCreateResult) -> None:\n    if reply["ok"]:\n        for row in reply["created"]:\n            if row["resource"] == "FolderLink":\n                empty: None = row["id"]\n`;
  writeFileSync(join(dir,"identity_type.py"),checked);
  ok(invoke(mypy[0],[...mypy.slice(1),"--strict","--follow-imports=silent","--no-incremental","--cache-dir",join(dir,"mypy-cache"),"binding.py","write.py","identity_type.py"],dir,{MYPYPATH:pythonSdk}));
 }finally{rmSync(dir,{recursive:true,force:true});}
});

for(const wire of ["decimal","safe"])test("ordinary Python upsert sidecar keeps declared receipt until settlement ("+wire+")",{timeout:120000},()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-upsert-receipt-"));
 try{
  const app=join(dir,"app.aip");writeFileSync(app,upsertSource);
  gen(dir,app,wire,"python",join(dir,"binding.py"));
  const normal=readFileSync(join(dir,"binding.py"));
  gen(dir,app,wire,"python",join(dir,"write.py"),true);
  assert.deepEqual(readFileSync(join(dir,"binding.py")),normal);
  if(baseline){gen(dir,app,wire,"python",join(dir,"old.py"),false,baseline);assert.deepEqual(readFileSync(join(dir,"old.py")),normal);}
  const typed=`from aip_sdk import Client
from binding import KeeperId, InventoryBinId, ArchiveBinId
from write import upsert_inventory_bin, upsert_archive_bin
def check(client: Client, keeper: KeeperId) -> None:
    numeric = upsert_inventory_bin(client, {"keeper": keeper, "code": "stored", "quantity": 3}, {"input": {"delta": 2}})
    textual = upsert_archive_bin(client, {"keeper": keeper, "code": "stored", "quantity": 3}, {"input": {"delta": 2}})
    if numeric["ok"]: result_id: InventoryBinId = numeric["id"]
    if textual["ok"]: archive_id: ArchiveBinId = textual["id"]
`;
  writeFileSync(join(dir,"typed.py"),typed);
  ok(invoke(mypy[0],[...mypy.slice(1),"--strict","--follow-imports=silent","--no-incremental","--cache-dir",join(dir,"mypy-cache"),"binding.py","write.py","typed.py"],dir,{MYPYPATH:pythonSdk}));
  let probe=`import json
from aip_sdk import AipError, WriteUnsettled, connect
from binding import CONTRACT_FINGERPRINT, upsert_inventory_bin as old_inventory, upsert_archive_bin as old_archive
from write import upsert_inventory_bin, upsert_archive_bin
integer = ${wire==="decimal"?'"7"':'7'}
wrong = ${wire==="decimal"?'7':'"7"'}
uid = "12345678-1234-1234-1234-123456789abc"
values = {"keeper":integer,"code":"stored","quantity":3}
update = {"input":{"delta":2}}
for resource, helper, old, valid, invalids in [("InventoryBin",upsert_inventory_bin,old_inventory,integer,[wrong,uid]),("ArchiveBin",upsert_archive_bin,old_archive,uid,[wrong,integer])]:
    request={"upsert":resource,"values":values,"update":update}
    for outcome in ("created","updated"):
        def receipt(top, nested):
            reply={"ok":True,"contractFingerprint":CONTRACT_FINGERPRINT,"outcome":outcome,"id":top,"tags":[resource]}
            reply.update({"created":nested} if outcome=="created" else {"changed":[nested],"unchanged":[]})
            return reply
        for bad in invalids:
            calls=[]
            reply=receipt(bad,bad)
            def transport(url, headers, body, timeout):
                if url.endswith("/session"):
                    return json.dumps({"ok":True,"principal":{"actorId":"1"},"remainingMs":60000})
                calls.append((url.rsplit("/",1)[-1],json.loads(body)))
                return json.dumps(reply)
            client=connect("http://aip.test","fixture",CONTRACT_FINGERPRINT,transport=transport)
            key="ordinary-upsert-receipt"
            try:
                helper(client,values,update,key=key)
                raise AssertionError("malformed typed upsert settled")
            except WriteUnsettled as failure:
                assert failure.key==key and client.pending()==[key]
            try:
                client.status(request,key)
                raise AssertionError("malformed status accepted")
            except AipError as failure:
                assert failure.code=="CLIENT.PROTOCOL_ERROR" and client.pending()==[key]
            assert client.retry_pending()==[] and client.pending()==[key]
            reply=receipt(valid,valid)
            assert client.status(request,key)["id"]==valid and client.pending()==[key]
            assert len(client.retry_pending())==1 and client.pending()==[]
            assert all(body=={"request":request,"key":key} for _,body in calls)
            # The default generated and public dynamic paths retain shape-only acceptance.
            reply=receipt(bad,bad)
            assert old(client,values,update,key="frozen")["ok"] and client.pending()==[]
            assert client.upsert(resource,values,update,key="dynamic")["ok"] and client.pending()==[]
        # A mismatched nested ID may compare equal by string representation in updated receipts.
        if resource=="InventoryBin" and outcome=="updated":
            reply=receipt(valid,wrong)
            try:
                helper(client,values,update,key="nested")
                raise AssertionError("wrong nested ID settled")
            except WriteUnsettled:
                assert client.pending()==["nested"]
            reply=receipt(valid,valid)
            assert helper(client,values,update,key="nested")["recovered"] and client.pending()==[]
`;
  writeFileSync(join(dir,"receipt.py"),probe);
  ok(invoke("python3",["receipt.py"],dir,{PYTHONPATH:pythonSdk}));
 }finally{rmSync(dir,{recursive:true,force:true});}
});
