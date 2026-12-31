// Native and installed SDK parity for the explicit local Python window sidecar.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {join} from "node:path";
import {mkdirSync,writeFileSync,symlinkSync,readFileSync} from "node:fs";
import {cleanupTemp,startFixture,run,binary} from "../../test-support/service-fixture.mjs";
import {pythonRun,tsClient,sdkEntry} from "../final-support.mjs";
const definition=`
resource Analyst { fields { id: Id } }
actor Analyst
resource Sector { fields { id: Id } rows read when true }
resource Event {
 fields { id: Id; sector: Sector?; label: Text?; score: Decimal(6,2)? }
 rows read when true
 expose read {
  select id,sector,label,score
  refIds sector
  sort id
  window top = rank partition sector,label order score desc
  window running = sum score partition sector,label order score rows unbounded preceding
  budget { rows 20; depth 1; deadline 2s; cost 1000; windowRows 50 }
 }
}
`;
const seed="INSERT INTO ${S}.analyst(id) VALUES(1); INSERT INTO ${S}.sector(id) VALUES(1),(2); INSERT INTO ${S}.event(id,sector_id,label,score) VALUES (1,1,'a',10.00),(2,1,'a',20.00),(3,1,NULL,15.00),(4,NULL,'a',5.00),(5,NULL,NULL,NULL),(6,2,'b',25.00),(7,1,'a',NULL),(8,NULL,'a',7.00);";
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary window sidecar annotations and actual native outcomes ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{analyst:1},sdkImport:sdkEntry});
 try{
  const id=n=>wire==="safe"?n:String(n),client=await tsClient(f,"analyst");
  const base={window:["top","running"],select:["id","sector","label","score"]};
  const valid=[
   {...base,partition:{sector:null,label:"a"},rankAtMost:{top:2}},
   {...base,partition:{sector:id(1),label:null},rankAtMost:{top:2}},
   {...base,partition:{sector:id(1),label:"a"},rankAtMost:{top:2}}
  ];
  const invalid=[
   {...base,partition:{notDeclared:"a"}},
   {...base,partition:{sector:["bad"]}},
   {...base,partition:{label:7}},
   {...base,rankAtMost:{running:1}},
   {...base,rankAtMost:{notDeclared:1}},
   {...base,rankAtMost:{top:"2"}}
  ];
  const sqlConditions=["sector_id IS NULL AND label='a'","sector_id=1 AND label IS NULL","sector_id=1 AND label='a'"];
  const expected=sqlConditions.map(cond=>JSON.parse(f.sql("SELECT json_agg(json_build_object('id',id::text,'sector',sector_id::text,'label',label,'score',score::text,'top',ranking,'running',running) ORDER BY sector_id ASC NULLS LAST,label ASC NULLS LAST,score DESC NULLS FIRST,id) FROM (SELECT id,sector_id,label,score,rank() OVER (PARTITION BY sector_id,label ORDER BY score DESC NULLS FIRST) ranking,sum(score) OVER (PARTITION BY sector_id,label ORDER BY score ASC NULLS LAST,id ROWS UNBOUNDED PRECEDING)::numeric(38,2)::text running FROM ${S}.event WHERE "+cond+")q WHERE ranking<=2")));
  const canonical=rows=>rows.map(r=>{assert.equal(typeof r.id,wire==="safe"?"number":"string");if(r.sector!==null)assert.equal(typeof r.sector,wire==="safe"?"number":"string");return {...r,id:String(r.id),sector:r.sector===null?null:String(r.sector)};});
  for(let i=0;i<valid.length;i++)assert.deepEqual(canonical((await client.window("Event",valid[i])).rows),expected[i]);
  for(const req of invalid)await assert.rejects(client.window("Event",req),{code:"WIRE.BAD_VALUE"});
  const nativeSidecar=JSON.parse(run(binary,["service","gen",f.appPath,"--wire",wire,"--lang","python","--window-requests","--binding-import","binding","--out",join(f.dir,"typed_window.py")],{cwd:f.dir}));
 assert.equal(nativeSidecar.fingerprint,f.fingerprint);assert.equal(nativeSidecar.windowSidecarVersion,"aip-window-request-sidecar/1");
 const py=pythonRun(f,`
import typed_window
from aip_sdk import AipError
data=json.loads(os.environ["QUERY"])
def execute(q):
 q=dict(q)
 if "rankAtMost" in q: q["rank_at_most"]=q.pop("rankAtMost")
 rows=typed_window.window_event(client,**q)
 kind=int if binding.ID_WIRE=="safe-number-v13" else str
 assert all(type(r["id"]) is kind and (r["sector"] is None or type(r["sector"]) is kind) for r in rows)
 return [{**r,"id":str(r["id"]),"sector":None if r["sector"] is None else str(r["sector"])} for r in rows]
valid=[execute(q) for q in data["valid"]]
refused=[]
for q in data["invalid"]:
 try: execute(q); refused.append("unexpected success")
 except AipError as e: refused.append(e.code)
print(json.dumps({"valid":valid,"refused":refused}))
`,{token:"analyst",env:{QUERY:JSON.stringify({valid,invalid})}});
  assert.deepEqual(py.valid,expected);assert.deepEqual(py.refused,Array(6).fill("WIRE.BAD_VALUE"));
  assert.deepEqual(expected.map(rows=>rows.map(r=>r.id)),[["8","4"],["3"],["7","2"]]);
  assert.equal(f.sql("SELECT count(*) FROM ${S}.aip_idem"),"0");

  // Actual installed-package typecheck, not source-side inferred declarations.
  const staticDir=join(f.dir,"static");mkdirSync(staticDir);
  for(const name of ["AIP_WINDOW_PROBE_NODE_MODULES","AIP_WINDOW_PROBE_TSC","AIP_WINDOW_PROBE_NODE_TYPES","AIP_WINDOW_PROBE_MYPY","AIP_WINDOW_PROBE_PYTHON"])assert.ok(process.env[name],name+" is required for this baseline probe");
  symlinkSync(process.env.AIP_WINDOW_PROBE_NODE_MODULES,join(staticDir,"node_modules"));
  writeFileSync(join(staticDir,"package.json"),'{"type":"module"}');
  const generatedTs=JSON.parse(run(binary,["service","gen",f.appPath,"--wire",wire,"--out",join(staticDir,"binding.ts"),"--sdk-import","@aip/sdk"],{cwd:staticDir}));
  const generatedPy=JSON.parse(run(binary,["service","gen",f.appPath,"--wire",wire,"--lang","python","--out",join(staticDir,"binding.py")],{cwd:staticDir}));
  assert.equal(generatedTs.fingerprint,f.fingerprint);assert.equal(generatedPy.fingerprint,f.fingerprint);
  const out=join(staticDir,"typed_window.py");
  const typed=JSON.parse(run(binary,["service","gen",f.appPath,"--wire",wire,"--lang","python","--window-requests","--binding-import","binding","--out",out],{cwd:staticDir}));
  assert.equal(typed.fingerprint,f.fingerprint);assert.equal(typed.windowSidecarVersion,"aip-window-request-sidecar/1");
  const expectedSource=readFileSync(out);
  assert.deepEqual(expectedSource,readFileSync(join(f.dir,"typed_window.py")));
  assert.ok(process.env.AIP_BASELINE_BIN,"immutable baseline CLI required for byte differential");
  for(const [lang,suffix] of [["ts","ts"],["python","py"]]){
   const old=join(staticDir,"base."+suffix);
   const result=JSON.parse(run(process.env.AIP_BASELINE_BIN,["service","gen",f.appPath,"--wire",wire,"--lang",lang,"--sdk-import","@aip/sdk","--out",old],{cwd:staticDir}));
   assert.equal(result.fingerprint,f.fingerprint);assert.deepEqual(readFileSync(old),readFileSync(join(staticDir,"binding."+suffix)));
  }
  const genBad=(args)=>run(binary,["service","gen",f.appPath,"--wire",wire,...args],{cwd:staticDir,allowFail:true});
  const badTs=genBad(["--window-requests","--binding-import","binding","--out",join(staticDir,"unneeded.ts")]);assert.notEqual(badTs.status,0);assert.match(badTs.stdout+badTs.stderr,/BINDING_SCOPE/);
  const noImport=genBad(["--lang","python","--window-requests","--out",out]);assert.notEqual(noImport.status,0);
  const combination=genBad(["--lang","python","--window-requests","--aggregate-requests","--binding-import","binding","--out",out]);assert.notEqual(combination.status,0);
  const conflict=genBad(["--lang","python","--window-requests","--binding-import","binding","--out",join(staticDir,"binding.py")]);assert.notEqual(conflict.status,0);assert.match(conflict.stdout+conflict.stderr,/OUTPUT_CONFLICT/);
  assert.deepEqual(readFileSync(out),expectedSource);
  const installed=JSON.parse(run(process.env.AIP_WINDOW_PROBE_PYTHON,["-I","-c",`
import json, os, sys
sys.path.insert(0, os.environ["BINDING_DIR"])
import aip_sdk, typed_window
assert "site-packages" in aip_sdk.__file__, aip_sdk.__file__
client=aip_sdk.connect(os.environ["AIP_BASE"],os.environ["AIP_TOKEN"],typed_window.CONTRACT_FINGERPRINT)
data=json.loads(os.environ["QUERIES"])
def execute(q):
 q=dict(q)
 if "rankAtMost" in q: q["rank_at_most"]=q.pop("rankAtMost")
 return [{**r,"id":str(r["id"]),"sector":None if r["sector"] is None else str(r["sector"])} for r in typed_window.window_event(client,**q)]
refused=[]
for query in data["invalid"]:
 try: execute(query); refused.append("unexpected success")
 except aip_sdk.AipError as e: refused.append(e.code)
print(json.dumps({"valid":[execute(q) for q in data["valid"]],"refused":refused}))
`],{cwd:staticDir,env:{BINDING_DIR:staticDir,AIP_BASE:f.base,AIP_TOKEN:f.tokens.analyst,QUERIES:JSON.stringify({valid,invalid})}}));
  assert.deepEqual(installed.valid,expected);assert.deepEqual(installed.refused,Array(6).fill("WIRE.BAD_VALUE"));
  const literal=wire==="safe"?"1":'"1"';
  const tsHead='import {connect} from "@aip/sdk";\nimport {contract} from "./binding.js";\nconst client=connect("http://127.0.0.1:1","unused",contract);\n';
  const tsValid=[
   'client.window("Event",{window:["top","running"],partition:{sector:null,label:"a"},rankAtMost:{top:2}});',
   'client.window("Event",{window:["top","running"],partition:{sector:'+literal+',label:null},rankAtMost:{top:2}});'
  ];
  const tsInvalid=[
   'client.window("Event",{window:["top","running"],partition:{notDeclared:"a"}});',
   'client.window("Event",{window:["top","running"],partition:{sector:["bad"]}});',
   'client.window("Event",{window:["top","running"],partition:{label:7}});',
   'client.window("Event",{window:["top","running"],rankAtMost:{running:1}});',
   'client.window("Event",{window:["top","running"],rankAtMost:{notDeclared:1}});',
   'client.window("Event",{window:["top","running"],rankAtMost:{top:"2"}});'
  ];
  writeFileSync(join(staticDir,"valid.ts"),tsHead+tsValid.join("\n")+"\n");
  writeFileSync(join(staticDir,"invalid.ts"),tsHead+tsInvalid.join("\n")+"\n");
  const ts=(file)=>run(process.env.AIP_WINDOW_PROBE_TSC,["--strict","--noEmit","--target","ES2022","--module","NodeNext","--moduleResolution","NodeNext","--skipLibCheck","--types","node","--typeRoots",process.env.AIP_WINDOW_PROBE_NODE_TYPES,"--pretty","false",file],{cwd:staticDir,allowFail:true});
  const tsOk=ts("valid.ts"),tsBad=ts("invalid.ts");assert.equal(tsOk.status,0,tsOk.stdout+tsOk.stderr);assert.notEqual(tsBad.status,0);
  const tsLines=[...new Set([...((tsBad.stdout+tsBad.stderr).matchAll(/invalid\.ts\((\d+),\d+\): error TS/g))].map(m=>Number(m[1])))].sort((a,b)=>a-b);
  assert.deepEqual(tsLines,[4,5,6,7,8,9],tsBad.stdout+tsBad.stderr);
  const pyHead='from aip_sdk import connect\nfrom binding import CONTRACT_FINGERPRINT, window_event\nclient=connect("http://127.0.0.1:1","unused",CONTRACT_FINGERPRINT)\n';
  const pyValid=[
   'window_event(client,window=["top","running"],partition={"sector":None,"label":"a"},rank_at_most={"top":2})',
   'window_event(client,window=["top","running"],partition={"sector":'+literal+',"label":None},rank_at_most={"top":2})'
  ];
  const pyInvalidAccepted=[
   'window_event(client,window=["top","running"],partition={"notDeclared":"a"})',
   'window_event(client,window=["top","running"],partition={"sector":["bad"]})',
   'window_event(client,window=["top","running"],partition={"label":7})',
   'window_event(client,window=["top","running"],rank_at_most={"running":1})',
   'window_event(client,window=["top","running"],rank_at_most={"notDeclared":1})'
  ];
  writeFileSync(join(staticDir,"valid.py"),pyHead+pyValid.join("\n")+"\n");
  writeFileSync(join(staticDir,"invalid_accepted.py"),pyHead+pyInvalidAccepted.join("\n")+"\n");
  writeFileSync(join(staticDir,"control.py"),pyHead+'window_event(client,window=["top","running"],rank_at_most={"top":"2"})\n');
  const mypy=file=>run(process.env.AIP_WINDOW_PROBE_MYPY,["--strict","--no-incremental","--follow-imports=silent","--python-executable",process.env.AIP_WINDOW_PROBE_PYTHON,"--show-error-codes",file],{cwd:staticDir,allowFail:true});
  const pyOk=mypy("valid.py"),pyBad=mypy("invalid_accepted.py"),pyControl=mypy("control.py");
  assert.equal(pyOk.status,0,pyOk.stdout+pyOk.stderr);
  assert.equal(pyBad.status,0,pyBad.stdout+pyBad.stderr);
  const sidePrelude=pyHead.replace("from binding import CONTRACT_FINGERPRINT, window_event","from typed_window import CONTRACT_FINGERPRINT, window_event; from binding import SectorId");
  const sideValid=[pyValid[0],pyValid[1].replace('{"sector":'+literal,'{"sector":SectorId('+literal+')')];
  writeFileSync(join(staticDir,"typed_valid.py"),sidePrelude+sideValid.join("\n")+"\n");
  writeFileSync(join(staticDir,"typed_invalid.py"),sidePrelude+[...pyInvalidAccepted,'window_event(client,window=["top","running"],rank_at_most={"top":"2"})'].join("\n")+"\n");
  const typedOk=mypy("typed_valid.py"),typedBad=mypy("typed_invalid.py");
  assert.equal(typedOk.status,0,typedOk.stdout+typedOk.stderr);
  assert.equal(typedBad.status,1,typedBad.stdout+typedBad.stderr);
  const typedLines=[...new Set([...typedBad.stdout.matchAll(/^typed_invalid\.py:(\d+): error:/gm)].map(m=>Number(m[1])))].sort((a,b)=>a-b);
  assert.deepEqual(typedLines,[4,5,6,7,8,9],typedBad.stdout);
  assert.notEqual(pyControl.status,0);assert.match(pyControl.stdout+pyControl.stderr,/control\.py:4: error:/);
  console.log(JSON.stringify({wire,fingerprint:f.fingerprint,validRows:expected,invalidNative:py.refused,typescriptRejectedLines:tsLines,pythonWrongRequestsAcceptedStatically:pyInvalidAccepted.length,pythonControlRejected:true,typedSidecarRejectedLines:typedLines,typedDiagnostics:typedBad.stdout+typedBad.stderr,baselineNormalByteIdentical:["ts","python"],installedNative:true,tsInvalidDiagnostics:tsBad.stdout+tsBad.stderr,pythonAcceptedDiagnostic:pyBad.stdout+pyBad.stderr,pythonControlDiagnostic:pyControl.stdout+pyControl.stderr}));
 }finally{await f.stop();}
});
