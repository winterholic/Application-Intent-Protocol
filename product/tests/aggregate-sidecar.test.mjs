// Real compiler sidecar plus actual pinned language typecheckers; DB-free.
import assert from "node:assert/strict";
import {spawnSync} from "node:child_process";
import {existsSync,linkSync,mkdirSync,mkdtempSync,readdirSync,readFileSync,rmSync,symlinkSync,writeFileSync} from "node:fs";
import {tmpdir} from "node:os";
import {join,resolve} from "node:path";
import {test} from "node:test";
import {source} from "./fixtures/aggregate-authoring-source.mjs";
const root=resolve(import.meta.dirname,"../..");
const binary=resolve(process.env.AIP_BIN || resolve(root,process.env.CARGO_TARGET_DIR || "target","debug/aip"));
const tsc=process.env.AIP_TSC || join(root,"product/sdk-toolchain/node_modules/.bin/tsc");
const typeRoots=process.env.AIP_TS_TYPE_ROOTS || join(root,"product/sdk-toolchain/node_modules/@types");
const env=Object.fromEntries(["PATH","HOME","TMPDIR","LANG","UV_OFFLINE"].filter(k=>process.env[k]!==undefined).map(k=>[k,process.env[k]]));
const mypy=process.env.AIP_MYPY ? [process.env.AIP_MYPY] : spawnSync("mypy",["--version"],{env,encoding:"utf8"}).status===0 ? ["mypy"] : ["uv","run","--no-project","--with","mypy==2.4.0","mypy"];
function invoke(program,args,cwd,extra={}){
 const r=spawnSync(program,args,{cwd,env:{...env,...extra},encoding:"utf8",timeout:120000,maxBuffer:8*1024*1024});assert.ifError(r.error);assert.equal(r.signal,null);return r;
}
function ok(r){assert.equal(r.status,0,r.stdout+r.stderr);return r.stdout;}
function gen(dir,app,wire,lang,output,sidecar){
 const args=["service","gen",app,"--wire",wire,"--lang",lang,"--out",output];
 if(lang==="ts")args.push("--sdk-import",join(root,"product/sdk/index.ts"));
 if(sidecar)args.push("--aggregate-requests","--binding-import",lang==="ts"?"./binding.ts":"binding");
 return JSON.parse(ok(invoke(binary,args,dir)));
}
for(const wire of ["decimal","safe"])test(`typed aggregate sidecar actual compiler and TS/Python type checks (${wire})`,{timeout:240000},()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-aggregate-sidecar-"));
 try{
  const app=join(dir,"app.aip");writeFileSync(app,source);
  for(const [lang,ext] of [["ts","ts"],["python","py"]]){
   const binding=gen(dir,app,wire,lang,`binding.${ext}`,false);const bytes=readFileSync(join(dir,`binding.${ext}`));
   const sidecar=gen(dir,app,wire,lang,`sidecar.${ext}`,true);
   assert.equal(sidecar.aggregateSidecarVersion,"aip-aggregate-sidecar/1");assert.equal(sidecar.scope,"local-definition");assert.equal(sidecar.fingerprint,binding.fingerprint);assert.equal(sidecar.idWire,binding.idWire);
   assert.deepEqual(readFileSync(join(dir,`binding.${ext}`)),bytes,"sidecar cannot change normal binding");
   assert.doesNotMatch(readFileSync(join(dir,`sidecar.${ext}`),"utf8"),/internalCount|sourceAccess|activeResearcher|fullText/);
  }
  const gauge=wire==="decimal"?'"1"':'1';const site='"00000000-0000-4000-8000-000000000001"';
  const tsGood=`import type {Id} from './binding.ts';\nimport {contract} from './binding.ts';\nimport {connect} from ${JSON.stringify(join(root,"product/sdk/index.ts"))};\nimport {aggregateInteger,aggregateDecimal} from './sidecar.ts';\nconst c=connect('http://localhost',null,contract);\nconst site: Id<'Site'>=${site}; const gauge: Id<'Gauge'>=${gauge};\nconst input={siteId:site,gaugeId:gauge,minimum:2,note:null};\nconst a: Promise<number|null>=aggregateInteger(c,{aggregate:'Report.countByInput',input,filter:[{field:'site',op:'eq',value:site},{field:'id',op:'in',value:[gauge]},{or:[{field:'reading',op:'gte',value:3},{field:'note',op:'isNull',value:true}]}]});\nconst b: Promise<string>=aggregateDecimal(c,{aggregate:'Report.totalAmount',input:{siteId:site},filter:[{field:'amount',op:'lte',value:'2.50'}]});\naggregateInteger(c,{aggregate:'Report.fixedCount'});aggregateInteger(c,{aggregate:'Report.rawCount',input:{}});\n`;
  const tsBad=["aggregateInteger(c,{aggregate:'Report.internalCount'});","aggregateInteger(c,{aggregate:'Report.countByInput'});","aggregateInteger(c,{aggregate:'Report.countByInput',input:{siteId:site,gaugeId:gauge,minimum:2}});","aggregateInteger(c,{aggregate:'Report.countByInput',input:{...input,gaugeId:site}});","aggregateInteger(c,{aggregate:'Report.fixedCount',filter:[]});","aggregateInteger(c,{aggregate:'Report.rawCount',filter:[]});","aggregateInteger(c,{aggregate:'Report.countByInput',input,filter:[{field:'label',op:'fullText',value:'a'}]});","aggregateInteger(c,{aggregate:'Report.countByInput',input,filter:[{field:'note',op:'isNull',value:'true'}]});","aggregateDecimal(c,{aggregate:'Report.totalAmount',input:{siteId:site},filter:[{field:'amount',op:'lte',value:2.5}]});","aggregateDecimal(c,{aggregate:'Report.fixedCount'});","aggregateInteger(c,{aggregate:'Report.totalAmount',input:{siteId:site}});"];
  writeFileSync(join(dir,"ok.ts"),tsGood);writeFileSync(join(dir,"bad.ts"),tsGood+tsBad.map(l=>"// @ts-expect-error ordinary typed request rejection\n"+l).join("\n"));
  const tsArgs=["--noEmit","--strict","--skipLibCheck","--allowImportingTsExtensions","--module","nodenext","--moduleResolution","nodenext","--target","es2022","--types","node","--typeRoots",typeRoots];
  ok(invoke(tsc,[...tsArgs,"binding.ts","sidecar.ts","ok.ts","bad.ts"],dir));
  const pyGood=`from aip_sdk import Client\nfrom binding import SiteId,GaugeId\nfrom sidecar import IntegerAggregateRequest, aggregate_integer, aggregate_decimal\nfrom typing import Optional\ndef good(c: Client) -> None:\n    site=SiteId(${site}); gauge=GaugeId(${gauge})\n    req: IntegerAggregateRequest={'aggregate':'Report.countByInput','input':{'siteId':site,'gaugeId':gauge,'minimum':2,'note':None},'filter':[{'field':'site','op':'eq','value':site},{'field':'id','op':'in','value':[gauge]},{'or':[{'field':'reading','op':'gte','value':3},{'field':'note','op':'isNull','value':True}]}]}\n    a: Optional[int]=aggregate_integer(c,req)\n    b: str=aggregate_decimal(c,{'aggregate':'Report.totalAmount','input':{'siteId':site},'filter':[{'field':'amount','op':'lte','value':'2.50'}]})\n    aggregate_integer(c,{'aggregate':'Report.fixedCount'})\n    aggregate_integer(c,{'aggregate':'Report.rawCount','input':{}})\n`;
  const pyBad=["aggregate_integer(c,{'aggregate':'Report.internalCount'})","aggregate_integer(c,{'aggregate':'Report.countByInput'})","aggregate_integer(c,{'aggregate':'Report.countByInput','input':{'siteId':site,'gaugeId':gauge,'minimum':2}})","aggregate_integer(c,{'aggregate':'Report.countByInput','input':{'siteId':site,'gaugeId':site,'minimum':2,'note':None}})","aggregate_integer(c,{'aggregate':'Report.fixedCount','filter':[]})","aggregate_integer(c,{'aggregate':'Report.rawCount','filter':[]})","aggregate_integer(c,{'aggregate':'Report.countByInput','input':{'siteId':site,'gaugeId':gauge,'minimum':2,'note':None},'filter':[{'field':'label','op':'fullText','value':'a'}]})","aggregate_integer(c,{'aggregate':'Report.countByInput','input':{'siteId':site,'gaugeId':gauge,'minimum':2,'note':None},'filter':[{'field':'note','op':'isNull','value':'true'}]})","aggregate_decimal(c,{'aggregate':'Report.totalAmount','input':{'siteId':site},'filter':[{'field':'amount','op':'lte','value':2.5}]})","aggregate_decimal(c,{'aggregate':'Report.fixedCount'})","aggregate_integer(c,{'aggregate':'Report.totalAmount','input':{'siteId':site}})"];
  writeFileSync(join(dir,"ok.py"),pyGood);writeFileSync(join(dir,"bad.py"),pyGood+pyBad.map(l=>"    "+l).join("\n")+"\n");
  const pyArgs=[...mypy.slice(1),"--strict","--follow-imports=silent","--no-incremental","--cache-dir",join(dir,"cache")];const pyEnv={MYPYPATH:join(root,"product/python")};
  ok(invoke(mypy[0],[...pyArgs,"binding.py","sidecar.py","ok.py"],dir,pyEnv));
  const bad=invoke(mypy[0],[...pyArgs,"bad.py"],dir,pyEnv);assert.equal(bad.status,1,bad.stdout+bad.stderr);
  const lines=[...bad.stdout.matchAll(/^bad\.py:(\d+): error:/gm)].map(m=>Number(m[1]));const first=pyGood.split("\n").length;assert.deepEqual([...new Set(lines)].sort((a,b)=>a-b),pyBad.map((_,i)=>first+i),bad.stdout);
 }finally{rmSync(dir,{recursive:true,force:true})}
});

