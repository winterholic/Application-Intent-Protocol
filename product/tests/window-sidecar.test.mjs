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

for(const wire of ["decimal","safe"])test("typed window rankings respect positivity and captured request cap ("+wire+")",{timeout:120000},()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-window-ranking-"));
 try{
  const app=join(dir,"app.aip");writeFileSync(app,source);
  const sdk=process.env.AIP_INSTALLED_TS_SDK || join(root,"product/sdk/index.ts");
  for(const args of [["--lang","python","--out",join(dir,"binding.py")],["--lang","python","--window-requests","--binding-import","binding","--out",join(dir,"windows.py")],["--lang","ts","--sdk-import",sdk,"--out",join(dir,"binding.ts")]])ok(invoke(binary,["service","gen",app,"--wire",wire,...args],dir));
  const ts=`import assert from 'node:assert/strict';
import {connect} from ${JSON.stringify(sdk)};
import {contract,contractFingerprint} from './binding.ts';
for(const invalid of [0,-1,3]) {
  let rank=invalid,calls=0;
  const cap={top:2};
  const transport=async(url,init)=>{
    if(new URL(url).pathname==='/session')return new Response(JSON.stringify({ok:true,principal:{actorId:'1'},remainingMs:60000}));
    calls++;assert.equal(JSON.parse(init.body).query.rankAtMost.top,2);
    cap.top=999; // A caller's mutation during I/O cannot replace the captured cap.
    return new Response(JSON.stringify({ok:true,contractFingerprint,rows:[{top:rank}],deps:['Event'],maxAgeMs:60000}));
  };
  const c=connect('http://aip.test','fixture',contract,transport);
  await assert.rejects(c.window('Event',{window:['top'],rankAtMost:cap}),{code:'CLIENT.PROTOCOL_ERROR'});
  assert.equal(calls,1);rank=2;cap.top=2;
  assert.deepEqual((await c.window('Event',{window:['top'],rankAtMost:cap})).rows,[{top:2}]);
  assert.equal(calls,2);cap.top=2;
  assert.deepEqual((await c.window('Event',{window:['top'],rankAtMost:cap})).rows,[{top:2}]);
  assert.equal(calls,2); // Valid retry, not the earlier malformed set, is cacheable.
}
for(const [rows,options,accepted] of [[[{top:0}],{window:['top']},false],[[{top:8}],{window:['top']},true],[[{top:1},{top:2},{top:2},{top:4}],{window:['top']},true],[[{top:2},{top:2}],{window:['top'],rankAtMost:{top:2}},true],[[{running:'-1.50'}],{window:['running']},true]]) {
 const transport=async(url)=>new Response(JSON.stringify(new URL(url).pathname==='/session'?{ok:true,principal:{actorId:'1'},remainingMs:60000}:{ok:true,contractFingerprint,rows,deps:['Event'],maxAgeMs:0}));
 const c=connect('http://aip.test','fixture',contract,transport);
 if(accepted)assert.deepEqual((await c.window('Event',options)).rows,rows);else await assert.rejects(c.window('Event',options),{code:'CLIENT.PROTOCOL_ERROR'});
}
`;
  writeFileSync(join(dir,"probe.mjs"),ts);ok(invoke(process.execPath,["probe.mjs"],dir));
  const py=`import json
from aip_sdk import AipError,connect
from binding import CONTRACT_FINGERPRINT, window_event as legacy_window
from windows import window_event
for invalid in (0,-1,3):
    rank=invalid
    calls=[]
    cap={'top':2}
    def transport(url,headers,body,timeout):
        if url.endswith('/session'):return json.dumps({'ok':True,'principal':{'actorId':'1'},'remainingMs':60000})
        calls.append(json.loads(body));assert calls[-1]['query']['rankAtMost']['top']==2
        cap['top']=999
        return json.dumps({'ok':True,'contractFingerprint':CONTRACT_FINGERPRINT,'rows':[{'top':rank}],'deps':['Event'],'maxAgeMs':60000})
    c=connect('http://aip.test','fixture',CONTRACT_FINGERPRINT,transport=transport)
    try:window_event(c,window=['top'],rank_at_most=cap);raise AssertionError('accepted malformed rank')
    except AipError as e:assert e.code=='CLIENT.PROTOCOL_ERROR'
    assert len(calls)==1
    rank=2;cap['top']=2
    assert window_event(c,window=['top'],rank_at_most=cap)==[{'top':2}] and len(calls)==2
    rank=invalid;cap['top']=2
    # Frozen default Python generator remains unchanged; this is opt-in.
    assert legacy_window(c,window=['top'],rank_at_most=cap)==[{'top':invalid}]
for rows,options,accepted in [([{'top':0}],{'window':['top']},False),([{'top':8}],{'window':['top']},True),([{'top':1},{'top':2},{'top':2},{'top':4}],{'window':['top']},True),([{'top':2},{'top':2}],{'window':['top'],'rank_at_most':{'top':2}},True),([{'running':'-1.50'}],{'window':['running']},True)]:
    def transport(url,headers,body,timeout):
        return json.dumps({'ok':True,'principal':{'actorId':'1'},'remainingMs':60000} if url.endswith('/session') else {'ok':True,'contractFingerprint':CONTRACT_FINGERPRINT,'rows':rows,'deps':['Event'],'maxAgeMs':0})
    c=connect('http://aip.test','fixture',CONTRACT_FINGERPRINT,transport=transport)
    if accepted: assert window_event(c,**options)==rows
    else:
        try:window_event(c,**options);raise AssertionError('accepted malformed rank')
        except AipError as e:assert e.code=='CLIENT.PROTOCOL_ERROR'
`;
  writeFileSync(join(dir,"probe.py"),py);ok(invoke(process.env.AIP_WINDOW_PROBE_PYTHON || "python3",["probe.py"],dir,{PYTHONPATH:pythonSdk}));
 }finally{rmSync(dir,{recursive:true,force:true});}
});
