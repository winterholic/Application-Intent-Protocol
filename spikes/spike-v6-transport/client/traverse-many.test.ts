import { test } from "node:test";
import assert from "node:assert/strict";
import { connect } from "../../../product/sdk/index.ts";

const fingerprint = "a".repeat(64);

function clientFor(rows: unknown[]) {
  const binding = {
    fingerprint,
    idWire: "legacy",
    readDescriptors: {
      Post: {
        root: true,
        maxRows: 10,
        fields: { id: { type: "Id", nullable: false }, title: { type: "Text", nullable: false } },
        traverse: { author: { target: "Comment", select: ["body"] } },
        traverseMany: { comments: { target: "Comment", select: ["id", "body"], maxLimit: 3 } },
        maxOffset: 20,
        cursor: true,
      },
      Comment: {
        root: false,
        maxRows: 0,
        fields: { id: { type: "Id", nullable: false }, body: { type: "Text", nullable: false } },
        traverse: {},
      },
    },
  } as any;
  return connect("https://api.example.test", null, binding, async (input) => {
    const url = String(input);
    const body = url.endsWith("/session")
      ? { ok: true, principal: { actorId: null }, remainingMs: null }
      : { ok: true, contractFingerprint: fingerprint, deps: [], rows, maxAgeMs: 0 };
    return new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/json" } });
  });
}

const selection = ["id", { author: { select: ["body"] } }, { comments: { select: ["id", "body"], limit: 2 } }];

test("typed read accepts 1:N arrays within selected fields and requested limit", async () => {
  const client = clientFor([
    { id: 1, author: { body: "author" }, comments: [{ id: 2, body: "visible" }] },
    { id: 2, author: null, comments: [] },
  ]);
  const result = await client.read({ read: "Post", select: selection } as any);
  assert.deepEqual(result.rows, [
    { id: 1, author: { body: "author" }, comments: [{ id: 2, body: "visible" }] },
    { id: 2, author: null, comments: [] },
  ]);
});

test("typed read rejects invalid 1:N child shapes, fields, and limits", async () => {
  const invalidRows = [
    { id: 1, author: null, comments: null },
    { id: 1, author: null, comments: [{ id: 2, body: "visible", secret: "hidden" }] },
    { id: 1, author: null, comments: [{ id: "bad", body: "visible" }] },
    { id: 1, author: null, comments: "not-an-array" },
    { id: 1, author: null, comments: [{ id: 2, body: 7 }] },
    { id: 1, author: null, comments: [{ id: 2, body: "a" }, { id: 3, body: "b" }, { id: 4, body: "c" }] },
    { id: 1, author: null, comments: [{ id: 2, body: "visible" }], unknown: true },
  ];
  for (const row of invalidRows) {
    await assert.rejects(clientFor([row]).read({ read: "Post", select: selection } as any), (error: any) => error.code === "CLIENT.PROTOCOL_ERROR", JSON.stringify(row));
  }
  await assert.rejects(
    clientFor([{ id: 1, comments: [] }]).read({ read: "Post", select: ["id", { comments: { select: ["id"], limit: 4 } }] } as any),
    (error: any) => error.code === "CLIENT.PROTOCOL_ERROR",
  );
  await assert.rejects(
    clientFor([{ id: 1, comments: [] }]).read({ read: "Post", select: ["id", { comments: { select: ["secret"] } }] } as any),
    (error: any) => error.code === "CLIENT.PROTOCOL_ERROR",
  );
  await assert.rejects(
    clientFor([{ id: 1, comments: [] }]).read({ read: "Post", select: ["id", { comments: { select: ["id"], unknown: true } }] } as any),
    (error: any) => error.code === "CLIENT.PROTOCOL_ERROR",
  );
});

test("typed read retains single traverse object and null semantics", async () => {
  const binding = {
    fingerprint,
    idWire: "legacy",
    readDescriptors: {
      Post: {
        root: true,
        maxRows: 10,
        fields: { id: { type: "Id", nullable: false } },
        traverse: { author: { target: "Comment", select: ["body"] } },
      },
      Comment: { root: false, maxRows: 0, fields: { body: { type: "Text", nullable: false } }, traverse: {} },
    },
  } as any;
  const client = connect("https://api.example.test", null, binding, async (input) => {
    const url = String(input);
    const body = url.endsWith("/session")
      ? { ok: true, principal: { actorId: null }, remainingMs: null }
      : { ok: true, contractFingerprint: fingerprint, deps: [], rows: [{ id: 1, author: null }], maxAgeMs: 0 };
    return new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/json" } });
  });
  assert.deepEqual((await client.read({ read: "Post", select: ["id", { author: { select: ["body"] } }] } as any)).rows, [{ id: 1, author: null }]);
});

test("typed read preserves empty to-one projection for visibility-only reads", async () => {
  for (const author of [null, {}]) {
    const rows = [{ id: 1, author }];
    assert.deepEqual(
      (await clientFor(rows).read({ read: "Post", select: ["id", { author: { select: [] } }] } as any)).rows,
      rows,
    );
  }
});