test("sidecar flags, empty definitions and wrong generated binding pair are explicit",{timeout:120000},()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-sidecar-pair-"));
 try{
  const app=join(dir,"app.aip");writeFileSync(app,source);
  const empty=join(dir,"empty.aip");writeFileSync(empty,"actor principal\nresource Sample { fields { id: Id } rows read when true }\n");
  const output=join(dir,"invalid.ts");
  for(const flags of [["--aggregate-requests"],["--binding-import","./binding.ts"],["--aggregate-requests","--binding-import","./binding.ts","--read-only"]]){
   const r=invoke(binary,["service","gen",app,"--out",output,...flags],dir);assert.equal(r.status,2,r.stderr);assert.equal(r.stdout,"");
  }
  const invalidPython=invoke(binary,["service","gen",app,"--out",output,"--lang","python","--aggregate-requests","--binding-import","./binding.py"],dir);assert.equal(invalidPython.status,1);assert.equal(JSON.parse(invalidPython.stderr).code,"BAD_SDK_IMPORT");
  for(const [lang,ext] of [["ts","ts"],["python","py"]]){
   // A matched no-aggregate pair has no typed helper exports.
   gen(dir,empty,"decimal",lang,`binding.${ext}`,false);gen(dir,empty,"decimal",lang,`sidecar.${ext}`,true);
   const sidecarText=readFileSync(join(dir,`sidecar.${ext}`),"utf8");assert.doesNotMatch(sidecarText,/IntegerAggregateRequest|DecimalAggregateRequest/);
   const program=lang==="ts" ? ["node",["--input-type=module","-e","await import('./sidecar.ts')"]] : ["python3",["-c","import sidecar"]];
   const pyEnv=lang==="python"?{PYTHONPATH:join(root,"product/python"),PYTHONDONTWRITEBYTECODE:"1"}:{};
   ok(invoke(program[0],program[1],dir,pyEnv));
   // Replacing only the normal binding with another wire must refuse the pair.
   gen(dir,empty,"safe",lang,`binding.${ext}`,false);
   const mismatch=invoke(program[0],program[1],dir,pyEnv);assert.notEqual(mismatch.status,0,mismatch.stdout);assert.match(mismatch.stderr,/Aggregate sidecar and binding fingerprint differ/);
  }
 }finally{rmSync(dir,{recursive:true,force:true})}
});

