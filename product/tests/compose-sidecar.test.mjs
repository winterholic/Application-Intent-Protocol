// Actual compiler, installed SDK and strict typed request controls. The normal
// public binding and existing opt-in create catalog/sidecars stay unchanged.
import assert from "node:assert/strict";
import {spawnSync} from "node:child_process";
import {mkdtempSync,readFileSync,rmSync,writeFileSync} from "node:fs";
import {tmpdir} from "node:os";
import {join,resolve} from "node:path";
import {test} from "node:test";
import {source} from "./fixtures/compose-authoring-source.mjs";
const root=resolve(import.meta.dirname,"../..");
const bin=resolve(process.env.AIP_BIN || resolve(root,process.env.CARGO_TARGET_DIR || "target","debug/aip"));
const baseline=process.env.AIP_BASELINE_BIN;
const tsc=process.env.AIP_TSC || join(root,"product/sdk-toolchain/node_modules/.bin/tsc");
const typeRoots=process.env.AIP_TS_TYPE_ROOTS || join(root,"product/sdk-toolchain/node_modules/@types");
const sdk=process.env.AIP_INSTALLED_TS_SDK || join(root,"product/sdk/index.ts");
const pythonSdk=process.env.AIP_INSTALLED_PY_SDK || join(root,"product/python");
const env=Object.fromEntries(["PATH","HOME","TMPDIR","LANG","UV_OFFLINE"].filter(k=>process.env[k]!==undefined).map(k=>[k,process.env[k]]));
const mypy=process.env.AIP_MYPY ? [process.env.AIP_MYPY] : spawnSync("mypy",["--version"],{env,encoding:"utf8"}).status===0 ? ["mypy"] : ["uv","run","--no-project","--with","mypy==2.4.0","mypy"];
function invoke(program,args,cwd,extra={}){const r=spawnSync(program,args,{cwd,env:{...env,...extra},encoding:"utf8",timeout:120000,maxBuffer:8*1024*1024});assert.ifError(r.error);assert.equal(r.signal,null);return r;}
function ok(r){assert.equal(r.status,0,r.stdout+r.stderr);return r.stdout;}
for(const wire of ["decimal","safe"])test("local compose request types match exact source/constant semantics ("+wire+")",{timeout:120000},()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-compose-typed-"));
 try{
  const app=join(dir,"app.aip");writeFileSync(app,source);
  const generate=(args,binary=bin)=>invoke(binary,["service","gen",app,"--wire",wire,...args],dir);
  for(const [lang,ext] of [["ts","ts"],["python","py"]]){
   const module=lang==="ts"?"./binding.ts":"binding",normalPath=join(dir,"binding."+ext),out=join(dir,"compose."+ext);
   const args=["--lang",lang,"--sdk-import",sdk];
   const normal=JSON.parse(ok(generate([...args,"--out",normalPath]))), bytes=readFileSync(normalPath);
   const local=JSON.parse(ok(generate([...args,"--compose-requests","--binding-import",module,"--out",out])));
   assert.equal(local.composeSidecarVersion,"aip-compose-request-sidecar/1");assert.equal(local.scope,"local-definition");assert.equal(local.fingerprint,normal.fingerprint);assert.deepEqual(readFileSync(normalPath),bytes);
   if(baseline){ok(generate([...args,"--out",join(dir,"old."+ext)],baseline));assert.deepEqual(readFileSync(join(dir,"old."+ext)),bytes);const oldSidecar=join(dir,"old-compose."+ext);ok(generate([...args,"--compose-requests","--binding-import",module,"--out",oldSidecar],baseline));assert.deepEqual(readFileSync(oldSidecar),readFileSync(out));}
   for(const other of ["--aggregate-requests","--write-requests","--window-requests","--read-only"])assert.notEqual(generate([...args,"--compose-requests",other,"--binding-import",module,"--out",out]).status,0);
   assert.notEqual(generate([...args,"--compose-requests","--out",out]).status,0);
   assert.notEqual(generate([...args,"--compose-requests","--binding-import",module,"--out",normalPath]).status,0);
   assert.deepEqual(readFileSync(normalPath),bytes);
  }
  const pre=`import {connect} from ${JSON.stringify(sdk)};\nimport {contract} from './binding.ts';\nimport type {Id} from './binding.ts';\nimport {composeDeclared} from './compose.ts';\nconst c=connect('http://aip.test',null,contract);declare const draft:Id<'Draft'>;declare const folder:Id<'Folder'>;\n`;
  const call=(values,targets='[draft]')=>`composeDeclared(c,{compose:'Draft',targets:{ids:${targets}},steps:[{create:'Note',values:${values}}]});`;
  const constants=`{owner:{item:'owner'},title:{const:'written'},occurred:{const:'2026-12-31T03:00:00Z'},link:{const:'https://example.test/entry'}}`;
  const items=`{owner:{item:'owner'},title:{item:'title'},occurred:{item:'occurred'},link:{item:'link'},memo:{item:'memo'},draft:{item:''}}`;
  writeFileSync(join(dir,"ok.ts"),pre+[call(constants),call(items),call(constants.slice(0,-1)+`,memo:{const:null}}`),`composeDeclared(c,{compose:'Draft',targets:{ids:[draft]},steps:[{transition:'mark'},{create:'Note',values:${items}}]},{key:'compose-entry'});`].join("\n")+"\n");
  const bad=[call(constants.replace("'2026-12-31T03:00:00Z'","5")),call(items.replace("occurred:{item:'occurred'}","occurred:{item:'link'}")),call(items.replace("link:{item:'link'}","link:{item:'occurred'}")),call(items.replace("title:{item:'title'}","title:{item:'memo'}")),call(items.replace("title:{item:'title'}","title:{item:'unrelated'}")),call(items.replace("owner:{item:'owner'}","owner:{const:draft}")),call(items.replace("owner:{item:'owner'}","owner:{item:'title'}")),call(items.replace("draft:{item:''}","draft:{item:'id'}")),call(items.replace("draft:{item:''}","draft:{item:'owner'}")),call(items.replace("draft:{item:''}","draft:{const:null}")),call(items,"[folder]"),call(items.replace(",link:{item:'link'}","")),`composeDeclared(c,{compose:'Draft',targets:{ids:[draft]},steps:[]});`,`composeDeclared(c,{compose:'Draft',targets:{ids:[draft]},steps:[{transition:'mark',on:'self'}]});`,`composeDeclared(c,{compose:'Draft',targets:{ids:[draft]},steps:[{transition:'unknown'}]});`];
  writeFileSync(join(dir,"bad.ts"),pre+bad.join("\n")+"\n");
  const tsArgs=["--noEmit","--strict","--target","esnext","--module","nodenext","--moduleResolution","nodenext","--allowImportingTsExtensions","--skipLibCheck","--pretty","false","--typeRoots",typeRoots];
  ok(invoke(tsc,[...tsArgs,"ok.ts"],dir));const tsBad=invoke(tsc,[...tsArgs,"bad.ts"],dir);assert.notEqual(tsBad.status,0);assert.deepEqual([...new Set([...tsBad.stdout.matchAll(/^bad\.ts\((\d+),\d+\): error TS\d+:/gm)].map(m=>Number(m[1])))].sort((a,b)=>a-b),bad.map((_,i)=>pre.split("\n").length+i),tsBad.stdout);
  const pyPre=`from aip_sdk import Client\nfrom binding import DraftId, FolderId\nfrom compose import compose_declared\ndef probe(c: Client, draft: DraftId, folder: FolderId) -> None:\n`;
  const pyCall=(values,ids='[draft]')=>`compose_declared(c,{'compose':'Draft','targets':{'ids':${ids}},'steps':[{'create':'Note','values':${values}}]})`;
  const pyConst=`{'owner':{'item':'owner'},'title':{'const':'written'},'occurred':{'const':'2026-12-31T03:00:00Z'},'link':{'const':'https://example.test/entry'}}`;
  const pyItems=`{'owner':{'item':'owner'},'title':{'item':'title'},'occurred':{'item':'occurred'},'link':{'item':'link'},'memo':{'item':'memo'},'draft':{'item':''}}`;
  const pyGood=[pyCall(pyConst),pyCall(pyItems),pyCall(pyConst.slice(0,-1)+`,'memo':{'const':None}}`),`compose_declared(c,{'compose':'Draft','targets':{'ids':[draft]},'steps':[{'transition':'mark'},{'create':'Note','values':${pyItems}}]},key='compose-entry')`];
  const pyBad=[pyCall(pyConst.replace("'2026-12-31T03:00:00Z'","5")),pyCall(pyItems.replace("'occurred':{'item':'occurred'}","'occurred':{'item':'link'}")),pyCall(pyItems.replace("'link':{'item':'link'}","'link':{'item':'occurred'}")),pyCall(pyItems.replace("'title':{'item':'title'}","'title':{'item':'memo'}")),pyCall(pyItems.replace("'title':{'item':'title'}","'title':{'item':'unrelated'}")),pyCall(pyItems.replace("'owner':{'item':'owner'}","'owner':{'const':draft}")),pyCall(pyItems.replace("'owner':{'item':'owner'}","'owner':{'item':'title'}")),pyCall(pyItems.replace("'draft':{'item':''}","'draft':{'item':'id'}")),pyCall(pyItems.replace("'draft':{'item':''}","'draft':{'item':'owner'}")),pyCall(pyItems.replace("'draft':{'item':''}","'draft':{'const':None}")),pyCall(pyItems,"[folder]"),pyCall(pyItems.replace(",'link':{'item':'link'}","")),`compose_declared(c,{'compose':'Draft','targets':{'ids':[draft]},'steps':[{'transition':'mark','on':'self'}]})`,`compose_declared(c,{'compose':'Draft','targets':{'ids':[draft]},'steps':[{'transition':'unknown'}]})`];
  writeFileSync(join(dir,"ok.py"),pyPre+pyGood.map(s=>"    "+s).join("\n")+"\n");writeFileSync(join(dir,"bad.py"),pyPre+pyBad.map(s=>"    "+s).join("\n")+"\n");
  const pyArgs=[...mypy.slice(1),"--strict","--follow-imports=silent","--no-incremental","--cache-dir",join(dir,"mypy-cache")],extra={MYPYPATH:pythonSdk};
  ok(invoke(mypy[0],[...pyArgs,"binding.py","compose.py","ok.py"],dir,extra));const fail=invoke(mypy[0],[...pyArgs,"bad.py"],dir,extra);assert.equal(fail.status,1);assert.deepEqual([...new Set([...fail.stdout.matchAll(/^bad\.py:(\d+): error:/gm)].map(m=>Number(m[1])))].sort((a,b)=>a-b),pyBad.map((_,i)=>pyPre.split("\n").length+i),fail.stdout);
  const probe=`from aip_sdk import AipError, connect
from binding import CONTRACT_FINGERPRINT
from compose import compose_declared
calls=[]
def transport(*args):
    calls.append(args)
    raise AssertionError("malformed local compose reached transport")
c=connect("http://aip.test","fixture",CONTRACT_FINGERPRINT,transport=transport)
for request in ({"compose":"Draft","targets":{"ids":[${wire==='safe'?'1':'"1"'}]},"steps":[{"transition":"mark"}],"extra":True},{"compose":"Draft","targets":{"ids":[${wire==='safe'?'1':'"1"'}],"extra":True},"steps":[{"transition":"mark"}]},{"compose":"Draft","targets":[],"steps":[]},[]):
    try: compose_declared(c,request); raise AssertionError("malformed local compose accepted")
    except AipError as e: assert e.code=="WIRE.BAD_REQUEST"
assert calls==[]
`;
  writeFileSync(join(dir,"local_shape.py"),probe);ok(invoke("python3",["local_shape.py"],dir,{PYTHONPATH:pythonSdk}));
  writeFileSync(join(dir,"binding.py"),'CONTRACT_FINGERPRINT = "different"\n');const mismatch=invoke("python3",["-c","import compose"],dir,{PYTHONPATH:pythonSdk});assert.notEqual(mismatch.status,0);assert.match(mismatch.stderr,/Compose sidecar and binding fingerprint differ/);
 }finally{rmSync(dir,{recursive:true,force:true});}
});

