import assert from "node:assert/strict";
import { test } from "node:test";
import { createRagClient } from "./rag.ts";

const fingerprint = "a".repeat(64);
test("RAG sends only named corpus and owner-free inputs and verifies response contracts", async () => {
  const calls: unknown[] = [];
  const rag = createRagClient(async (path, body) => {
    calls.push([path, body]);
    return {ok:true,contractFingerprint:fingerprint,hits:[{text:"manual",score:1,citation:{sourceId:"S1",documentId:"doc",chunkIndex:0,source:"manual"}}]};
  },fingerprint);
  const hits = await rag.search("manuals","backend",{topK:1});
  assert.equal(hits[0].citation.documentId,"doc");
  assert.deepEqual(calls, [["/rag/search",{corpus:"manuals",query:"backend",topK:1}]]);
  assert(Object.isFrozen(hits[0].citation));
  await assert.rejects(rag.search("manuals","backend",{topK:0}), {code:"WIRE.BAD_VALUE"});
  const mismatch=createRagClient(async()=>({ok:true,hits:[],contractFingerprint:"b".repeat(64)}),fingerprint);
  await assert.rejects(mismatch.search("manuals","query"),{code:"WIRE.CONTRACT_MISMATCH"});
});
test("RAG respects server errors and rejects malformed answer citations", async()=>{
  const denied=createRagClient(async()=>({ok:false,code:"WIRE.NOT_AVAILABLE"}),fingerprint);
  await assert.rejects(denied.index("manuals","doc","manual","text"),{code:"WIRE.NOT_AVAILABLE"});
  const malformed=createRagClient(async()=>({ok:true,answer:"text",citations:[{}],contractFingerprint:fingerprint}),fingerprint);
  await assert.rejects(malformed.answer("manuals","query"),{code:"CLIENT.PROTOCOL_ERROR"});
});

test("RAG rejects inconsistent ranks, duplicate citations and impossible counts", async()=>{
  const citation = (sourceId: string, chunkIndex=0)=>({sourceId,documentId:"doc",chunkIndex,source:"manual"});
  const hit = (score: number, sourceId: string, chunkIndex=0)=>({text:"text",score,citation:citation(sourceId,chunkIndex)});
  for (const hits of [
    [hit(0.9,"S2")],
    [hit(0.9,"S1"),hit(0.8,"S2")],
    [hit(0.7,"S1"),hit(0.8,"S2",1)],
    [hit(0.2,"S1")],
    [hit(1.0000001,"S1")],
  ]) {
    const rag=createRagClient(async()=>({ok:true,hits,contractFingerprint:fingerprint}),fingerprint);
    await assert.rejects(rag.search("manuals","query",{minScore:0.5}),{code:"CLIENT.PROTOCOL_ERROR"});
  }
  const good=createRagClient(async()=>({ok:true,hits:[hit(0.9,"S1"),hit(0.8,"S2",1)],contractFingerprint:fingerprint}),fingerprint);
  assert.equal((await good.search("manuals","query")).length,2);
  const rag=createRagClient(async()=>({ok:true,answer:"answer",citations:[citation("S1"),citation("S2")],chunks:0,deleted:100001,contractFingerprint:fingerprint}),fingerprint);
  await assert.rejects(rag.answer("manuals","query"),{code:"CLIENT.PROTOCOL_ERROR"});
  await assert.rejects(rag.index("manuals","doc","manual","text"),{code:"CLIENT.PROTOCOL_ERROR"});
  await assert.rejects(rag.delete("manuals","doc"),{code:"CLIENT.PROTOCOL_ERROR"});
});

test("RAG rejects malformed corpus names and blank content before sending", async()=>{
  const rag=createRagClient(async()=>{throw Error("unexpected send");},fingerprint);
  for(const corpus of ["1manuals","manuals\n",".manuals"]) {
    await assert.rejects(rag.search(corpus,"query"),{code:"WIRE.BAD_VALUE"});
  }
  await assert.rejects(rag.search("manuals","  "),{code:"WIRE.BAD_VALUE"});
  await assert.rejects(rag.answer("manuals","\n"),{code:"WIRE.BAD_VALUE"});
  await assert.rejects(rag.index("manuals","doc","manual","  "),{code:"WIRE.BAD_VALUE"});
});

test("RAG rejects non-scalar input and malformed fingerprint before dispatch", async () => {
  let calls = 0;
  const send = async () => { calls++; return {}; };
  for (const bad of [fingerprint + "\n", [fingerprint], null]) {
    assert.throws(() => createRagClient(send, bad as string), {code:"WIRE.BAD_VALUE"});
  }
  const rag = createRagClient(send, fingerprint);
  await assert.rejects(rag.search("manuals", "\ud800"), {code:"WIRE.BAD_VALUE"});
  await assert.rejects(rag.answer("manuals", "\udfff"), {code:"WIRE.BAD_VALUE"});
  await assert.rejects(rag.index("manuals", "doc", "source", "\ud800"), {code:"WIRE.BAD_VALUE"});
  await assert.rejects(rag.delete("manuals", "\ud800"), {code:"WIRE.BAD_VALUE"});
  assert.equal(calls, 0);
});

