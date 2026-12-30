// RT-01/02/04: existing ordinary row queries and mutations, real network
// subscription across processes, no worker, external provider or app gateway.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { createInterface } from "node:readline";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { after, test } from "node:test";
import { binary, cleanupTemp, root, run, startFixture } from "../test-support/service-fixture.mjs";
import { pythonRun, sdkEntry, tsClient, until } from "./final-support.mjs";
import { connect } from "../sdk/index.ts";

const ORIGIN="http://127.0.0.1:39231";
class NativeTestWebSocket extends WebSocket {
  constructor(url){super(url,{headers:{Origin:ORIGIN}});}
}
const definition=`
resource Mechanic { fields { id: Id } rows read when true }
actor Mechanic
resource Bench {
  fields { id: Id; owner: Mechanic; label: Text(1..60) }
  rows read when owner = actor
  transition rename { from true; allow owner = actor; patch label }
  expose apply rename { target id; bulk maxRows 1 }
  expose read { select id,label; sort id; budget { rows 10; depth 1; deadline 2s; cost 1000 } }
}
resource RepairTicket {
  fields { id: Id; owner: Mechanic; bench: Bench; label: Text(1..60); progress: Int(0..20) }
  rows read when owner = actor
  transition advance { from progress < 20; allow owner = actor; to progress = progress + 1 }
  expose apply advance { target id; bulk maxRows 1 }
  expose read {
    select id,label,progress
    traverse bench { select id,label }
    sort id
    budget { rows 10; depth 2; deadline 2s; cost 1000 }
  }
}
`;
const seed="INSERT INTO ${S}.mechanic(id) VALUES (1),(2); INSERT INTO ${S}.bench(id,owner_id,label) VALUES (10,1,'Wood bench'),(20,2,'Metal bench'); INSERT INTO ${S}.repair_ticket(id,owner_id,bench_id,label,progress) VALUES (101,1,10,'Lamp',1),(102,1,10,'Shelf',0),(201,2,20,'Clock',2);";
const query={read:"RepairTicket",select:["id","label","progress",{bench:{select:["id","label"]}}],sort:[{field:"id",dir:"asc"}]};
after(cleanupTemp);

function pythonSubscriber(f,token,query){
  const script=`
import json,os,sys
sys.path.insert(0,sys.argv[1]);sys.path.insert(0,sys.argv[2])
from aip_sdk import connect,AipError,validate_read_rows
import binding
client=connect(os.environ["BASE"],os.environ["TOKEN"],binding.CONTRACT_FINGERPRINT)
query=json.loads(os.environ["QUERY"])
def validate(query,rows):
    validate_read_rows(rows,query,binding.READ_DESCRIPTORS,binding.ID_WIRE)
    return True
stream=client.subscribe_read(query,validate_rows=validate)
try:
    for frame in stream: print(json.dumps(frame),flush=True)
except AipError as error:
    print(json.dumps({"error":error.code,"retry":error.retry}),flush=True)
finally:
    stream.close()
`;
  const child=spawn("python3",["-I","-u","-c",script,join(root,"product/python"),f.dir],{env:{PATH:process.env.PATH,BASE:f.base,TOKEN:f.tokens[token],QUERY:JSON.stringify(query)},stdio:["ignore","pipe","pipe"]});
  const frames=[];let stderr="";
  child.stderr.setEncoding("utf8");child.stderr.on("data",part=>stderr+=part);
  const lines=createInterface({input:child.stdout});lines.on("line",line=>frames.push(JSON.parse(line)));
  return {frames,child,get stderr(){return stderr;},
    async frame(index){await until("python subscription frame "+index,()=>frames.length>index||child.exitCode!==null,{tries:80,ms:50});assert.ok(frames.length>index,stderr);return frames[index];},
    async close(){if(child.exitCode===null&&child.signalCode===null){const done=once(child,"exit");child.kill("SIGTERM");await done;}lines.close();},
  };
}
function bounded(promise,label){
  let timeout;
  return Promise.race([promise,new Promise((_,reject)=>{timeout=setTimeout(()=>reject(new Error("timed out "+label)),8000);})]).finally(()=>clearTimeout(timeout));
}
async function next(iter,label){const value=await bounded(iter.next(),label);assert.equal(value.done,false,label);return value.value;}