test("compose request sidecar empty, unsupported structured constants and output aliases",{timeout:120000},()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-compose-scope-"));
 try{
  const app=join(dir,"plain.aip"),out=join(dir,"compose.py");
  writeFileSync(app,"resource Plain { fields { id: Id } rows read when true expose read { select id; sort id; budget { rows 5; depth 1; deadline 1s; cost 100 } } }\nactor Plain");
  const gen=(input,args)=>invoke(bin,["service","gen",input,"--wire","decimal",...args],dir);
  ok(gen(app,["--lang","python","--compose-requests","--binding-import","binding","--out",out]));
  assert.doesNotMatch(readFileSync(out,"utf8"),/def compose_declared|DeclaredComposeRequest/);
  const unsupported=join(dir,"unsupported.aip");
  writeFileSync(unsupported,`resource Editor { fields { id: Id } }\nactor Editor\nresource A { fields { id: Id; meta: Json } rows read when true expose compose { bulk maxRows 2; create B from meta } }\nresource B { fields { id: Id; meta: Json } expose create { allow actor != null; fields meta } }\n`);
  const normal=join(dir,"normal.py");ok(gen(unsupported,["--lang","python","--out",normal]));
  const bytes=readFileSync(normal),before=readFileSync(out);
  const notSupported=gen(unsupported,["--lang","python","--compose-requests","--binding-import","normal","--out",out]);assert.notEqual(notSupported.status,0);assert.match(notSupported.stdout+notSupported.stderr,/UNSUPPORTED_COMPOSE_REQUEST_TYPE/);assert.deepEqual(readFileSync(normal),bytes);assert.deepEqual(readFileSync(out),before);
  const direct=gen(app,["--lang","python","--compose-requests","--binding-import","compose","--out",out]);assert.notEqual(direct.status,0);assert.match(direct.stdout+direct.stderr,/OUTPUT_CONFLICT/);assert.deepEqual(readFileSync(out),before);
 }finally{rmSync(dir,{recursive:true,force:true});}
});