test("RAG malformed results retain safe trace identity without leaking payload", async () => {
  const envelope = {ok:true,contractFingerprint:fingerprint,requestId:"trace-rag-123"};
  const citation = {sourceId:"S1",documentId:"doc",chunkIndex:0,source:"source"};
  for (const [reply, invoke, code] of [
    [{...envelope,contractFingerprint:"b".repeat(64)}, (c:any)=>c.search("manuals","q"), "WIRE.CONTRACT_MISMATCH"],
    [{...envelope,hits:[{text:"\ud800",score:1,citation}]}, (c:any)=>c.search("manuals","q"), "CLIENT.PROTOCOL_ERROR"],
    [{...envelope,answer:"private",citations:[{...citation,source:"\ud800"}]}, (c:any)=>c.answer("manuals","q"), "CLIENT.PROTOCOL_ERROR"],
    [{...envelope,chunks:0}, (c:any)=>c.index("manuals","doc","source","private"), "CLIENT.PROTOCOL_ERROR"],
    [{...envelope,deleted:-1}, (c:any)=>c.delete("manuals","doc"), "CLIENT.PROTOCOL_ERROR"],
  ] as const) {
    const rag = createRagClient(async()=>reply, fingerprint);
    await assert.rejects(invoke(rag), (error:any)=>error.code===code && error.requestId==="trace-rag-123" && !error.message.includes("private"));
  }
  const good=createRagClient(async()=>({...envelope,answer:"😀",citations:[citation]}),fingerprint);
  assert.equal((await good.answer("manuals","😀")).answer,"😀");
});

test("RAG snapshots accessor options once and refuses undeclared outbound keys", async () => {
  const calls: unknown[] = [];
  const rag = createRagClient(async (path, body) => {
    calls.push([path, body]);
    return {ok:true,contractFingerprint:fingerprint,hits:[],answer:"answer",citations:[]};
  },fingerprint);
  let reads = 0;
  const changing = {get topK() { return ++reads === 1 ? 1 : 101; }};
  await rag.search("manuals","query",changing);
  assert.equal(reads,1);
  assert.deepEqual(calls,[["/rag/search",{corpus:"manuals",query:"query",topK:1}]]);
  const bad = {get minScore() { return 2; }};
  await assert.rejects(rag.answer("manuals","query",bad),{code:"WIRE.BAD_VALUE"});
  await assert.rejects(rag.search("manuals","query",{topK:1,[Symbol("extra")]:true}),{code:"WIRE.BAD_VALUE"});
  const inherited = Object.create({topK:0});
  await rag.search("manuals","query",inherited);
  assert.deepEqual(calls[1],["/rag/search",{corpus:"manuals",query:"query"}]);
  assert.equal(calls.length,2);
});

test("RAG refuses sparse and accessor result arrays without invoking element getters", async () => {
  const citation = {sourceId:"S1",documentId:"doc",chunkIndex:0,source:"manual"};
  const hit = {text:"manual",score:1,citation};
  let reads = 0;
  const getter = (value: unknown) => Object.defineProperty([value], "0", {enumerable:true,get(){reads++;return value;}});
  for (const [hits, citations] of [[Array(1), Array(1)], [getter(hit), getter(citation)]]) {
    const rag = createRagClient(async()=>({ok:true,contractFingerprint:fingerprint,requestId:"trace-rag-123",hits,answer:"answer",citations}),fingerprint);
    await assert.rejects(rag.search("manuals","query"), {code:"CLIENT.PROTOCOL_ERROR",requestId:"trace-rag-123"});
    await assert.rejects(rag.answer("manuals","query"), {code:"CLIENT.PROTOCOL_ERROR",requestId:"trace-rag-123"});
  }
  assert.equal(reads,0);
  const good = createRagClient(async()=>({ok:true,contractFingerprint:fingerprint,hits:[hit],answer:"answer",citations:[citation]}),fingerprint);
  assert.deepEqual(await good.search("manuals","query"),[hit]);
  assert.deepEqual(await good.answer("manuals","query"),{answer:"answer",citations:[citation]});
});

