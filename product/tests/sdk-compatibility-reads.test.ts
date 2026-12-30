import assert from "node:assert/strict";
import { test } from "node:test";
import { connectCompatibilityReads } from "../sdk/index.ts";
import { connect as rawConnect, WriteUnsettled } from "../../spikes/spike-v6-transport/client/transport.ts";

const old = "a".repeat(64), newer = "b".repeat(64), digest = "c".repeat(64), wire = "decimal-string-v13" as const;
const version = "aip-operation-compatibility/1";
const descriptor = { lifetime: "sync", effect: "none", deadlineMs: 2000, dependencies: { worker: [], authorization: ["database", "principal", "deployment"] },
  input: { text: {type: "Text", nullable: false} }, output: { length: {type: "Int", nullable: false} } } as const;
const operations = { existing: descriptor, unlisted: descriptor, job: {...descriptor, lifetime: "durable" as const} };
const fixture = (client = old, server = newer) => ({ok: true, contractFingerprint: client, idWire: wire, compatibility: {version, serverFingerprint: server, serverFactsDigest: digest}});
function queued(...replies: unknown[]) {
  const calls: {path: string; headers: Headers; body: unknown; init?: RequestInit}[] = [];
  const fetcher: typeof fetch = async (url, init) => {
    calls.push({path: new URL(String(url)).pathname, headers: new Headers(init?.headers), body: JSON.parse(String(init?.body)), init});
    assert.ok(replies.length, "unexpected transport call");
    return new Response(JSON.stringify(replies.shift()), {headers: {"content-type":"application/json"}});
  };
  return {calls, fetcher};
}
function client(fetcher: typeof fetch, selected = old, peer = newer, allowedOperations = ["existing"]) {
  return connectCompatibilityReads("http://aip", "token", {fingerprint: selected, idWire: wire, operations}, {serverFingerprint: peer, serverFactsDigest: digest, allowedOperations}, fetcher);
}
const code = (value: string) => ({code:value});

test("explicit old/new read selection both ways, exact header and no write API", async () => {
  for (const [selected, peer] of [[old,newer],[newer,old]]) {
    const match = fixture(selected,peer);
    const q = queued({...match, operations: {existing: descriptor}}, {...match, output:{length:3}});
    const c = client(q.fetcher, selected, peer);
    assert.deepEqual(Object.keys(c).sort(), ["discover","operation"]);
    assert.deepEqual(await c.operation("existing", {text:"abc"}), {length:3});
    assert.deepEqual(q.calls.map(x => [x.path,x.body]), [["/capabilities",{compatibility:version}],["/operation",{operation:"existing",input:{text:"abc"}}]]);
    for (const call of q.calls) {
      assert.equal(call.headers.get("x-aip-contract"),selected);
      assert.equal(call.headers.get("authorization"),"Bearer token");
      assert.equal(call.init?.redirect,"error");
      assert.equal(call.init?.credentials,"omit");
    }
  }
});

test("unsupported default server, wrong pair metadata and altered catalog never dispatch operation", async () => {
  const match = fixture();
  for (const capabilities of [
    {ok:false,code:"WIRE.BAD_REQUEST"}, {ok:true,contractFingerprint:old,idWire:wire,operations:{existing:descriptor}},
    {...match,contractFingerprint:newer,operations:{existing:descriptor}}, {...match,idWire:"safe-number-v13",operations:{existing:descriptor}},
    {...match,compatibility:{...match.compatibility,serverFingerprint:old},operations:{existing:descriptor}},
    {...match,compatibility:{...match.compatibility,serverFactsDigest:old},operations:{existing:descriptor}},
    {...match,compatibility:{...match.compatibility,version:"unknown"},operations:{existing:descriptor}},
    {...match,operations:{existing:{...descriptor,output:{length:{type:"Text",nullable:false}}}}},
    {...match,operations:{existing:{...descriptor,lifetime:"durable"}}},
    {...match,operations:{existing:descriptor,unlisted:descriptor}}, {...match,operations:{}}, {...match,operations:[]},
  ]) {
    const q=queued(capabilities); const c=client(q.fetcher);
    await assert.rejects(c.operation("existing", {text:"abc"}));
    assert.deepEqual(q.calls.map(x=>x.path),["/capabilities"]);
  }
});

test("unknown, unlisted, job, malformed input or pins fail locally", async () => {
  const q=queued(); const c=client(q.fetcher);
  for (const op of ["unlisted","job","unknown"]) await assert.rejects(c.operation(op as "existing", {text:"abc"}),code("WIRE.NOT_EXPOSED"));
  await assert.rejects(c.operation("existing", {text:7}),code("WIRE.BAD_VALUE"));
  assert.throws(()=>client(q.fetcher,old,newer,["job"]),code("WIRE.NOT_EXPOSED"));
  assert.throws(()=>client(q.fetcher,old,newer,["existing","existing"]),code("CLIENT.PROTOCOL_ERROR"));
  assert.throws(()=>client(q.fetcher,old,old),code("CLIENT.PROTOCOL_ERROR"));
  assert.throws(()=>client(q.fetcher,old,"forged"),code("CLIENT.PROTOCOL_ERROR"));
  assert.equal(q.calls.length,0);
});

test("rediscovery before every operation and successful response must match identity and output", async () => {
  const match=fixture(); const catalog={...match,operations:{existing:descriptor}};
  const stale={...match,compatibility:{...match.compatibility,serverFactsDigest:old}};
  const q=queued(catalog, stale); const c=client(q.fetcher);
  await c.discover();
  await assert.rejects(c.operation("existing",{text:"x"}),code("WIRE.CONTRACT_MISMATCH"));
  assert.deepEqual(q.calls.map(x=>x.path),["/capabilities","/capabilities"]);
  for (const response of [{...stale,output:{length:1}},{...match,output:{length:"wrong"}},{ok:false,code:"WIRE.UNAUTHENTICATED"},{ok:false,code:"WIRE.DEPLOYMENT_CHANGED"}]) {
    const q2=queued(catalog,response);
    await assert.rejects(client(q2.fetcher).operation("existing",{text:"x"}));
    assert.deepEqual(q2.calls.map(x=>x.path),["/capabilities","/operation"]);
  }
});

test("normal client remains strict and original pending body/key are untouched by separate helper", async () => {
  const seen: unknown[]=[];
  const normal=rawConnect("http://aip","token",async (url,init)=>{
    const path=new URL(String(url)).pathname;
    if(path==="/session")return new Response(JSON.stringify({ok:true,principal:{actorId:"1"},remainingMs:1000}));
    seen.push([path,new Headers(init?.headers).get("x-aip-contract"),JSON.parse(String(init?.body))]);
    if(path==="/apply")throw new TypeError("lost write");
    return new Response(JSON.stringify({ok:true,contractFingerprint:newer,output:{length:1}}));
  },{contractFingerprint:old,idWire:wire});
  await assert.rejects(normal.apply({apply:"Item.change",target:{ids:["1"]}},{key:"original",retries:0}),WriteUnsettled);
  const match=fixture(); const q=queued({...match,operations:{existing:descriptor}},{...match,output:{length:1}});
  await client(q.fetcher).operation("existing",{text:"x"});
  assert.deepEqual(normal.pending(),["original"]);
  await assert.rejects(normal.callOperation("existing",{text:"x"}),code("WIRE.CONTRACT_MISMATCH"));
  await normal.retryPending();
  assert.deepEqual(normal.pending(),["original"]);
  assert.deepEqual(seen[0],seen.at(-1));
});