for(const wire of ["decimal","safe"])test(`ordinary generated repair-board SSE and WebSocket (${wire})`,{timeout:120000},async()=>{
  const f=await startFixture({definition,seed,wire,actors:{first:1,second:2},sdkImport:sdkEntry,
    config:{allowed_origins:[ORIGIN],realtime:{query_poll_ms:100},limits:{per_principal_realtime:2}}});
  const aAbort=new AbortController(),bAbort=new AbortController(),freshAbort=new AbortController();
  let extra,py,aStream,bStream,fresh;
  try{
    const id=n=>wire==="safe"?n:String(n);
    const row=(n,label,progress,bench,benchLabel)=>({id:id(n),label,progress,bench:{id:id(bench),label:benchLabel}});
    const aInitial=[row(101,"Lamp",1,10,"Wood bench"),row(102,"Shelf",0,10,"Wood bench")];
    const bInitial=[row(201,"Clock",2,20,"Metal bench")];
    const a=await tsClient(f,"first"),b=await tsClient(f,"second");
    assert.deepEqual((await a.read(query)).rows,aInitial);
    assert.equal(a.cache.size(),1);
    assert.deepEqual((await b.read(query)).rows,bInitial);
    assert.equal(b.cache.size(),1);
    extra=await f.addInstance();
    const {contract}=await import(join(f.dir,"binding.ts"));
    const writerA=connect(extra.base,f.tokens.first,contract),writerB=connect(extra.base,f.tokens.second,contract);
    py=pythonSubscriber(f,"first",query);
    aStream=a.subscribeRead(query,aAbort.signal);
    bStream=b.subscribeReadWebSocket(query,{signal:bAbort.signal,WebSocket:NativeTestWebSocket});
    const [firstA,firstB,pythonFirst]=await Promise.all([next(aStream,"A snapshot"),next(bStream,"B WS snapshot"),py.frame(0)]);
    assert.deepEqual(firstA,{type:"snapshot",rows:aInitial});
    assert.deepEqual(firstB,{type:"snapshot",rows:bInitial});
    assert.deepEqual(pythonFirst,{type:"snapshot",rows:aInitial});
    assert.equal(a.cache.size(),0,"valid subscription snapshot invalidates ordinary cache, not stores rows");
    assert.equal(b.cache.size(),0,"valid WebSocket snapshot also invalidates ordinary cache");
    // Two active connections for the same principal are allowed by this
    // fixture's partial override; a third is typed-refused while B stays live.
    const third=a.subscribeRead(query);
    try{
      await assert.rejects(bounded(third.next(),"per-principal stream admission"),error=>error.code==="WIRE.SERVER_BUSY");
    }finally{await third.return()}

    // A remains unchanged while B writes via a separate actual service.
    // No synthetic realtime provider or custom application gateway is involved.
    let seenA=false;
    const pendingA=aStream.next().then(value=>{seenA=true;return value});
    pendingA.catch(()=>{});
    const writeB=await writerB.apply({apply:"RepairTicket.advance",target:{ids:[id(201)]}},{key:"other-board-update"});
    assert.equal(writeB.ok,true,JSON.stringify(writeB));
    const bUpdated=[row(201,"Clock",3,20,"Metal bench")];
    assert.deepEqual(await next(bStream,"B change"),{type:"changed",rows:bUpdated});
    await delay(650);
    assert.equal(seenA,false,"no unchanged or foreign snapshot");
    assert.equal(py.frames.length,1,"Python sees no foreign snapshot");
    let seenB=false;
    const pendingB=bStream.next().then(value=>{seenB=true;return value});
    pendingB.catch(()=>{});
    const changedA=await writerA.apply({apply:"Bench.rename",target:{ids:[id(10)]},values:{label:"New wood bench"}},{key:"rename-bench"});
    assert.equal(changedA.ok,true,JSON.stringify(changedA));
    const aUpdated=[row(101,"Lamp",1,10,"New wood bench"),row(102,"Shelf",0,10,"New wood bench")];
    const actualA=await bounded(pendingA,"A nested dependency change");
    assert.equal(actualA.done,false);
    assert.deepEqual(actualA.value,{type:"changed",rows:aUpdated});
    assert.deepEqual(await py.frame(1),{type:"changed",rows:aUpdated});
    await delay(650);
    assert.equal(seenB,false,"other owner update must not change this board");
    assert.deepEqual((await a.read(query)).rows,aUpdated);
    assert.equal(a.cache.size(),1);
    assert.deepEqual(JSON.parse(f.sql("SELECT json_agg(json_build_array(t.id,t.progress,b.label) ORDER BY t.id) FROM ${S}.repair_ticket t JOIN ${S}.bench b ON t.bench_id=b.id")),[[101,1,"New wood bench"],[102,0,"New wood bench"],[201,3,"Metal bench"]]);

    // A real durable principal revoke ends both of its open streams. The
    // independently authorized B stream stays live; no app-side ACL code.
    const revoked=aStream.next();
    revoked.catch(()=>{});
    run(binary,["service","principal","--config",f.configPath,"revoke","--subject","first"]);
    await assert.rejects(bounded(revoked,"revoked SSE"),error=>error.code==="WIRE.UNAUTHENTICATED");
    assert.equal(a.cache.size(),0,"terminal rejection clears current cache");
    const pyRefused=await py.frame(2);
    // Active stream error events carry the code, not HTTP retry metadata.
    assert.deepEqual(pyRefused,{error:"WIRE.UNAUTHENTICATED",retry:null});
    await until("python subscription ended",()=>py.child.exitCode!==null,{tries:40,ms:50});
    assert.equal(py.child.exitCode,0,py.stderr);
    assert.equal(py.frames.length,3);
    // A fresh revoked subscription is an HTTP admission refusal; unlike
    // the active code-only event it retains the existing retry guidance.
    const refusedStream=a.subscribeRead(query);
    try{
      await assert.rejects(bounded(refusedStream.next(),"fresh revoked HTTP SSE"),error=>error.code==="WIRE.UNAUTHENTICATED"&&error.retry==="reauthenticate");
    }finally{await refusedStream.return()}
    const pyFresh=pythonRun(f,`
from aip_sdk import AipError,validate_read_rows
q=json.loads(os.environ["QUERY"])
def validate(query,rows):
    validate_read_rows(rows,query,binding.READ_DESCRIPTORS,binding.ID_WIRE)
    return True
stream=client.subscribe_read(q,validate_rows=validate)
try:
    next(stream)
except AipError as error:
    print(json.dumps({"error":error.code,"retry":error.retry}))
else:
    raise AssertionError("revoked fresh subscription yielded rows")
finally:
    stream.close()
`,{token:"first",env:{QUERY:JSON.stringify(query)}});
    assert.deepEqual(pyFresh,{error:"WIRE.UNAUTHENTICATED",retry:"reauthenticate"});
    const writeAgain=await writerB.apply({apply:"RepairTicket.advance",target:{ids:[id(201)]}},{key:"after-peer-revoke"});
    assert.equal(writeAgain.ok,true);
    const bFinal=[row(201,"Clock",4,20,"Metal bench")];
    const actualB=await bounded(pendingB,"B remains authorized");
    assert.equal(actualB.done,false);assert.deepEqual(actualB.value,{type:"changed",rows:bFinal});

    // Explicit reconnect begins with a fresh whole snapshot, never an event cursor.
    bAbort.abort();
    try{await bStream.return()}catch(error){assert.equal(error.name,"AbortError")}
    await extra.stop();extra=null;
    await f.restart();
    const reopened=await tsClient(f,"second");
    fresh=reopened.subscribeRead(query,freshAbort.signal);
    assert.deepEqual(await next(fresh,"fresh after restart"),{type:"snapshot",rows:bFinal});
    const final=await reopened.read(query);
    assert.deepEqual(final.rows,bFinal);
  }finally{
    aAbort.abort();bAbort.abort();freshAbort.abort();
    for(const stream of [aStream,bStream,fresh])if(stream)try{await stream.return()}catch{}
    if(py)await py.close();
    if(extra)await extra.stop();
    await f.stop();
  }
});
