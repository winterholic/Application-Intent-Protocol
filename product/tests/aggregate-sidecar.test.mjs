// Real compiler sidecar plus actual pinned language typecheckers; DB-free.
import assert from "node:assert/strict";
import {spawnSync} from "node:child_process";
import {mkdtempSync,readFileSync,rmSync,writeFileSync} from "node:fs";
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
