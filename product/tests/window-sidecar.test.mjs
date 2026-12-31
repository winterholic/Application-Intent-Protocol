// The optional typed Python window request sidecar uses the same declared
// shape as the TypeScript binding; no server, DB or permission changes.
import assert from "node:assert/strict";
import {spawnSync} from "node:child_process";
import {mkdtempSync,readFileSync,rmSync,writeFileSync} from "node:fs";
import {tmpdir} from "node:os";
import {join,resolve} from "node:path";
import {test} from "node:test";
const root=resolve(import.meta.dirname,"../..");
const binary=resolve(process.env.AIP_BIN || resolve(root,process.env.CARGO_TARGET_DIR || "target","debug/aip"));
const pythonSdk=process.env.AIP_INSTALLED_PY_SDK || join(root,"product/python");
const env=Object.fromEntries(["PATH","HOME","TMPDIR","LANG","UV_OFFLINE"].filter(key=>process.env[key]!==undefined).map(key=>[key,process.env[key]]));
const mypy=process.env.AIP_MYPY ? [process.env.AIP_MYPY] : spawnSync("mypy",["--version"],{env,encoding:"utf8"}).status===0 ? ["mypy"] : ["uv","run","--no-project","--with","mypy==2.4.0","mypy"];
function invoke(program,args,cwd,extra={}){
 const r=spawnSync(program,args,{cwd,env:{...env,...extra},encoding:"utf8",timeout:120000,maxBuffer:8*1024*1024});assert.ifError(r.error);assert.equal(r.signal,null);return r;
}
function ok(r){assert.equal(r.status,0,r.stdout+r.stderr);return r.stdout;}
const source=`
enum SignalState { READY, DONE }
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
resource Signal {
 fields { id: Id; band: Int?; enabled: Bool; day: Date?; state: SignalState; score: Decimal(6,2)? }
 rows read when true
 expose read {
  select id,band,enabled,day,state,score
  sort id
  window subtotal = sum score partition band,enabled order score rows unbounded preceding
  window daily = avg score partition day,state order score rows 1 preceding
  budget { rows 20; depth 1; deadline 2s; cost 1000; windowRows 50 }
 }
}
resource Plain { fields { id: Id; title: Text } rows read when true expose read { select id,title; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } } }
`;
for(const wire of ["decimal","safe"])test("opt-in Python window sidecar statutory scalar and rank shape ("+wire+")",{timeout:120000},()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-window-sidecar-"));
 try{
  const app=join(dir,"app.aip");writeFileSync(app,source);
  const gen=(exe,args)=>invoke(exe,["service","gen",app,"--wire",wire,...args],dir);
  const normal=JSON.parse(ok(gen(binary,["--lang","python","--out",join(dir,"binding.py")])));
  const side=JSON.parse(ok(gen(binary,["--lang","python","--window-requests","--binding-import","binding","--out",join(dir,"window_types.py")])));
  assert.equal(side.fingerprint,normal.fingerprint);assert.equal(side.windowSidecarVersion,"aip-window-request-sidecar/1");assert.equal(side.scope,"local-definition");
  const normalBytes=readFileSync(join(dir,"binding.py")),sideBytes=readFileSync(join(dir,"window_types.py"));
  assert.match(sideBytes.toString(),/EventWindowPartition = TypedDict/);assert.match(sideBytes.toString(),/SignalWindowRankBounds = TypedDict\("SignalWindowRankBounds", \{\}, total=False\)/);
  assert.doesNotMatch(sideBytes.toString(),/PlainWindow/);
  for(const args of [
   ["--lang","python","--window-requests","--out",join(dir,"absent.py")],
   ["--lang","python","--window-requests","--binding-import","not.valid-name","--out",join(dir,"absent.py")],
   ["--lang","python","--window-requests","--write-requests","--binding-import","binding","--out",join(dir,"absent.py")],
   ["--lang","python","--window-requests","--read-only","--binding-import","binding","--out",join(dir,"absent.py")],
   ["--lang","python","--window-requests","--binding-import","binding","--out",join(dir,"binding.py")],
   ["--lang","python","--window-requests","--binding-import","selfside","--out",join(dir,"selfside.py")],
   ["--window-requests","--binding-import","binding","--out",join(dir,"absent.ts")]
  ])assert.notEqual(gen(binary,args).status,0,args.join(" "));
  assert.deepEqual(readFileSync(join(dir,"binding.py")),normalBytes);
  assert.deepEqual(readFileSync(join(dir,"window_types.py")),sideBytes);
  if(process.env.AIP_BASELINE_BIN){
   const old=JSON.parse(ok(gen(process.env.AIP_BASELINE_BIN,["--lang","python","--out",join(dir,"old.py")])));
   assert.equal(old.fingerprint,normal.fingerprint);assert.deepEqual(readFileSync(join(dir,"old.py")),normalBytes);
  }
  const head='from aip_sdk import Client\nfrom binding import SectorId\nfrom window_types import window_event, window_signal\ndef probe(client: Client, sector: SectorId) -> None:\n';
  const good=[
   'window_event(client,window=["top","running"],partition={"sector":sector,"label":None},rank_at_most={"top":2})',
   'window_event(client,window=["top"],partition={"sector":None},rank_at_most={})',
   'window_event(client,window=["running"])',
   'window_signal(client,window=["subtotal"],partition={"band":None,"enabled":True})',
   'window_signal(client,window=["daily"],partition={"day":"2026-12-31","state":"READY"})',
   'window_signal(client,window=["daily"],partition={"day":None,"state":"DONE"},rank_at_most={})'
  ];
  const bad=[
   'window_event(client,window=["top"],partition={"unknown":"x"})',
   'window_event(client,window=["top"],partition={"sector":'+(wire==="safe"?'"1"':'1')+'})',
   'window_event(client,window=["top"],partition={"label":7})',
   'window_event(client,window=["top","running"],rank_at_most={"running":2})',
   'window_event(client,window=["top"],rank_at_most={"top":"2"})',
   'window_event(client,window=["top"],rank_at_most={"unknown":2})',
   'window_signal(client,window=["subtotal"],partition={"band":"3"})',
   'window_signal(client,window=["subtotal"],partition={"enabled":"true"})',
   'window_signal(client,window=["daily"],partition={"day":7})',
   'window_signal(client,window=["daily"],partition={"state":"UNKNOWN"})',
   'window_signal(client,window=["daily"],rank_at_most={"daily":1})'
  ];
  writeFileSync(join(dir,"ok.py"),head+good.map(s=>"    "+s).join("\n")+"\n");
  writeFileSync(join(dir,"bad.py"),head+bad.map(s=>"    "+s).join("\n")+"\n");
  const args=[...mypy.slice(1),"--strict","--follow-imports=silent","--no-incremental","--cache-dir",join(dir,"mypy-cache")];
  const extra={MYPYPATH:pythonSdk};
  ok(invoke(mypy[0],[...args,"binding.py","window_types.py","ok.py"],dir,extra));
  const refusal=invoke(mypy[0],[...args,"bad.py"],dir,extra);assert.equal(refusal.status,1,refusal.stdout+refusal.stderr);
  const lines=[...new Set([...refusal.stdout.matchAll(/^bad\.py:(\d+): error:/gm)].map(m=>Number(m[1])))].sort((a,b)=>a-b);
  assert.deepEqual(lines,bad.map((_,index)=>head.split("\n").length+index),refusal.stdout);
  // Fingerprint binding mismatch refuses import without parsing user data.
  writeFileSync(join(dir,"binding.py"),'CONTRACT_FINGERPRINT = "not-the-contract"\n');
  const interpreter=process.env.AIP_WINDOW_PROBE_PYTHON || "python3";
  const mismatched=invoke(interpreter,["-c","import window_types"],dir,{PYTHONPATH:pythonSdk});
  assert.notEqual(mismatched.status,0);assert.match(mismatched.stderr,/Window request sidecar and binding fingerprint differ/);
 }finally{rmSync(dir,{recursive:true,force:true});}
});