// The product SDK must not accept successful-looking JSON containing chunk
// identities or sizes that the native engine refuses before ranking.
test("real product RAG HTTP responses enforce native absolute chunk bounds", {timeout: 10000}, async (t) => {
  const {createServer} = await import("node:http");
  const {connect} = await import("../../../product/sdk/index.ts");
  const requestId = "req_rag_native_bounds";
  const citation = (chunkIndex: number) => ({sourceId:"S1", documentId:"doc", chunkIndex, source:"manual"});
  const hit = (text: string, chunkIndex: number) => ({text,score:1,citation:citation(chunkIndex)});
  const seen: {path:string | undefined; method:string | undefined; body:unknown; token:unknown; fingerprint:unknown; sdk:unknown}[] = [];
  let reply: unknown;
  const server = createServer(async (req,res) => {
    let raw = "";
    for await (const chunk of req) raw += chunk;
    const body = JSON.parse(raw);
    if (req.url !== "/session") seen.push({path:req.url, method:req.method, body,
      token:req.headers.authorization, fingerprint:req.headers["x-aip-contract"], sdk:req.headers["x-aip-sdk"]});
    const response = req.url === "/session" ? {ok:true,principal:{actorId:"42"},remainingMs:60000} : reply;
    const payload = JSON.stringify(response);
    res.writeHead(200,{"content-type":"application/json","content-length":Buffer.byteLength(payload),
      "x-request-id":requestId,"connection":"close"});
    res.end(payload);
  });
  await new Promise<void>((resolve,reject)=>{server.once("error",reject);server.listen(0,"127.0.0.1",resolve);});
  const address = server.address();
  assert.ok(address && typeof address === "object");
  const client = connect("http://127.0.0.1:"+address.port,"fixture-token",
    {fingerprint,idWire:"safe-number-v13",readDescriptors:{}} as any);
  const ok = (fields: object) => ({ok:true,contractFingerprint:fingerprint,...fields});
  try {
    for (const [name, payload, invoke] of [
      ["ASCII chunk 2049 scalars within 8192 bytes", ok({hits:[hit("a".repeat(2049),0)]}), ()=>client.rag.search("manuals","q",{topK:1})],
      ["combining marks count as scalars, not graphemes", ok({hits:[hit("a\u0301".repeat(1025),0)]}), ()=>client.rag.search("manuals","q",{topK:1})],
      ["search citation outside maximum native chunk identity", ok({hits:[hit("text",100000)]}), ()=>client.rag.search("manuals","q",{topK:1})],
      ["answer citation outside maximum native chunk identity", ok({answer:"text",citations:[citation(100000)]}), ()=>client.rag.answer("manuals","q",{topK:1})],
    ] as const) {
      await t.test(name, async () => {
        reply = payload;
        await assert.rejects(invoke(), {code:"CLIENT.PROTOCOL_ERROR",requestId});
      });
    }
    // Exact native upper bounds: 2048 supplementary Unicode scalars use
    // 4096 UTF-16 code units and 8192 UTF-8 bytes; both are legitimate.
    reply = ok({hits:[hit("😀".repeat(2048),99999)]});
    const hits = await client.rag.search("manuals","q",{topK:1});
    assert.equal([...hits[0].text].length,2048);
    assert.deepEqual(hits[0].citation,citation(99999));
    assert(Object.isFrozen(hits[0]) && Object.isFrozen(hits[0].citation));
    reply = ok({answer:"answer",citations:[citation(99999)]});
    assert.deepEqual(await client.rag.answer("manuals","q",{topK:1}),{answer:"answer",citations:[citation(99999)]});
    reply = ok({hits:[]});
    assert.deepEqual(await client.rag.search("manuals","q",{topK:1}), []);
    assert.equal(seen.length,7);
    for (const request of seen) {
      assert.equal(request.method,"POST");
      assert.equal(request.token,"Bearer fixture-token");
      assert.equal(request.fingerprint,fingerprint);
      assert.match(String(request.sdk),/^typescript\//);
      assert.deepEqual(request.body,request.path==="/rag/search"
        ? {corpus:"manuals",query:"q",topK:1}
        : {corpus:"manuals",question:"q",topK:1});
    }
  } finally {
    await new Promise<void>(resolve => server.close(()=>resolve()));
  }
});

test("RAG request whitespace follows the native Unicode White_Space contract", async () => {
  const { readFileSync } = await import("node:fs");
  const rows = JSON.parse(readFileSync(new URL("../../../product/tests/fixtures/rag-whitespace-parity.json", import.meta.url), "utf8"));
  for (const [value, valid] of rows) {
    const calls: unknown[] = [];
    const rag = createRagClient(async (path, body) => {
      calls.push([path, body]);
      const receipt = path === "/rag/search" ? {hits: []} : path === "/rag/answer" ? {answer: "answer", citations: []} : {chunks: 1};
      return {ok: true, contractFingerprint: fingerprint, ...receipt};
    }, fingerprint);
    if (valid) {
      await rag.search("manuals", value);
      await rag.answer("manuals", value);
      await rag.index("manuals", "doc", "source", value);
      assert.deepEqual(calls, [
        ["/rag/search", {corpus: "manuals", query: value}],
        ["/rag/answer", {corpus: "manuals", question: value}],
        ["/rag/index", {corpus: "manuals", documentId: "doc", source: "source", text: value}],
      ]);
    } else {
      await assert.rejects(rag.search("manuals", value), {code: "WIRE.BAD_VALUE"});
      await assert.rejects(rag.answer("manuals", value), {code: "WIRE.BAD_VALUE"});
      await assert.rejects(rag.index("manuals", "doc", "source", value), {code: "WIRE.BAD_VALUE"});
      assert.deepEqual(calls, []);
    }
  }
});