for(const wire of ["decimal","safe"])test("declared compose scalar partial patch sidecars require a nonempty targets-only value ("+wire+")",{timeout:120000},()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-compose-patch-sidecar-"));
 try {
  const app=join(dir,"app.aip");writeFileSync(app,readFileSync(new URL("./fixtures/ordinary-compose-patch/app.aip",import.meta.url)));
  const gen=(args,binary=bin)=>invoke(binary,["service","gen",app,"--wire",wire,...args],dir);
  for(const [lang,ext] of [["ts","ts"],["python","py"]]){
   const normal=join(dir,"binding."+ext),out=join(dir,"compose."+ext),args=["--lang",lang,"--sdk-import",sdk];
   const meta=JSON.parse(ok(gen([...args,"--out",normal]))),before=readFileSync(normal);
   const sidecar=JSON.parse(ok(gen([...args,"--compose-requests","--binding-import",lang==="ts"?"./binding.ts":"binding","--out",out])));
   assert.equal(sidecar.fingerprint,meta.fingerprint);assert.deepEqual(readFileSync(normal),before);
   if(baseline)assert.notEqual(gen([...args,"--out",join(dir,"old."+ext)],baseline).status,0);
  }
  const tsPre=`import {connect} from ${JSON.stringify(sdk)};\nimport {contract} from './binding.ts';\nimport type {Id} from './binding.ts';\nimport {composeDeclared} from './compose.ts';\nconst c=connect('http://aip.test',null,contract);declare const piece:Id<'Piece'>;\n`;
  const tsCall=step=>`composeDeclared(c,{compose:'Piece',targets:{ids:[piece]},steps:[${step}]});`;
  const tsGood=["{transition:'relabel',values:{label:'ready'}}","{transition:'relabel',values:{memo:null},on:'targets'}","{transition:'relabel',values:{label:'ready',memo:'paper'}}","{transition:'close'}"].map(tsCall);
  const tsBad=["{transition:'relabel'}","{transition:'relabel',values:{}}","{transition:'relabel',values:{label:null}}","{transition:'relabel',values:{closed:true}}","{transition:'relabel',values:{label:{item:'label'}}}","{transition:'relabel',on:'self',values:{label:'ready'}}","{transition:'close',values:{label:'ready'}}"].map(tsCall);
  writeFileSync(join(dir,"ok.ts"),tsPre+tsGood.join("\n")+"\n");writeFileSync(join(dir,"bad.ts"),tsPre+tsBad.join("\n")+"\n");
  const tsArgs=["--noEmit","--strict","--target","esnext","--module","nodenext","--moduleResolution","nodenext","--allowImportingTsExtensions","--skipLibCheck","--pretty","false","--typeRoots",typeRoots];
  ok(invoke(tsc,[...tsArgs,"ok.ts"],dir));const tsFail=invoke(tsc,[...tsArgs,"bad.ts"],dir);assert.notEqual(tsFail.status,0);assert.deepEqual([...new Set([...tsFail.stdout.matchAll(/^bad\.ts\((\d+),\d+\): error TS\d+:/gm)].map(m=>Number(m[1])))].sort((a,b)=>a-b),tsBad.map((_,i)=>tsPre.split("\n").length+i),tsFail.stdout);
  const pyPre="from aip_sdk import Client\nfrom binding import PieceId\nfrom compose import compose_declared\ndef probe(c: Client, piece: PieceId) -> None:\n";
  const pyCall=step=>`compose_declared(c,{'compose':'Piece','targets':{'ids':[piece]},'steps':[${step}]})`;
  const pyGood=["{'transition':'relabel','values':{'label':'ready'}}","{'transition':'relabel','values':{'memo':None},'on':'targets'}","{'transition':'relabel','values':{'label':'ready','memo':'paper'}}","{'transition':'close'}"].map(pyCall);
  const pyBad=["{'transition':'relabel'}","{'transition':'relabel','values':{}}","{'transition':'relabel','values':{'label':None}}","{'transition':'relabel','values':{'closed':True}}","{'transition':'relabel','values':{'label':{'item':'label'}}}","{'transition':'relabel','on':'self','values':{'label':'ready'}}","{'transition':'close','values':{'label':'ready'}}"].map(pyCall);
  writeFileSync(join(dir,"ok.py"),pyPre+pyGood.map(s=>"    "+s).join("\n")+"\n");writeFileSync(join(dir,"bad.py"),pyPre+pyBad.map(s=>"    "+s).join("\n")+"\n");
  const pyArgs=[...mypy.slice(1),"--strict","--follow-imports=silent","--no-incremental","--cache-dir",join(dir,"mypy-cache")],extra={MYPYPATH:pythonSdk};
  ok(invoke(mypy[0],[...pyArgs,"binding.py","compose.py","ok.py"],dir,extra));const fail=invoke(mypy[0],[...pyArgs,"bad.py"],dir,extra);assert.equal(fail.status,1);assert.deepEqual([...new Set([...fail.stdout.matchAll(/^bad\.py:(\d+): error:/gm)].map(m=>Number(m[1])))].sort((a,b)=>a-b),pyBad.map((_,i)=>pyPre.split("\n").length+i),fail.stdout);
 }finally{rmSync(dir,{recursive:true,force:true});}
});