test("empty successful read cannot attest an undeclared or malformed projection", async () => {
  const invalidSelections = [
    ["secret"],
    ["id", "id"],
    ["id", { author: { select: ["secret"] } }],
    ["id", { author: { select: ["body", "body"] } }],
    ["id", { author: { select: ["body"], limit: 1 } }],
    ["id", { comments: { select: [] } }],
    ["id", { comments: { select: ["secret"] } }],
    ["id", { comments: { select: ["id"], limit: 4 } }],
    ["id", { comments: { select: ["id"], limit: 0 } }],
    ["id", { comments: { select: ["id"], unknown: true } }],
    ["id", { comments: { select: ["id", "id"] } }],
    ["id", { comments: { select: [{ author: { select: ["body"] } }] } }],
  ];
  const outcomes: unknown[] = [];
  for (const select of invalidSelections) {
    const client = clientFor([]);
    try {
      await client.read({read:"Post",select} as any);
      outcomes.push({select,code:"ACCEPTED",cacheSize:client.cache.size()});
    } catch (error: any) {
      outcomes.push({select,code:error?.code,cacheSize:client.cache.size()});
    }
  }
  assert.deepEqual(outcomes,invalidSelections.map(select=>({select,code:"CLIENT.PROTOCOL_ERROR",cacheSize:0})));
  for (const select of [["id"], selection, ["id", { author: { select: [] } }]]) {
    assert.deepEqual((await clientFor([]).read({ read: "Post", select } as any)).rows, []);
  }
});

test("empty JSON and SSE responses validate exact projection before cache/yield on real loopback", async t => {
  const { createServer } = await import("node:http");
  const binding = {
    fingerprint, idWire:"legacy",
    readDescriptors:{
      Post:{root:true,maxRows:10,fields:{id:{type:"Id",nullable:false}},
        traverse:{author:{target:"Comment",select:["body"]}},
        traverseMany:{comments:{target:"Comment",select:["id","body"],maxLimit:3}}},
      Comment:{root:false,maxRows:0,fields:{id:{type:"Id",nullable:false},body:{type:"Text",nullable:false}},traverse:{}},
    },
  } as any;
  const seen: string[] = [];
  const server = createServer((req,res) => {
    req.resume();
    req.on("end", () => {
      seen.push(req.url ?? "");
      if(req.url === "/events/subscribe"){
        res.writeHead(200,{"content-type":"text/event-stream"});
        res.end("id: " + "b".repeat(64) + "\ndata: " + JSON.stringify({type:"snapshot",rows:[]}) + "\n\n");
      } else {
        res.writeHead(200,{"content-type":"application/json"});
        res.end(JSON.stringify(req.url === "/session"
          ? {ok:true,principal:{actorId:null},remainingMs:null}
          : {ok:true,contractFingerprint:fingerprint,deps:["Post"],rows:[],maxAgeMs:10000}));
      }
    });
  });
  await new Promise<void>((resolve,reject)=>{server.once("error",reject);server.listen(0,"127.0.0.1",resolve);});
  t.after(()=>new Promise<void>((resolve,reject)=>server.close(err=>err?reject(err):resolve())));
  const addr=server.address();
  assert(addr && typeof addr === "object");
  const makeClient=()=>connect("http://127.0.0.1:"+addr.port,null,binding);
  const bad={read:"Post",select:["id",{comments:{select:["private"]}}]} as any;
  const good={read:"Post",select:["id",{comments:{select:["id"],limit:1}},{author:{select:[]}}]} as any;
  await t.test("reject improper empty JSON response and never cache it",async()=>{
    const client=makeClient();
    const attempts: string[] = [];
    for(let i=0;i<2;i++){
      try{
        const result=await client.read(bad);
        attempts.push(result.cached?"ACCEPTED_CACHED":"ACCEPTED");
      }catch(error:any){attempts.push(error?.code);}
    }
    assert.deepEqual({attempts,cacheSize:client.cache.size(),readCalls:seen.filter(path=>path==="/read").length},
      {attempts:["CLIENT.PROTOCOL_ERROR","CLIENT.PROTOCOL_ERROR"],cacheSize:0,readCalls:2});
  });
  await t.test("reject improper empty SSE snapshot without yielding",async()=>{
    const invalidStream=makeClient().subscribeRead(bad);
    try { await assert.rejects(invalidStream.next(),{code:"CLIENT.PROTOCOL_ERROR"}); }
    finally { await invalidStream.return(); }
  });
  await t.test("valid empty JSON result and SSE snapshot retain semantics",async()=>{
    const client=makeClient();
    assert.deepEqual((await client.read(good)).rows,[]);
    assert.equal((await client.read(good)).cached,true);
    const validStream=client.subscribeRead(good);
    assert.deepEqual(await validStream.next(),{value:{type:"snapshot",rows:[]},done:false});
    assert.equal((await validStream.next()).done,true);
    assert.equal(seen.filter(path=>path==="/events/subscribe").length,2);
  });
});

test("ordinary partial read options preserve omission, explicit limits and nullable relation values", async () => {
  const omitted = { read:"Post", select:["id",{comments:{select:["id"]}},{author:{select:["body"]}}] };
  const explicit = { ...omitted, limit:1, select:["id",{comments:{select:["id"],limit:1}},{author:{select:["body"]}}] };
  const row = {id:1, comments:[{id:2}], author:null};
  for (const query of [omitted,explicit]) {
    assert.deepEqual((await clientFor([row]).read(query as any)).rows,[row]);
  }
  // The server rejects null on optional numeric bounds. An absent bound
  // uses the declaration; a successful row containing a null relation is legal.
  const invalid = [
    {...omitted,limit:null},
    {...omitted,select:["id",{comments:{select:["id"],limit:null}},{author:{select:["body"]}}]},
  ];
  const outcomes=[];
  for(const query of invalid)for(const rows of [[],[row]]) {
    const client=clientFor(rows);
    try { await client.read(query as any);outcomes.push("ACCEPTED"); }
    catch(error:any){outcomes.push(error.code);}
  }
  assert.deepEqual(outcomes,Array(4).fill("CLIENT.PROTOCOL_ERROR"));
});