// Both opt-in authoring sidecars must stay separate from the ordinary binding.
// Exercise the actual product entrypoint and ensure rejected paths are unchanged.
import {source as ordinaryWriteSource} from "./fixtures/ordinary-write-sidecar-source.mjs";
for(const [mode,definition] of [["aggregate",source],["write",ordinaryWriteSource]]){
 for(const wire of ["decimal","safe"])for(const [lang,ext] of [["ts","ts"],["python","py"]])test(`${mode} sidecar output conflicts preserve normal binding (${lang}, ${wire})`,{timeout:120000},()=>{
  const dir=mkdtempSync(join(tmpdir(),"aip-sidecar-output-"));
  try{
   const app=join(dir,"app.aip");writeFileSync(app,definition);
   const normal=`binding.${ext}`;const module=lang==="ts"?"./binding.js":"binding";
   const run=(out,sidecar,importName=module,selected=wire)=>invoke(binary,["service","gen",app,"--wire",selected,"--lang",lang,"--out",out,...(sidecar?[`--${mode}-requests`,"--binding-import",importName]:[])],dir);
   const rejected=(out,importName)=>{
    const before=readdirSync(dir).sort();const path=join(dir,out);const exists=existsSync(path);const bytes=exists?readFileSync(path):undefined;
    const r=run(out,true,importName);assert.equal(r.status,1,r.stdout+r.stderr);assert.equal(JSON.parse(r.stderr).code,"OUTPUT_CONFLICT");assert.equal(r.stdout,"");
    assert.equal(existsSync(path),exists);if(exists)assert.deepEqual(readFileSync(path),bytes);
    assert.deepEqual(readdirSync(dir).sort(),before,"no output or temporary file on rejection");
   };
   // Self-import must be rejected even before any normal binding exists.
   rejected(normal,module);
   ok(run(normal,false));const normalBytes=readFileSync(join(dir,normal));
   rejected(normal,module);
   if(lang==="ts"){
    rejected(normal,"./binding.ts");
    rejected(normal,join(dir,"binding.ts"));
   }
   // The exact normal generated header identifies other accidental replacement
   // paths even when the requested module is not that output's direct name.
   rejected(normal,lang==="ts"?"./other.js":"other");
   const hard=`hard-copy.${ext}`;linkSync(join(dir,normal),join(dir,hard));rejected(hard,module);
   assert.deepEqual(readFileSync(join(dir,normal)),normalBytes);
   // Directory aliases resolve to the same local module; ordinary separate
   // output remains supported, and a prior sidecar can be regenerated.
   mkdirSync(join(dir,"pkg"));symlinkSync(join(dir,"pkg"),join(dir,"alias"),"dir");
   const nested=`alias/nested.${ext}`;
   rejected(nested,lang==="ts"?"../pkg/nested.js":"pkg.nested");
   assert.deepEqual(readdirSync(join(dir,"pkg")),[]);
   // A same-stem normal binding in a genuinely different directory is not
   // ambiguous: no global stem-based refusal of a valid sidecar.
   const distinct=`pkg/binding.${ext}`;ok(run(distinct,true,lang==="ts"?"../binding.js":"binding"));
   assert.ok(existsSync(join(dir,distinct)));assert.deepEqual(readFileSync(join(dir,normal)),normalBytes);
   const side=`sidecar.${ext}`;ok(run(side,true));const sideBytes=readFileSync(join(dir,side));
   ok(run(side,true));assert.deepEqual(readFileSync(join(dir,side)),sideBytes);
   // Existing unrecognized caller output and normal generator regeneration
   // keep the previous behavior; the guard is not a broader overwrite policy.
   const other=`caller-output.${ext}`;writeFileSync(join(dir,other),"caller-selected output\n");ok(run(other,true));assert.deepEqual(readFileSync(join(dir,other)),sideBytes);
   const alternative=wire==="decimal"?"safe":"decimal";ok(run(normal,false,module,alternative));assert.notDeepEqual(readFileSync(join(dir,normal)),normalBytes);
   ok(run(normal,false));assert.deepEqual(readFileSync(join(dir,normal)),normalBytes);
  }finally{rmSync(dir,{recursive:true,force:true});}
 });
}

