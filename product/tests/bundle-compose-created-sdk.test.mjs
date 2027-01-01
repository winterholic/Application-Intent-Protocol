// SDK companion to the exact ordinary-compose-created-target native fixture.
// Both selected wire modes use the actual generated binding and a neutral
// injected transport for request/receipt ownership. The paired server tests
// separately execute the transaction in the ordinary database adapters.
import assert from "node:assert/strict";
import {spawnSync} from "node:child_process";
import {mkdtempSync,readFileSync,rmSync,writeFileSync} from "node:fs";
import {tmpdir} from "node:os";
import {join,resolve} from "node:path";
import {test} from "node:test";

const root=resolve(import.meta.dirname,"../..");
const app=join(root,"product/tests/fixtures/ordinary-compose-created-target/app.aip");
const binary=resolve(process.env.AIP_BIN || resolve(root,process.env.CARGO_TARGET_DIR || "target","debug/aip"));
const sdk=process.env.AIP_INSTALLED_TS_SDK || join(root,"product/sdk/index.ts");
const pythonSdk=process.env.AIP_INSTALLED_PY_SDK || join(root,"product/python");
const tsc=process.env.AIP_TSC || join(root,"product/sdk-toolchain/node_modules/.bin/tsc");
const typeRoots=process.env.AIP_TS_TYPE_ROOTS || join(root,"product/sdk-toolchain/node_modules/@types");
const env=Object.fromEntries(["PATH","HOME","TMPDIR","LANG"].filter(key=>process.env[key]!==undefined).map(key=>[key,process.env[key]]));
function invoke(program,args,cwd,extra={}){
  const r=spawnSync(program,args,{cwd,env:{...env,...extra},encoding:"utf8",timeout:120000,maxBuffer:8*1024*1024});
  assert.ifError(r.error);assert.equal(r.signal,null);return r;
}
function good(r){ assert.equal(r.status,0,r.stdout+"\n"+r.stderr); return r.stdout; }