for(const wire of ["decimal","safe"])test("opt-in compose sidecar honors declared database-default omission only ("+wire+")",{timeout:120000},()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-compose-default-sidecar-"));
 try {
  const app=join(dir,"app.aip");writeFileSync(app,readFileSync(new URL("./fixtures/ordinary-compose-default/app.aip",import.meta.url)));
  const gen=(args,binary=bin)=>invoke(binary,["service","gen",app,"--wire",wire,...args],dir);
  for(const [lang,ext] of [["ts","ts"],["python","py"]]){
   const normal=join(dir,"binding."+ext),out=join(dir,"compose."+ext),args=["--lang",lang,"--sdk-import",sdk];
   const meta=JSON.parse(ok(gen([...args,"--out",normal]))),before=readFileSync(normal);
   const sidecar=JSON.parse(ok(gen([...args,"--compose-requests","--binding-import",lang==="ts"?"./binding.ts":"binding","--out",out])));
   assert.equal(sidecar.fingerprint,meta.fingerprint);assert.deepEqual(readFileSync(normal),before);
   if(baseline){const old=join(dir,"old."+ext);ok(gen([...args,"--out",old],baseline));assert.deepEqual(readFileSync(old),before);const oldSidecar=join(dir,"legacy-compose."+ext);ok(gen([...args,"--compose-requests","--binding-import",lang==="ts"?"./binding.ts":"binding","--out",oldSidecar],baseline));assert.notDeepEqual(readFileSync(oldSidecar),readFileSync(out));}
  }
  const tsPre=`import {connect} from ${JSON.stringify(sdk)};\nimport {contract} from './binding.ts';\nimport type {Id} from './binding.ts';\nimport {composeDeclared} from './compose.ts';\nconst c=connect('http://aip.test',null,contract);declare const tray:Id<'Tray'>;\n`;
  const tsCall=fields=>`composeDeclared(c,{compose:'Tray',targets:{ids:[tray]},steps:[{create:'Intake',values:${fields}}]});`;
  const base="{tray:{item:''},label:{item:'label'}}";
  const tsGood=[base,"{tray:{item:''},label:{item:'label'},priority:{const:0},memo:{const:null}}","{tray:{item:''},label:{item:'label'},memo:{const:null}}"].map(tsCall);
  const tsBad=["{label:{item:'label'}}","{tray:{item:''}}","{tray:{item:''},label:{item:'label'},priority:{const:null}}","{tray:{item:''},label:{item:'label'},priority:{const:'3'}}","{tray:{item:''},label:{item:'label'},unknown:{const:0}}"].map(tsCall);
  writeFileSync(join(dir,"ok.ts"),tsPre+tsGood.join("\n")+"\n");writeFileSync(join(dir,"bad.ts"),tsPre+tsBad.join("\n")+"\n");
  const tsArgs=["--noEmit","--strict","--target","esnext","--module","nodenext","--moduleResolution","nodenext","--allowImportingTsExtensions","--skipLibCheck","--pretty","false","--typeRoots",typeRoots];
  ok(invoke(tsc,[...tsArgs,"ok.ts"],dir));const tsFail=invoke(tsc,[...tsArgs,"bad.ts"],dir);assert.notEqual(tsFail.status,0);assert.deepEqual([...new Set([...tsFail.stdout.matchAll(/^bad\.ts\((\d+),\d+\): error TS\d+:/gm)].map(m=>Number(m[1])))].sort((a,b)=>a-b),tsBad.map((_,i)=>tsPre.split("\n").length+i),tsFail.stdout);
  const pyPre="from aip_sdk import Client\nfrom binding import TrayId\nfrom compose import compose_declared\ndef probe(c: Client, tray: TrayId) -> None:\n";
  const pyCall=fields=>`compose_declared(c,{'compose':'Tray','targets':{'ids':[tray]},'steps':[{'create':'Intake','values':${fields}}]})`;
  const pyGood=["{'tray':{'item':''},'label':{'item':'label'}}","{'tray':{'item':''},'label':{'item':'label'},'priority':{'const':0},'memo':{'const':None}}","{'tray':{'item':''},'label':{'item':'label'},'memo':{'const':None}}"].map(pyCall);
  const pyBad=["{'label':{'item':'label'}}","{'tray':{'item':''}}","{'tray':{'item':''},'label':{'item':'label'},'priority':{'const':None}}","{'tray':{'item':''},'label':{'item':'label'},'priority':{'const':'3'}}","{'tray':{'item':''},'label':{'item':'label'},'unknown':{'const':0}}"].map(pyCall);
  writeFileSync(join(dir,"ok.py"),pyPre+pyGood.map(s=>"    "+s).join("\n")+"\n");writeFileSync(join(dir,"bad.py"),pyPre+pyBad.map(s=>"    "+s).join("\n")+"\n");
  const pyArgs=[...mypy.slice(1),"--strict","--follow-imports=silent","--no-incremental","--cache-dir",join(dir,"mypy-cache")],extra={MYPYPATH:pythonSdk};
  ok(invoke(mypy[0],[...pyArgs,"binding.py","compose.py","ok.py"],dir,extra));const fail=invoke(mypy[0],[...pyArgs,"bad.py"],dir,extra);assert.equal(fail.status,1);assert.deepEqual([...new Set([...fail.stdout.matchAll(/^bad\.py:(\d+): error:/gm)].map(m=>Number(m[1])))].sort((a,b)=>a-b),pyBad.map((_,i)=>pyPre.split("\n").length+i),fail.stdout);
 }finally{rmSync(dir,{recursive:true,force:true});}
});