import {source as aggregateResponseSource} from "./fixtures/aggregate-response-boundary-source.mjs";
for(const wire of ["decimal","safe"])test(`Python aggregate sidecar checks declared count and signed sum results (${wire})`,{timeout:120000},()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-aggregate-result-"));
 try{
  const app=join(dir,"app.aip");
  // A real legal nullable integer aggregate must retain the old generic path.
  writeFileSync(app,aggregateResponseSource.replace(" expose aggregate signedTotal", ` expose aggregate signedTotal\n aggregate nullableTotal: Int? { input { category: Text(1..20) }; source Entry; sourceAccess viewTotals(actor); where category = input.category; callerFilter none; rowOutput none; release sum(adjustment) }\n expose aggregate nullableTotal`));
  gen(dir,app,wire,"python","binding.py",false);gen(dir,app,wire,"python","sidecar.py",true);
  const pythonSdk=process.env.AIP_INSTALLED_PY_SDK || join(root,"product/python");
  const runtime=`import json, os, pathlib
from aip_sdk import AipError, connect
import aip_sdk, binding, sidecar
assert pathlib.Path(aip_sdk.__file__).resolve().is_relative_to(pathlib.Path(os.environ["SDK_PATH"]).resolve())
for name, invalids, valid in [("entryCount",[None,-3,True,2**53],0),("distinctCount",[None,-3],2),("signedTotal",[None,True],-8)]:
    request={"aggregate":"Summary."+name,"input":{"category":"negative"}}
    calls=[]
    value=None
    def peer(url, headers, body, timeout):
        if url.endswith("/session"):
            return b'{"ok":true,"principal":{"actorId":"1"},"remainingMs":60000}'
        assert url.endswith("/read")
        calls.append(json.loads(body))
        return (json.dumps({"ok":True,"contractFingerprint":binding.CONTRACT_FINGERPRINT,"rows":[value],"deps":[],"maxAgeMs":0,"retry":"check-first"}).encode(), {"x-request-id":"trace-aggregate-result"})
    client=connect("http://aip.test","fixture",binding.CONTRACT_FINGERPRINT,transport=peer)
    for invalid in invalids:
        value=invalid
        try:
            sidecar.aggregate_integer(client,request)
            raise AssertionError("malformed declared integer accepted")
        except AipError as failure:
            assert failure.code=="CLIENT.PROTOCOL_ERROR" and failure.request_id=="trace-aggregate-result" and failure.retry=="check-first"
        value=valid
        assert sidecar.aggregate_integer(client,request)==valid
    assert calls==[{"query":request}]*(2*len(invalids))
    # Dynamic/default aggregate retains historical generic acceptance, not this declared check.
    value=None
    assert client.aggregate(request["aggregate"],request["input"]) is None
    value=-3
    assert client.aggregate(request["aggregate"],request["input"])==-3
    if name=="signedTotal":
        value=0
        assert sidecar.aggregate_integer(client,request)==0
# A separately declared nullable integer sum is not tightened by this opt-in check.
value=None
assert sidecar.aggregate_integer(client,{"aggregate":"Summary.nullableTotal","input":{"category":"negative"}}) is None
# Existing server refusal classification is preserved as-is, not a malformed success.
def denied(url, headers, body, timeout):
    if url.endswith("/session"): return b'{"ok":true,"principal":{"actorId":"1"},"remainingMs":60000}'
    return json.dumps({"ok":False,"code":"WIRE.ACCESS_DENIED"}).encode()
try:
    sidecar.aggregate_integer(connect("http://aip.test","fixture",binding.CONTRACT_FINGERPRINT,transport=denied),{"aggregate":"Summary.entryCount","input":{"category":"negative"}})
    raise AssertionError("existing refusal was not propagated")
except AipError as failure:
    assert failure.code=="WIRE.ACCESS_DENIED"
`;
  writeFileSync(join(dir,"runtime.py"),runtime);
  ok(invoke("python3",["runtime.py"],dir,{PYTHONPATH:pythonSdk,SDK_PATH:pythonSdk}));
  const types=`from aip_sdk import Client\nfrom sidecar import aggregate_integer\nfrom typing import Optional\ndef run(client: Client) -> None:\n    count: Optional[int] = aggregate_integer(client,{"aggregate":"Summary.entryCount","input":{"category":"negative"}})\n    signed: Optional[int] = aggregate_integer(client,{"aggregate":"Summary.signedTotal","input":{"category":"negative"}})\n`;
  writeFileSync(join(dir,"result_types.py"),types);
  ok(invoke(mypy[0],[...mypy.slice(1),"--strict","--follow-imports=silent","--no-incremental","--cache-dir",join(dir,"cache"),"binding.py","sidecar.py","result_types.py"],dir,{MYPYPATH:pythonSdk}));
 }finally{rmSync(dir,{recursive:true,force:true})}
});