for(const wire of ["decimal","safe"]){
  test("bundle-created target typed builder and exact cross-SDK receipt ("+wire+")",()=>{
    const dir=mkdtempSync(join(tmpdir(),"aip-created-compose-sdk-"));
    try{
      const generation=(lang,out)=>invoke(binary,["service","gen",app,"--wire",wire,"--lang",lang,"--sdk-import",sdk,"--out",out],dir);
      const ts=JSON.parse(good(generation("ts",join(dir,"binding.ts"))));
      const py=JSON.parse(good(generation("python",join(dir,"binding.py"))));
      assert.equal(py.fingerprint,ts.fingerprint);
      const id=wire==="decimal"?'"1"':"1";
      const intake=wire==="decimal"?'"2"':"2";
      const other=wire==="decimal"?'"3"':"3";
      const pre=`import {connect} from ${JSON.stringify(sdk)};
import {contract} from "./binding.ts";
import type {Id} from "./binding.ts";
const client=connect("http://aip.invalid",null,contract);
const trayId: Id<"Tray">=${id};
`;
      const goodLines=[
        'client.bundle({atomic:[{create:"Tray",values:{label:"draft",published:false}},{compose:"Tray",targets:{created:0},steps:[{transition:"relabel",values:{label:"ready"}},{transition:"publish"}]}]});',
        'client.bundle(b=>{const tray=b.create("Tray",{label:"draft",published:false});b.compose({compose:"Tray",targets:tray,steps:[{transition:"relabel",values:{label:"ready"}},{transition:"publish"}]});});',
        'client.compose({compose:"Tray",targets:{ids:[trayId]},steps:[{transition:"publish"}]});',
        'client.bundle(b=>{b.compose({compose:"Tray",targets:{ids:[trayId]},steps:[{transition:"publish"}]});});',
      ];
      const badLines=[
        'client.compose({compose:"Tray",targets:{created:0},steps:[{transition:"publish"}]});',
        'client.bundle({atomic:[{compose:"Tray",targets:{ids:[trayId],created:0},steps:[{transition:"publish"}]}]});',
        'client.bundle({atomic:[{compose:"Tray",targets:{created:"0"},steps:[{transition:"publish"}]}]});',
        'client.bundle(b=>{const marker=b.create("Marker",{label:"wrong"});b.compose({compose:"Tray",targets:marker,steps:[{transition:"publish"}]});});',
        'client.bundle(b=>{const tray=b.create("Tray",{label:"draft",published:false});b.compose({compose:"Tray",targets:tray,steps:[{transition:"relabel",values:{}}]});});',
      ];
      writeFileSync(join(dir,"good.ts"),pre+goodLines.join("\n")+"\n");
      writeFileSync(join(dir,"bad.ts"),pre+badLines.join("\n")+"\n");
      const typeArgs=["--noEmit","--strict","--target","esnext","--module","nodenext","--moduleResolution","nodenext","--allowImportingTsExtensions","--typeRoots",typeRoots,"--types","node"];
      good(invoke(tsc,[...typeArgs,"good.ts"],dir));
      const rejected=invoke(tsc,[...typeArgs,"bad.ts"],dir);
      assert.notEqual(rejected.status,0);
      const lines=[...new Set([...rejected.stdout.matchAll(/^bad\.ts\((\d+),\d+\): error TS\d+:/gm)].map(m=>Number(m[1])))].sort((a,b)=>a-b);
      assert.deepEqual(lines,badLines.map((_,i)=>pre.split("\n").length+i),rejected.stdout);
      // Existing normal create-item source type limitations are not widened
      // here; the full ordinary raw wire lifecycle below is a runtime receipt
      // test, while the generated static checks above cover nested patch/fixed
      // steps and the existing IDs-only standalone shape.
      const runtime=`import assert from "node:assert/strict";
import {connect,WriteUnsettled} from ${JSON.stringify(sdk)};
import {contract,contractFingerprint} from "./binding.ts";
const tray=${id},intake=${intake},other=${other};
const create={create:"Tray",values:{label:"draft",published:false}} as const;
const compose={compose:"Tray",targets:{created:0},steps:[{transition:"relabel",values:{label:"ready"}},{create:"Intake",values:{tray:{item:""},label:{item:"label"}}},{transition:"publish"}]} as const;
const request={atomic:[create,compose]} as const;
const receipt={ok:true,contractFingerprint,applied:[{changed:[tray],unchanged:[]},{changed:[tray],unchanged:[]}],created:[{resource:"Tray",id:tray},{resource:"Intake",id:intake}],tags:["Tray","Intake"],ops:[{kind:"create",applied:[0,0],created:[0,1]},{kind:"compose",applied:[0,2],created:[1,2]}]};
function fixture(initial: unknown){
  let current=initial;
  const calls: unknown[]=[];
  const fetcher: typeof fetch=async(url,init)=>{
    const path=new URL(String(url)).pathname;
    if(path==="/session") return new Response(JSON.stringify({ok:true,principal:{actorId:"1"},remainingMs:60000}));
    assert.equal(path,"/apply");calls.push(JSON.parse(String(init?.body)));
    return new Response(JSON.stringify(current));
  };
  return {client:connect("http://aip.invalid","fixture",contract,fetcher),calls,set(v:unknown){current=v;}};
}
const raw=fixture(receipt);
assert.equal((await raw.client.bundle(request as any,{key:"raw",retries:0})).ok,true);
assert.deepEqual(raw.calls,[{key:"raw",request}]);
const builderRequest={atomic:[create,{compose:"Tray",targets:{created:0},steps:[{transition:"relabel",values:{label:"ready"}},{transition:"publish"}]}]};
const builderReceipt={...receipt,created:[receipt.created[0]],tags:["Tray"],ops:[receipt.ops[0],{kind:"compose",applied:[0,2],created:[1,1]}]};
const builder=fixture(builderReceipt);
assert.equal((await builder.client.bundle(b=>{
  const handle=b.create("Tray",{label:"draft",published:false});
  b.compose({compose:"Tray",targets:handle,steps:[{transition:"relabel",values:{label:"ready"}},{transition:"publish"}]});
},{key:"builder",retries:0})).ok,true);
assert.deepEqual(builder.calls,[{key:"builder",request:builderRequest}]);
const invalidBuilder=fixture(receipt);
let former: unknown;
await assert.rejects(invalidBuilder.client.bundle(b=>{
  former=b.create("Tray",{label:"draft",published:false});throw new Error("ordinary aborted builder");
}),/ordinary aborted builder/u);
for(const build of [
  (b:any)=>b.compose({compose:"Tray",targets:{created:0},steps:[{transition:"publish"}]}),
  (b:any)=>b.compose({compose:"Tray",targets:former,steps:[{transition:"publish"}]}),
  (b:any)=>{const marker=b.create("Marker",{label:"wrong"});b.compose({compose:"Tray",targets:marker,steps:[{transition:"publish"}]});},
]) await assert.rejects(invalidBuilder.client.bundle(build),{code:"CLIENT.PROTOCOL_ERROR"});
assert.deepEqual(invalidBuilder.calls,[]);

for(const malformed of [
  {...receipt,created:[{resource:"Tray",id:null},receipt.created[1]]},
  {...receipt,created:[{resource:"Marker",id:tray},receipt.created[1]]},
  {...receipt,applied:[{changed:[other],unchanged:[]},receipt.applied[1]]},
  {...receipt,applied:[{changed:[tray,other],unchanged:[]},receipt.applied[1]]},
  {...receipt,ops:[receipt.ops[0],{kind:"compose",applied:[0,1],created:[1,2]}]},
  {...receipt,created:[receipt.created[0]]},
]){
  const f=fixture(malformed);
  await assert.rejects(f.client.bundle(request as any,{key:"same-key",retries:0}),e=>e instanceof WriteUnsettled&&e.key==="same-key");
  f.set(receipt);
  const replay=await f.client.retryPending();
  assert.equal(replay.length,1);assert.equal(replay[0].ok,true);assert.equal(replay[0].key,"same-key");
  assert.deepEqual(f.calls,[{key:"same-key",request},{key:"same-key",request}]);
}
for(const bad of [
  {atomic:[compose,create]},
  {atomic:[create,{...compose,targets:{created:1}}]},
  {atomic:[create,{...compose,targets:{created:0,ids:[tray]}}]},
  {atomic:[create,{...compose,targets:{created:0,other:1}}]},
]){
  const f=fixture(receipt);
  await assert.rejects(f.client.bundle(bad as any,{key:"invalid-target",retries:0}),e=>e instanceof WriteUnsettled);
  assert.equal(f.calls.length,1);
}
const wrongResource=fixture({...receipt,created:[{resource:"Marker",id:tray},receipt.created[1]]});
await assert.rejects(wrongResource.client.bundle({atomic:[{create:"Marker",values:{label:"wrong"}},compose]} as any,{key:"wrong-resource",retries:0}),e=>e instanceof WriteUnsettled);
assert.equal(wrongResource.calls.length,1);
const standalone=fixture({...receipt,created:[receipt.created[1]],ops:undefined});
await assert.rejects(standalone.client.compose(compose as any,{key:"invalid-standalone",retries:0}),e=>e instanceof WriteUnsettled);
assert.equal(standalone.calls.length,1);
`;
      writeFileSync(join(dir,"runtime.ts"),runtime);
      writeFileSync(join(dir,"package.json"),'{"type":"module"}\n');
      good(invoke(process.execPath,["--experimental-strip-types","runtime.ts"],dir));

      const pyRuntime=`import json
from aip_sdk import connect, WriteUnsettled
from binding import CONTRACT_FINGERPRINT
tray=${id}
intake=${intake}
other=${other}
create={"create":"Tray","values":{"label":"draft","published":False}}
compose={"compose":"Tray","targets":{"created":0},"steps":[{"transition":"relabel","values":{"label":"ready"}},{"create":"Intake","values":{"tray":{"item":""},"label":{"item":"label"}}},{"transition":"publish"}]}
request={"atomic":[create,compose]}
receipt={"ok":True,"contractFingerprint":CONTRACT_FINGERPRINT,"applied":[{"changed":[tray],"unchanged":[]},{"changed":[tray],"unchanged":[]}],"created":[{"resource":"Tray","id":tray},{"resource":"Intake","id":intake}],"tags":["Tray","Intake"],"ops":[{"kind":"create","applied":[0,0],"created":[0,1]},{"kind":"compose","applied":[0,2],"created":[1,2]}]}
def fixture(initial):
    holder=[initial]
    calls=[]
    def transport(url, headers, body, timeout):
        if url.endswith("/session"):
            return json.dumps({"ok":True,"principal":{"actorId":"1"},"remainingMs":60000})
        assert url.endswith("/apply")
        calls.append(json.loads(body))
        return json.dumps(holder[0])
    return connect("http://aip.invalid","fixture",CONTRACT_FINGERPRINT,transport=transport),calls,holder
c,calls,_=fixture(receipt)
assert c.bundle(request["atomic"],key="raw",retries=0)["ok"]
assert calls==[{"key":"raw","request":request}]
for malformed in (
    {**receipt,"created":[{"resource":"Tray","id":None},receipt["created"][1]]},
    {**receipt,"created":[{"resource":"Marker","id":tray},receipt["created"][1]]},
    {**receipt,"applied":[{"changed":[other],"unchanged":[]},receipt["applied"][1]]},
    {**receipt,"applied":[{"changed":[tray,other],"unchanged":[]},receipt["applied"][1]]},
    {**receipt,"ops":[receipt["ops"][0],{"kind":"compose","applied":[0,1],"created":[1,2]}]},
    {**receipt,"created":[receipt["created"][0]]},
):
    c,calls,holder=fixture(malformed)
    try:
        c.bundle(request["atomic"],key="same-key",retries=0)
        raise AssertionError("impossible receipt settled")
    except WriteUnsettled as failure:
        assert failure.key=="same-key" and c.pending()==["same-key"]
    holder[0]=receipt
    replay=c.retry_pending()
    assert len(replay)==1 and replay[0]["ok"] and replay[0]["key"]=="same-key"
    assert c.pending()==[]
    assert calls==[{"key":"same-key","request":request},{"key":"same-key","request":request}]
for malformed in (
    {"atomic":[compose,create]},
    {"atomic":[create,{**compose,"targets":{"created":1}}]},
    {"atomic":[create,{**compose,"targets":{"created":0,"ids":[tray]}}]},
    {"atomic":[create,{**compose,"targets":{"created":0,"other":1}}]},
):
    c,calls,_=fixture(receipt)
    try:
        c.bundle(malformed["atomic"],key="invalid-target",retries=0)
        raise AssertionError("impossible target settled")
    except WriteUnsettled:
        assert c.pending()==["invalid-target"] and len(calls)==1
c,calls,_=fixture({**receipt,"created":[{"resource":"Marker","id":tray},receipt["created"][1]]})
try:
    c.bundle([{"create":"Marker","values":{"label":"wrong"}},compose],key="wrong-resource",retries=0)
    raise AssertionError("cross-resource target settled")
except WriteUnsettled:
    assert c.pending()==["wrong-resource"] and len(calls)==1
c,calls,_=fixture({k:v for k,v in receipt.items() if k!="ops"})
try:
    c.apply(compose,key="invalid-standalone",retries=0)
    raise AssertionError("standalone target settled")
except WriteUnsettled:
    assert c.pending()==["invalid-standalone"] and len(calls)==1
`;
      writeFileSync(join(dir,"runtime.py"),pyRuntime);
      good(invoke("python3",["runtime.py"],dir,{PYTHONPATH:pythonSdk,PYTHONDONTWRITEBYTECODE:"1"}));
    }finally{rmSync(dir,{recursive:true,force:true});}
  });
}