for(const wire of ["decimal","safe"])test("local compose catalog is the exact per-field sidecar request projection ("+wire+")",{timeout:120000},()=>{
 const baseline=process.env.AIP_COMPOSE_CATALOG_BASELINE_BIN;
 const dir=mkdtempSync(join(tmpdir(),"aip-compose-catalog-"));
 try{
  const app=join(dir,"app.aip");writeFileSync(app,source);
  const catalog=(flags=[],binary=bin,input=app)=>invoke(binary,["service","catalog",input,"--wire",wire,...flags],dir);
  const bytes=readFileSync(app);
  const report=JSON.parse(ok(catalog(["--compose-requests"])));
  assert.equal(report.catalogVersion,"aip-compose-requests/1");
  assert.equal(report.sidecarVersion,"aip-compose-request-sidecar/1");
  assert.equal(report.scope,"local-definition");assert.equal(report.availabilityScope,"declared-only");
  for(const field of ["executed","authorizationChecked","deploymentChecked","adapterChecked"])assert.equal(report[field],false);
  assert.equal(report.idWire,wire==="decimal"?"decimal-string-v13":"safe-number-v13");
  assert.match(report.executionDigest,/^[a-f0-9]{64}$/u);
  const normal=JSON.parse(ok(invoke(bin,["service","gen",app,"--wire",wire,"--out",join(dir,"binding.ts")],dir)));
  assert.equal(report.contractFingerprint,normal.fingerprint);
  assert.deepEqual(Object.keys(report.composeRequests),["Draft"]);
  const draft=report.composeRequests.Draft;
  assert.equal(draft.targetId.kind,"Id");assert.equal(draft.targetId.resource,"Draft");
  assert.equal(draft.targetId.json,wire==="decimal"?"string":"integer");
  assert.equal(draft.targetId.nullable,false);assert.equal(draft.maxRows,2);
  assert.deepEqual(draft.targetForms,{standalone:["ids"],atomicCreated:false});
  assert.deepEqual(draft.transitions,{mark:{on:["targets"],defaultOn:"targets"}});
  assert.deepEqual(Object.keys(draft.creates),["Note"]);
  const fields=draft.creates.Note.fields;
  assert.deepEqual(Object.keys(fields).sort(),["draft","link","memo","occurred","owner","title"]);
  const items=(field,names)=>assert.deepEqual(Object.keys(fields[field].itemSources).sort(),names.sort(),field);
  items("owner",["owner"]);items("draft",[""]);items("title",["title"]);items("memo",["memo","title"]);
  items("occurred",["occurred"]);items("link",["link"]);
  for(const field of ["owner","draft"])assert.equal(fields[field].constantAllowed,false);
  for(const field of ["title","memo","occurred","link"])assert.equal(fields[field].constantAllowed,true);
  for(const field of ["draft","memo"]){assert.equal(fields[field].required,false);assert.equal(fields[field].nullable,true);}
  for(const field of ["owner","title","occurred","link"]){assert.equal(fields[field].required,true);assert.equal(fields[field].nullable,false);}
  assert.equal(fields.draft.itemSources[""].resource,"Draft");
  assert.equal(fields.owner.itemSources.owner.resource,"Editor");
  assert.equal(fields.memo.itemSources.memo.nullable,true);assert.equal(fields.memo.itemSources.title.nullable,false);
  assert.equal(fields.occurred.kind,"Time");assert.equal(fields.link.kind,"Url");
  assert.ok(!Object.values(fields).some(field=>field.databaseDefault));
  assert.doesNotMatch(JSON.stringify(report.composeRequests),/unrelated|sourceAccess|selfRow/);
  // No existing catalog output mode changes, including previous opt-in modes.
  for(const mode of [[],["--public"],["--canonical"],["--aggregate-requests"],["--write-requests"]]){
    const result=ok(catalog(mode));if(baseline)assert.equal(result,ok(catalog(mode,baseline)));
    if(mode.length)assert.notEqual(catalog(["--compose-requests",...mode]).status,0);
  }
  if(baseline)assert.notEqual(catalog(["--compose-requests"],baseline).status,0);
  assert.deepEqual(readFileSync(app),bytes,"catalog must not change the definition");

  // Explicit database-owned defaults are declarations, not a new compose
  // omission rule. Also verify a UUID composition target on both ID wires.
  const defaults=join(root,"product/tests/fixtures/compose-catalog-defaults/app.aip");
  const declared=JSON.parse(ok(catalog(["--compose-requests"],bin,defaults)));
  assert.deepEqual(Object.keys(declared.composeRequests),["Manifest"]);
  const manifest=declared.composeRequests.Manifest;
  assert.deepEqual(manifest.targetId,{kind:"Id",identity:"uuid",json:"string",nullable:false,resource:"Manifest"});
  assert.equal(manifest.maxRows,3);assert.deepEqual(manifest.transitions,{});
  const assignments=manifest.creates.Shipment.fields;
  assert.equal(assignments.level.required,false);assert.equal(assignments.level.databaseDefault,true);
  assert.equal(assignments.level.nullable,false);assert.equal(assignments.level.constantAllowed,true);
  assert.deepEqual(assignments.level.range,[0,5]);
  assert.deepEqual(Object.keys(assignments.level.itemSources),["level"]);
  assert.equal(assignments.memo.required,false);assert.equal(assignments.memo.databaseDefault,true);
  assert.equal(assignments.memo.nullable,true);assert.equal(assignments.memo.constantAllowed,true);
  assert.deepEqual(Object.keys(assignments.memo.itemSources),["memo"]);
  assert.equal(assignments.manifest.required,true);assert.equal(assignments.manifest.databaseDefault,false);
  assert.equal(assignments.manifest.constantAllowed,false);
  assert.deepEqual(assignments.manifest.itemSources[""],manifest.targetId);
  for(const [lang,ext,module] of [["ts","ts","./default_binding.ts"],["python","py","default_binding"]]){
    const out=join(dir,"default-compose."+ext),binding=join(dir,"default_binding."+ext);
    const args=["service","gen",defaults,"--wire",wire,"--lang",lang,"--sdk-import",sdk];
    const normal=JSON.parse(ok(invoke(bin,[...args,"--out",binding],dir))),bindingBytes=readFileSync(binding);
    const sidecarArgs=[...args,"--compose-requests","--binding-import",module];
    const result=JSON.parse(ok(invoke(bin,[...sidecarArgs,"--out",out],dir)));
    assert.equal(normal.fingerprint,declared.contractFingerprint);
    assert.equal(result.fingerprint,declared.contractFingerprint);
    assert.deepEqual(readFileSync(binding),bindingBytes);
    if(baseline){
      const before=join(dir,"old-default-compose."+ext),oldBinding=join(dir,"old-default-binding."+ext);
      ok(invoke(baseline,[...args,"--out",oldBinding],dir));
      assert.deepEqual(readFileSync(oldBinding),bindingBytes);
      ok(invoke(baseline,[...sidecarArgs,"--out",before],dir));
      assert.deepEqual(readFileSync(before),readFileSync(out));
    }
  }
  if(baseline)for(const mode of [[],["--public"],["--canonical"],["--aggregate-requests"],["--write-requests"]]){
    assert.equal(ok(catalog(mode,bin,defaults)),ok(catalog(mode,baseline,defaults)));
  }

  for (const [fixture,resource,transition,fields] of [
    ["ordinary-compose-patch","Piece","relabel",["label","memo"]],
    ["ordinary-compose-created-target","Tray","relabel",["label"]]
  ]) {
    const input=join(root,"product/tests/fixtures",fixture,"app.aip");
    const r=JSON.parse(ok(catalog(["--compose-requests"],bin,input))).composeRequests[resource];
    assert.deepEqual(r.targetForms,{standalone:["ids"],atomicCreated:resource==="Tray"});
    assert.equal(r.transitions[transition].patchValues.minFields,1);
    assert.deepEqual(r.transitions[transition].on,["targets"]);
    assert.deepEqual(Object.keys(r.transitions[transition].patchValues.fields).sort(),fields);
    assert.equal(r.transitions[transition].patchValues.fields.label.kind,"Text");
    for(const [lang,ext,module] of [["ts","ts","./binding.ts"],["python","py","binding"]]) {
      const args=["service","gen",input,"--wire",wire,"--lang",lang,"--sdk-import",sdk];
      const suffix=fixture+"-"+lang;
      const normal=join(dir,suffix+"-normal."+ext),sidecar=join(dir,suffix+"-sidecar."+ext);
      ok(invoke(bin,[...args,"--out",normal],dir));
      const sidecarArgs=[...args,"--compose-requests","--binding-import",module];
      ok(invoke(bin,[...sidecarArgs,"--out",sidecar],dir));
      if(baseline) {
        const oldNormal=join(dir,suffix+"-old-normal."+ext),oldSidecar=join(dir,suffix+"-old-sidecar."+ext);
        ok(invoke(baseline,[...args,"--out",oldNormal],dir));
        ok(invoke(baseline,[...sidecarArgs,"--out",oldSidecar],dir));
        assert.deepEqual(readFileSync(normal),readFileSync(oldNormal));
        assert.deepEqual(readFileSync(sidecar),readFileSync(oldSidecar));
      }
    }
  }
  const plain=join(dir,"plain.aip");
  writeFileSync(plain,"resource Plain { fields { id: Id } rows read when true }\nactor Plain");
  assert.deepEqual(JSON.parse(ok(catalog(["--compose-requests"],bin,plain))).composeRequests,{});
  // Transition-only roots keep their declared self option and bound; no
  // authorization decision or execution is made by this catalog.
  const transitionOnly=join(dir,"transition-only.aip");
  writeFileSync(transitionOnly,`resource Keeper { fields { id: Id } rows read when true }
actor Keeper
resource Gallery { fields { id: Id } rows read when true }
resource Shift {
 fields { id: Id; keeper: Keeper; gallery: Gallery; active: Bool }
 rows read when true
 unique keeper,gallery
 transition mark { allow true; from true; to active = true }
 expose apply mark { target id; bulk maxRows 4 }
 expose compose { bulk maxRows 4; sameScope gallery; transitions mark; selfRow keeper by gallery }
}
`);
  const only=JSON.parse(ok(catalog(["--compose-requests"],bin,transitionOnly))).composeRequests;
  assert.deepEqual(Object.keys(only),["Shift"]);assert.equal(only.Shift.maxRows,4);
  assert.deepEqual(only.Shift.transitions,{mark:{on:["targets","self"],defaultOn:"targets"}});
  assert.deepEqual(only.Shift.creates,{});
  const unsupported=join(dir,"unsupported.aip");
  writeFileSync(unsupported,`resource Editor { fields { id: Id } }\nactor Editor\nresource A { fields { id: Id; meta: Json } rows read when true expose compose { bulk maxRows 2; create B from meta } }\nresource B { fields { id: Id; meta: Json } expose create { allow actor != null; fields meta } }\n`);
  const refusal=catalog(["--compose-requests"],bin,unsupported);
  assert.notEqual(refusal.status,0);assert.match(refusal.stdout+refusal.stderr,/UNSUPPORTED_COMPOSE_REQUEST_TYPE/);
 }finally{rmSync(dir,{recursive:true,force:true});}
});