// The existing local typed request envelope must be admitted before the
// generated helper delegates to the generic SDK's wire-shaped request.
for(const wire of ["decimal","safe"])test(`aggregate sidecar admits exact local request envelopes without dispatch on invalid shape (${wire})`,{timeout:120000},()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-aggregate-request-envelope-"));
 try{
  const app=join(dir,"app.aip");writeFileSync(app,source);
  for(const [lang,ext] of [["ts","ts"],["python","py"]]){
   gen(dir,app,wire,lang,`binding.${ext}`,false);gen(dir,app,wire,lang,`sidecar.${ext}`,true);
  }
  const sdk=process.env.AIP_INSTALLED_TS_SDK || join(root,"product/sdk/index.ts");
  const ts=`import assert from "node:assert/strict";
import {connect} from ${JSON.stringify(sdk)};
import {contract} from "./binding.ts";
import {aggregateInteger,aggregateDecimal} from "./sidecar.ts";
const calls=[];
const c=connect("http://aip.test","fixture",contract,async (url,init)=>{
 const path=new URL(url).pathname, body=JSON.parse(init.body);
 calls.push([path,body]);
 if(path==="/session")return new Response(JSON.stringify({ok:true,principal:{actorId:"1"},remainingMs:60000}));
 assert.equal(path,"/read");
 return new Response(JSON.stringify({ok:true,contractFingerprint:contract.fingerprint,rows:[body.query.aggregate==="Report.totalAmount"?"2.50":2],deps:[],maxAgeMs:0}));
});
const fixed={aggregate:"Report.fixedCount"}, raw={aggregate:"Report.rawCount"};
const siteId="00000000-0000-4000-8000-000000000001";
const amount={aggregate:"Report.totalAmount",input:{siteId}};
let accessed=0;
for(const [helper,request] of [
 [aggregateInteger,{...fixed,limti:1}], [aggregateInteger,{}], [aggregateInteger,[]],
 [aggregateInteger,null], [aggregateInteger,amount], [aggregateInteger,{aggregate:1}],
 [aggregateDecimal,fixed], [aggregateDecimal,{...amount,limti:1}], [aggregateDecimal,{}],
 [aggregateInteger,{get aggregate(){accessed++;return fixed.aggregate;}}]
]) await assert.rejects(helper(c,request),{code:"WIRE.BAD_VALUE"});
assert.equal(accessed,0);assert.deepEqual(calls,[]);
// Match the existing SDK encoder's refusal of a serialization hook even
// when that own property is nonenumerable. A structural SDK adapter must
// not receive it from the generated local helper either.
let delegated=0;
const structural={aggregate(){delegated++;return Promise.resolve(2);}};
for(const request of [
 Object.defineProperty({...fixed},"toJSON",{get(){accessed++;return ()=>fixed;}}),
 Object.defineProperty({...fixed},"toJSON",{value(){accessed++;return fixed;}})
]){
 await assert.rejects(aggregateInteger(structural,request),{code:"WIRE.BAD_VALUE"});
 await assert.rejects(aggregateInteger(c,request),{code:"WIRE.BAD_VALUE"});
}
assert.equal(accessed,0);assert.equal(delegated,0);assert.deepEqual(calls,[]);
const count={aggregate:"Report.countByInput",input:{siteId,gaugeId:contract.idWire==="safe-number-v13"?1:"1",minimum:2,note:null},filter:[]};
for(const [request,query] of [
 [fixed,{...fixed,input:{}}], [{...fixed,input:undefined,filter:undefined},{...fixed,input:{}}],
 [{...fixed,input:{}},{...fixed,input:{}}], [raw,{...raw,input:{}}], [count,count],
 [Object.defineProperty({...fixed},"toJSON",{value:"metadata"}),{...fixed,input:{}}]
]){
 assert.equal(await aggregateInteger(c,request),2);
 assert.deepEqual(calls.at(-1),["/read",{query}]);
}
assert.equal(await aggregateDecimal(c,{...amount,filter:[]}),"2.50");
assert.deepEqual(calls.at(-1),["/read",{query:{...amount,filter:[]}}]);
assert.equal(await c.aggregate({...fixed,limti:1}),2);
assert.deepEqual(calls.at(-1),["/read",{query:{...fixed,input:{}}}]);
assert.equal(calls.filter(([path])=>path==="/read").length,8);
`;
  writeFileSync(join(dir,"request-runtime.ts"),ts);
  ok(invoke("node",["request-runtime.ts"],dir));
  const pythonSdk=process.env.AIP_INSTALLED_PY_SDK || join(root,"product/python");
  const py=`import json, os, pathlib
import aip_sdk, binding, sidecar
from aip_sdk import AipError, connect
assert pathlib.Path(aip_sdk.__file__).resolve().is_relative_to(pathlib.Path(os.environ["SDK_PATH"]).resolve())
calls=[]
def peer(url, headers, body, timeout):
    path=url.rsplit("/",1)[-1]
    body=json.loads(body)
    calls.append((path,body))
    if path=="session":
        return b'{"ok":true,"principal":{"actorId":"1"},"remainingMs":60000}'
    assert path=="read"
    return json.dumps({"ok":True,"contractFingerprint":binding.CONTRACT_FINGERPRINT,"rows":["2.50" if body["query"]["aggregate"]=="Report.totalAmount" else 2],"deps":[],"maxAgeMs":0}).encode()
c=connect("http://aip.test","fixture",binding.CONTRACT_FINGERPRINT,transport=peer)
fixed={"aggregate":"Report.fixedCount"}
raw={"aggregate":"Report.rawCount"}
site_id="00000000-0000-4000-8000-000000000001"
amount={"aggregate":"Report.totalAmount","input":{"siteId":site_id}}
for helper,request in [
    (sidecar.aggregate_integer,{**fixed,"limti":1}),(sidecar.aggregate_integer,{}),
    (sidecar.aggregate_integer,[]),(sidecar.aggregate_integer,None),
    (sidecar.aggregate_integer,amount),(sidecar.aggregate_integer,{"aggregate":1}),
    (sidecar.aggregate_decimal,fixed),(sidecar.aggregate_decimal,{**amount,"limti":1}),
    (sidecar.aggregate_decimal,{})
]:
    try:
        helper(c,request)
        raise AssertionError("invalid aggregate request admitted")
    except AipError as failure:
        assert failure.code=="WIRE.BAD_VALUE",failure.code
assert calls==[]
count={"aggregate":"Report.countByInput","input":{"siteId":site_id,"gaugeId":1 if binding.ID_WIRE=="safe-number-v13" else "1","minimum":2,"note":None},"filter":[]}
for request,query in [
    (fixed,{**fixed,"input":{}}),({**fixed,"input":None,"filter":None},{**fixed,"input":{}}),
    ({**fixed,"input":{}},{**fixed,"input":{}}),(raw,{**raw,"input":{}}),(count,count)
]:
    assert sidecar.aggregate_integer(c,request)==2
    assert calls[-1]==("read",{"query":query}),calls[-1]
assert sidecar.aggregate_decimal(c,{**amount,"filter":[]})=="2.50"
assert calls[-1]==("read",{"query":{**amount,"filter":[]}})
assert c.aggregate("Report.fixedCount",None,None)==2
assert calls[-1]==("read",{"query":{**fixed,"input":{}}})
assert len([call for call in calls if call[0]=="read"])==7
`;
  writeFileSync(join(dir,"request-runtime.py"),py);
  ok(invoke("python3",["request-runtime.py"],dir,{PYTHONPATH:pythonSdk,SDK_PATH:pythonSdk}));
 }finally{rmSync(dir,{recursive:true,force:true})}
});
